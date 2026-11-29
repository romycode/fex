//! Propiedades de una selección local: tipo, tamaño total (recursivo), contenido, fechas y
//! permisos. Sin GPUI. El recorrido no sigue symlinks y se puede cancelar.

use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Folder,
    File,
    Symlink,
    Other,
}

/// Datos de un único elemento (se leen al instante, sin recorrer nada).
#[derive(Clone, Debug)]
pub struct Single {
    pub kind: ItemKind,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    /// Modo Unix completo (incluye tipo y bits especiales).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub link_target: Option<PathBuf>,
}

/// Lo que cuesta recorrer: tamaño y número de elementos dentro.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// Entradas que no se pudieron leer (sin permiso, borradas a medias…).
    pub unreadable: u64,
}

pub fn single(path: &Path) -> io::Result<Single> {
    let meta = fs::symlink_metadata(path)?;
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        ItemKind::Symlink
    } else if file_type.is_dir() {
        ItemKind::Folder
    } else if file_type.is_file() {
        ItemKind::File
    } else {
        ItemKind::Other
    };
    Ok(Single {
        kind,
        modified: meta.modified().ok(),
        accessed: meta.accessed().ok(),
        mode: meta.permissions().mode(),
        uid: meta.uid(),
        gid: meta.gid(),
        link_target: file_type.is_symlink().then(|| fs::read_link(path).ok()).flatten(),
    })
}

/// Suma tamaños y cuenta lo que hay en `paths`, recursivamente y sin seguir symlinks.
/// Las carpetas seleccionadas no cuentan como "carpetas dentro", su contenido sí.
/// Devuelve `None` si se cancela.
pub fn totals(paths: &[PathBuf], cancel: &AtomicBool) -> Option<Totals> {
    let mut totals = Totals::default();
    let mut pending: Vec<PathBuf> = Vec::new();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => pending.push(path.clone()),
            Ok(meta) => totals.bytes += meta.len(),
            Err(_) => totals.unreadable += 1,
        }
    }
    while let Some(dir) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            totals.unreadable += 1;
            continue;
        };
        for entry in read {
            let Ok(entry) = entry else {
                totals.unreadable += 1;
                continue;
            };
            match entry.metadata() {
                // `DirEntry::metadata` no sigue symlinks.
                Ok(meta) if meta.is_dir() => {
                    totals.folders += 1;
                    pending.push(entry.path());
                }
                Ok(meta) => {
                    totals.files += 1;
                    totals.bytes += meta.len();
                }
                Err(_) => totals.unreadable += 1,
            }
        }
    }
    Some(totals)
}

/// `rwxr-xr-x` a partir del modo, con setuid/setgid/sticky como `ls`.
pub fn permissions(mode: u32) -> String {
    let bit = |mask: u32, ch: char| if mode & mask != 0 { ch } else { '-' };
    let special = |exec: bool, set: bool, lower: char, upper: char| match (exec, set) {
        (true, true) => lower,
        (false, true) => upper,
        (true, false) => 'x',
        (false, false) => '-',
    };
    [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        special(mode & 0o100 != 0, mode & 0o4000 != 0, 's', 'S'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        special(mode & 0o010 != 0, mode & 0o2000 != 0, 's', 'S'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        special(mode & 0o001 != 0, mode & 0o1000 != 0, 't', 'T'),
    ]
    .iter()
    .collect()
}

/// Fecha y hora locales, `2026-11-30 14:03`.
pub fn local_time(time: SystemTime) -> String {
    let secs = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(e) => -(e.duration().as_secs() as libc::time_t),
    };
    // SAFETY: `localtime_r` escribe solo en `tm`, que vive en esta pila.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
}

/// Nombre de un usuario o grupo a partir de `/etc/passwd` o `/etc/group`. Si no aparece
/// (LDAP, contenedores…), el número.
pub fn account_name(database: &str, id: u32) -> String {
    fs::read_to_string(database)
        .ok()
        .and_then(|text| lookup(&text, id))
        .unwrap_or_else(|| id.to_string())
}

fn lookup(database: &str, id: u32) -> Option<String> {
    database.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let _password = fields.next()?;
        (fields.next()?.parse::<u32>().ok()? == id).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fex-props-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn totals_recurse_without_following_symlinks() {
        let t = tmp("totals");
        fs::create_dir_all(t.join("a/b")).unwrap();
        fs::write(t.join("a/one.txt"), "12345").unwrap();
        fs::write(t.join("a/b/two.txt"), "123").unwrap();
        fs::write(t.join("top.txt"), "1").unwrap();
        // Un symlink a la carpeta no se recorre: cuenta como un elemento más.
        std::os::unix::fs::symlink(t.join("a"), t.join("a/b/loop")).unwrap();

        let cancel = AtomicBool::new(false);
        let totals = totals(&[t.join("a"), t.join("top.txt")], &cancel).unwrap();
        assert_eq!(totals.folders, 1, "solo b, la seleccionada no cuenta");
        assert_eq!(totals.files, 3, "one, two y el symlink");
        let link_len = fs::symlink_metadata(t.join("a/b/loop")).unwrap().len();
        assert_eq!(totals.bytes, 5 + 3 + 1 + link_len);
        assert_eq!(totals.unreadable, 0);

        cancel.store(true, Ordering::Relaxed);
        assert_eq!(super::totals(&[t.join("a")], &cancel), None);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn single_reads_kind_and_link_target() {
        let t = tmp("single");
        fs::write(t.join("f"), "x").unwrap();
        std::os::unix::fs::symlink("f", t.join("l")).unwrap();
        assert_eq!(single(&t).unwrap().kind, ItemKind::Folder);
        assert_eq!(single(&t.join("f")).unwrap().kind, ItemKind::File);
        let link = single(&t.join("l")).unwrap();
        assert_eq!(link.kind, ItemKind::Symlink);
        assert_eq!(link.link_target.as_deref(), Some(Path::new("f")));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn permission_strings_match_ls() {
        assert_eq!(permissions(0o755), "rwxr-xr-x");
        assert_eq!(permissions(0o640), "rw-r-----");
        assert_eq!(permissions(0o4755), "rwsr-xr-x");
        assert_eq!(permissions(0o2644), "rw-r-Sr--");
        assert_eq!(permissions(0o1777), "rwxrwxrwt");
        assert_eq!(permissions(0o1776), "rwxrwxrwT");
    }

    #[test]
    fn formats_local_time() {
        let text = local_time(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000));
        // 2027-01-15 08:00 UTC; la hora depende de la zona del equipo.
        assert!(text.starts_with("2027-01-1"), "{text}");
        assert_eq!(text.len(), "2027-01-15 08:00".len());
    }

    #[test]
    fn looks_up_accounts() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nana:x:1000:1000::/home/ana:/bin/zsh\n";
        assert_eq!(lookup(passwd, 1000).as_deref(), Some("ana"));
        assert_eq!(lookup(passwd, 0).as_deref(), Some("root"));
        assert_eq!(lookup(passwd, 42), None);
        assert_eq!(lookup("broken line\n", 0), None);
    }
}
