//! Ver lo que hay en la papelera del sistema, restaurarlo y vaciarla (freedesktop, Linux).
//! En macOS la papelera es una carpeta normal (`~/.Trash`) y se abre en la lista.
//!
//! Restaurar nunca sobrescribe: si el sitio original está ocupado, ese elemento se queda en la
//! papelera y se avisa.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use crate::ops::{self, OpError, Report};

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: OsString,
    pub original: PathBuf,
    /// Segundos desde UNIX epoch.
    pub deleted: i64,
    /// Fichero dentro de `…/Trash/files`.
    pub location: PathBuf,
    /// Su `.trashinfo`.
    pub info: PathBuf,
}

/// Todo lo que hay en las papeleras del usuario (la de casa y las `.Trash-$UID` de cada disco),
/// lo más reciente primero.
#[cfg(target_os = "linux")]
pub fn list() -> Result<Vec<Entry>, String> {
    let items = trash::os_limited::list().map_err(|error| error.to_string())?;
    let mut entries: Vec<Entry> = items
        .into_iter()
        .filter_map(|item| {
            let info = PathBuf::from(&item.id);
            let location = location_of(&info)?;
            Some(Entry { original: item.original_path(), name: item.name, deleted: item.time_deleted, location, info })
        })
        .collect();
    entries.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

/// `…/Trash/info/x.trashinfo` → `…/Trash/files/x`.
fn location_of(info: &Path) -> Option<PathBuf> {
    let root = info.parent()?.parent()?;
    Some(root.join("files").join(info.file_stem()?))
}

/// Devuelve cada elemento a su sitio. Crea la carpeta de origen si ya no existe.
pub fn restore(entries: &[Entry]) -> Report {
    let mut report = Report::default();
    for entry in entries {
        let name = ops::file_name(&entry.original);
        if let Some(parent) = entry.original.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            report.errors.push(OpError::Io(name, error));
            continue;
        }
        if ops::exists(&entry.original) {
            report.errors.push(OpError::Exists(name));
            continue;
        }
        match ops::move_exclusive(&entry.location, &entry.original) {
            Ok(()) => {
                let _ = fs::remove_file(&entry.info);
                report.created_paths.push(entry.original.clone());
                report.created.push(entry.name.clone());
                report.done += 1;
            }
            Err(error) => report.errors.push(OpError::Io(name, error)),
        }
    }
    report
}

/// Borra para siempre. Primero el contenido y después su `.trashinfo`: si falla a medias, el
/// elemento sigue apareciendo en la papelera en vez de quedar huérfano.
pub fn purge(entries: &[Entry]) -> Report {
    let mut report = Report::default();
    for entry in entries {
        let removed = match fs::symlink_metadata(&entry.location) {
            Ok(_) => ops::remove_any(&entry.location),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        match removed.and_then(|()| fs::remove_file(&entry.info)) {
            Ok(()) => report.done += 1,
            Err(error) => report.errors.push(OpError::Io(entry.name.to_string_lossy().into_owned(), error)),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Papelera falsa con la estructura freedesktop.
    fn fake(root: &Path, name: &str, original: &Path) -> Entry {
        fs::create_dir_all(root.join("files")).unwrap();
        fs::create_dir_all(root.join("info")).unwrap();
        fs::write(root.join("files").join(name), "contenido").unwrap();
        let info = root.join("info").join(format!("{name}.trashinfo"));
        fs::write(&info, "[Trash Info]\n").unwrap();
        Entry {
            name: name.into(),
            original: original.to_path_buf(),
            deleted: 0,
            location: location_of(&info).unwrap(),
            info,
        }
    }

    #[test]
    fn restore_puts_back_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        let free = fake(&trash, "a.txt", &dir.path().join("gone/a.txt"));
        let taken = fake(&trash, "b.txt", &dir.path().join("b.txt"));
        fs::write(dir.path().join("b.txt"), "ocupado").unwrap();

        let report = restore(&[free.clone(), taken.clone()]);
        assert_eq!(report.done, 1);
        assert!(matches!(report.errors.as_slice(), [OpError::Exists(_)]));
        assert_eq!(fs::read_to_string(dir.path().join("gone/a.txt")).unwrap(), "contenido");
        assert!(!free.info.exists() && !free.location.exists());
        // Lo que no se pudo restaurar sigue en la papelera, intacto.
        assert_eq!(fs::read_to_string(dir.path().join("b.txt")).unwrap(), "ocupado");
        assert!(taken.location.exists() && taken.info.exists());
    }

    #[test]
    fn purge_removes_content_and_info() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        let entry = fake(&trash, "x", &dir.path().join("x"));
        let report = purge(&[entry.clone()]);
        assert!(report.errors.is_empty());
        assert!(!entry.location.exists() && !entry.info.exists());
    }
}
