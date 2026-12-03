//! Operaciones sobre servidores remotos, escritas una vez sobre [`RemoteFs`]. Bloqueantes:
//! se llaman desde el hilo de un trabajo.
//!
//! - Subir: se escribe con un nombre temporal oculto y se publica con un `rename` que no pisa.
//! - Bajar: se monta en una carpeta temporal local y se publica entera.
//! - Copiar entre servidores (o dentro del mismo): bajar a un temporal local y subir. Mover
//!   dentro del mismo servidor es un `rename`.
//! - Deshacer: lo creado se borra solo si sigue como quedó (tipo, tamaño y fecha).

use std::{
    cell::RefCell,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{RemoteEntry, RemoteFs, RemoteKind, RemotePath, Session, join, session};
use crate::ops::{self, Op, OpError, Progress, Report};

/// Cómo estaba algo recién creado: deshacer solo lo borra si no ha cambiado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    kind: RemoteKind,
    size: Option<u64>,
    modified: Option<SystemTime>,
}

impl From<&RemoteEntry> for Snapshot {
    fn from(entry: &RemoteEntry) -> Self {
        Self { kind: entry.kind, size: entry.size, modified: entry.modified }
    }
}

#[derive(Clone, Debug)]
pub struct Created {
    pub path: RemotePath,
    pub snapshot: Snapshot,
    /// Carpeta nueva: deshacer solo la quita si sigue vacía (lo que se metiera dentro no se pierde).
    pub new_folder: bool,
}

/// Lo que hay que deshacer.
#[derive(Clone, Debug)]
pub enum Change {
    Created(Vec<Created>),
    /// (dónde estaba, dónde está ahora)
    Moved(Vec<(RemotePath, RemotePath)>),
}

fn error(name: impl Into<String>, error: io::Error) -> OpError {
    OpError::Io(name.into(), error)
}

fn nanos() -> u128 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// Nombre libre en `dir` ("x (2).txt", o "x (copia).txt" con `label`).
fn unique(fs: &mut Session, dir: &str, name: &str, is_dir: bool, label: Option<&str>) -> String {
    let fs = RefCell::new(fs);
    ops::unique_name_by(name, is_dir, label, |candidate| {
        matches!(fs.borrow_mut().stat(&join(dir, candidate)), Ok(Some(_)))
    })
}

/// Publica `temp` como `dir/name` (u otro nombre libre). El `rename` no pisa: si alguien
/// ocupó el nombre entretanto, se prueba el siguiente.
fn publish(fs: &mut Session, temp: &str, dir: &str, name: &str, is_dir: bool, label: Option<&str>) -> io::Result<String> {
    let mut candidate = unique(fs, dir, name, is_dir, label);
    for _ in 0..100 {
        let target = join(dir, &candidate);
        match fs.rename(temp, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                candidate = unique(fs, dir, name, is_dir, label);
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, name.to_owned()))
}

/// Borra `path` y lo que tenga dentro, sin seguir symlinks.
pub fn remove_tree(fs: &mut dyn RemoteFs, path: &str) -> io::Result<()> {
    match fs.stat(path)? {
        None => Ok(()),
        Some(entry) if entry.is_dir() => {
            for child in fs.list(path)?.into_iter().filter(|child| super::safe_name(&child.name)) {
                remove_tree(fs, &join(path, &child.name))?;
            }
            fs.rmdir(path)
        }
        Some(_) => fs.remove(path),
    }
}

/// Sube `local` (fichero, carpeta o symlink) como `remote`, que no debe existir.
fn upload_tree(fs: &mut dyn RemoteFs, local: &Path, remote: &str, progress: &Progress) -> io::Result<()> {
    Progress::check(Some(progress))?;
    let meta = fs::symlink_metadata(local)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(local)?;
        fs.symlink(remote, &target.to_string_lossy())
    } else if kind.is_dir() {
        fs.mkdir(remote)?;
        let mut children: Vec<_> = fs::read_dir(local)?.collect::<io::Result<_>>()?;
        children.sort_by_key(|child| child.file_name());
        for child in children {
            let name = child.file_name();
            upload_tree(fs, &child.path(), &join(remote, &name.to_string_lossy()), progress)?;
        }
        Ok(())
    } else if kind.is_file() {
        fs.write_new(remote, &mut File::open(local)?, Some(progress))?;
        if let Ok(time) = meta.modified() {
            let _ = fs.set_modified(remote, time);
        }
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::Unsupported, "tipo de fichero no soportado"))
    }
}

/// Baja `remote` a `local`, que no debe existir.
fn download_tree(fs: &mut dyn RemoteFs, remote: &str, entry: &RemoteEntry, local: &Path, progress: &Progress) -> io::Result<()> {
    Progress::check(Some(progress))?;
    match entry.kind {
        RemoteKind::Dir => {
            fs::create_dir(local)?;
            // Segunda barrera: un nombre con `/` o `..` escribiría fuera de `local`.
            for child in fs.list(remote)?.into_iter().filter(|child| super::safe_name(&child.name)) {
                let name = child.name.clone();
                download_tree(fs, &join(remote, &name), &child, &local.join(&name), progress)?;
            }
            Ok(())
        }
        RemoteKind::Symlink { .. } => {
            let target = fs.read_link(remote)?;
            std::os::unix::fs::symlink(target, local)
        }
        RemoteKind::File => {
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = File::options().write(true).create_new(true).mode(0o644).open(local)?;
            fs.read(remote, &mut file, Some(progress))?;
            file.sync_all()?;
            crate::ops::mark_downloaded(local);
            if let Some(time) = entry.modified {
                let _ = file.set_modified(time);
            }
            Ok(())
        }
        RemoteKind::Other => Err(io::Error::new(io::ErrorKind::Unsupported, "tipo de fichero no soportado")),
    }
}

fn stat_existing(fs: &mut Session, path: &str) -> io::Result<RemoteEntry> {
    let entry = fs.stat(path);
    fs.check(entry)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{path}: no existe")))
}

// ----------------------------------------------------------------- subir ----

/// Sube `sources` (locales) a la carpeta remota `dest`. Al mover, el origen local se borra
/// solo tras publicar la copia completa.
pub fn upload(sources: &[PathBuf], dest: &RemotePath, op: Op, progress: &Progress) -> Report {
    let mut report = Report::default();
    let mut fs = match session(&dest.connection) {
        Ok(fs) => fs,
        Err(e) => return failed(&dest.label(), e),
    };
    for (index, source) in sources.iter().enumerate() {
        let name = ops::file_name(source);
        if progress.is_cancelled() {
            report.errors.push(error(name, io::Error::new(io::ErrorKind::Interrupted, "cancelado")));
            break;
        }
        let is_dir = fs::symlink_metadata(source).is_ok_and(|m| m.is_dir());
        let temp = join(&dest.path, &format!(".fex-upload-{}-{index}", nanos()));
        let result = upload_tree(&mut *fs, source, &temp, progress)
            .and_then(|()| publish(&mut fs, &temp, &dest.path, &name, is_dir, None));
        let result = fs.check(result);
        match result {
            Ok(target) => {
                report.done += 1;
                report.created.push(super::name(&target).into());
                if op == Op::Copy
                    && let Ok(Some(entry)) = fs.stat(&target)
                {
                    let snapshot = Snapshot::from(&entry);
                    report.remote_created.push(Created { path: RemotePath::new(&dest.connection, target), snapshot, new_folder: false });
                }
                if op == Op::Move
                    && let Err(e) = ops::remove_any(source)
                {
                    report.errors.push(error(name, e));
                }
            }
            Err(e) => {
                // Nada a medias: el temporal se quita.
                let _ = remove_tree(&mut *fs, &temp);
                report.errors.push(error(name, e));
            }
        }
    }
    report
}

// ------------------------------------------------------------------ bajar ----

/// Baja `sources` a la carpeta local `dest`. Al mover, se borran del servidor tras publicar.
pub fn download(sources: &[RemotePath], dest: &Path, op: Op, progress: &Progress) -> Report {
    let mut report = Report::default();
    for source in sources {
        let name = source.name().to_owned();
        if progress.is_cancelled() {
            report.errors.push(error(name, io::Error::new(io::ErrorKind::Interrupted, "cancelado")));
            break;
        }
        match download_one(source, dest, op, progress) {
            Ok(path) => {
                report.done += 1;
                report.created.push(path.file_name().unwrap_or_default().to_os_string());
                report.created_paths.push(path);
            }
            Err(e) => report.errors.push(error(name, e)),
        }
    }
    report
}

fn download_one(source: &RemotePath, dest: &Path, op: Op, progress: &Progress) -> io::Result<PathBuf> {
    let mut fs = session(&source.connection)?;
    let entry = stat_existing(&mut fs, &source.path)?;
    let staging = tempfile::Builder::new().prefix(".fex-download-").tempdir_in(dest)?;
    let staged = staging.path().join(source.name());
    let result = download_tree(&mut *fs, &source.path, &entry, &staged, progress);
    fs.check(result)?;
    let published = ops::publish(&staged, dest, source.name(), entry.is_dir())?;
    if op == Op::Move {
        let removed = remove_tree(&mut *fs, &source.path);
        fs.check(removed)?;
    }
    Ok(published)
}

// ----------------------------------------------------------------- copiar ----

/// Copia o mueve elementos remotos a otra carpeta remota (del mismo servidor o de otro).
pub fn copy(sources: &[RemotePath], dest: &RemotePath, op: Op, label: &str, progress: &Progress) -> Report {
    let mut report = Report::default();
    for (index, source) in sources.iter().enumerate() {
        let name = source.name().to_owned();
        if progress.is_cancelled() {
            report.errors.push(error(name, io::Error::new(io::ErrorKind::Interrupted, "cancelado")));
            break;
        }
        let same_server = source.connection == dest.connection;
        let same_dir = same_server && source.parent().as_ref() == Some(dest);
        if op == Op::Move && same_dir {
            report.created.push(name.into());
            report.done += 1;
            continue;
        }
        let result = if op == Op::Move && same_server {
            move_within(source, dest)
        } else {
            copy_through_local(source, dest, if same_dir { Some(label) } else { None }, index, progress).and_then(|target| {
                if op == Op::Move {
                    let mut fs = session(&source.connection)?;
                    let removed = remove_tree(&mut *fs, &source.path);
                    fs.check(removed)?;
                }
                Ok(target)
            })
        };
        match result {
            Ok(target) => {
                report.done += 1;
                report.created.push(super::name(&target).into());
                let target = RemotePath::new(&dest.connection, target);
                if op == Op::Move && same_server {
                    report.remote_moved.push((source.clone(), target));
                } else if op == Op::Copy
                    && let Ok(mut fs) = session(&dest.connection)
                    && let Ok(Some(entry)) = fs.stat(&target.path)
                {
                    report.remote_created.push(Created { path: target, snapshot: Snapshot::from(&entry), new_folder: false });
                }
            }
            Err(e) => report.errors.push(error(name, e)),
        }
    }
    report
}

fn move_within(source: &RemotePath, dest: &RemotePath) -> io::Result<String> {
    let mut fs = session(&source.connection)?;
    let entry = stat_existing(&mut fs, &source.path)?;
    if entry.is_dir() && (dest.path == source.path || dest.path.starts_with(&join(&source.path, ""))) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no se puede mover una carpeta dentro de sí misma"));
    }
    let result = publish(&mut fs, &source.path, &dest.path, source.name(), entry.is_dir(), None);
    fs.check(result)
}

/// Baja a un temporal local y sube. Sirve entre servidores distintos y para duplicar.
fn copy_through_local(source: &RemotePath, dest: &RemotePath, label: Option<&str>, index: usize, progress: &Progress) -> io::Result<String> {
    let staging = tempfile::Builder::new().prefix(".fex-remote-copy-").tempdir()?;
    let staged = staging.path().join(source.name());
    let is_dir = {
        let mut fs = session(&source.connection)?;
        let entry = stat_existing(&mut fs, &source.path)?;
        if entry.is_dir() && source.connection == dest.connection && dest.path.starts_with(&join(&source.path, "")) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no se puede copiar una carpeta dentro de sí misma"));
        }
        let result = download_tree(&mut *fs, &source.path, &entry, &staged, progress);
        fs.check(result)?;
        entry.is_dir()
    };
    let mut fs = session(&dest.connection)?;
    let temp = join(&dest.path, &format!(".fex-upload-{}-{index}", nanos()));
    let result = upload_tree(&mut *fs, &staged, &temp, progress)
        .and_then(|()| publish(&mut fs, &temp, &dest.path, source.name(), is_dir, label));
    let result = fs.check(result);
    if result.is_err() {
        let _ = remove_tree(&mut *fs, &temp);
    }
    result
}

// ------------------------------------------------ renombrar, carpeta, borrar ----

pub fn rename(source: &RemotePath, new_name: &str) -> Report {
    if !ops::validate_name(new_name) {
        return failed(new_name, io::Error::new(io::ErrorKind::InvalidInput, "nombre no válido"));
    }
    let Some(parent) = source.parent() else { return failed(source.name(), io::ErrorKind::InvalidInput.into()) };
    let target = parent.join(new_name);
    let result = session(&source.connection).and_then(|mut fs| {
        let renamed = fs.rename(&source.path, &target.path);
        fs.check(renamed)
    });
    match result {
        Ok(()) => Report {
            done: 1,
            created: vec![new_name.into()],
            remote_moved: vec![(source.clone(), target)],
            ..Report::default()
        },
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Report { errors: vec![OpError::Exists(new_name.to_owned())], ..Report::default() }
        }
        Err(e) => failed(source.name(), e),
    }
}

/// Carpeta nueva con un nombre libre. `remote_created` lleva la carpeta para deshacer.
pub fn mkdir(dest: &RemotePath, base: &str) -> Report {
    let result = session(&dest.connection).and_then(|mut fs| {
        for _ in 0..100 {
            let name = unique(&mut fs, &dest.path, base, true, None);
            match fs.mkdir(&join(&dest.path, &name)) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                result => return fs.check(result).map(|()| name),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    });
    match result {
        Ok(name) => Report {
            done: 1,
            remote_created: vec![Created {
                path: dest.join(&name),
                snapshot: Snapshot { kind: RemoteKind::Dir, size: None, modified: None },
                new_folder: true,
            }],
            created: vec![name.into()],
            ..Report::default()
        },
        Err(e) => failed(base, e),
    }
}

/// Borrado permanente (los servidores remotos no tienen papelera).
pub fn delete(items: &[RemotePath], progress: &Progress) -> Report {
    let mut report = Report::default();
    for item in items {
        if progress.is_cancelled() {
            report.errors.push(error(item.name(), io::Error::new(io::ErrorKind::Interrupted, "cancelado")));
            break;
        }
        let result = session(&item.connection).and_then(|mut fs| {
            let removed = remove_tree(&mut *fs, &item.path);
            fs.check(removed)
        });
        match result {
            Ok(()) => report.done += 1,
            Err(e) => report.errors.push(error(item.name(), e)),
        }
    }
    report
}

// ---------------------------------------------------------------- deshacer ----

pub fn revert(change: Change) -> Report {
    let mut report = Report::default();
    match change {
        Change::Created(created) => {
            for item in created {
                let result = session(&item.path.connection).and_then(|mut fs| {
                    let now = stat_existing(&mut fs, &item.path.path)?;
                    // Una carpeta nueva no guarda fecha: basta con que siga siendo carpeta, y
                    // `rmdir` falla si ya tiene algo dentro.
                    let same = if item.new_folder { now.is_dir() } else { Snapshot::from(&now) == item.snapshot };
                    if !same {
                        return Err(io::Error::other("cambió desde que se creó: no se toca"));
                    }
                    let removed =
                        if item.new_folder { fs.rmdir(&item.path.path) } else { remove_tree(&mut *fs, &item.path.path) };
                    fs.check(removed)
                });
                match result {
                    Ok(()) => report.done += 1,
                    Err(e) => report.errors.push(error(item.path.name(), e)),
                }
            }
        }
        Change::Moved(pairs) => {
            for (original, now) in pairs {
                let result = session(&original.connection).and_then(|mut fs| {
                    let renamed = fs.rename(&now.path, &original.path);
                    fs.check(renamed)
                });
                match result {
                    Ok(()) => {
                        report.done += 1;
                        report.created.push(original.name().into());
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        report.errors.push(OpError::Exists(original.name().to_owned()))
                    }
                    Err(e) => report.errors.push(error(now.name(), e)),
                }
            }
        }
    }
    report
}

fn failed(name: &str, e: io::Error) -> Report {
    Report { errors: vec![error(name, e)], ..Report::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::fake;

    #[test]
    fn upload_publishes_whole_trees_and_never_overwrites() {
        let tree = fake::server("up");
        let local = tempfile::tempdir().unwrap();
        fs::create_dir_all(local.path().join("docs/sub")).unwrap();
        fs::write(local.path().join("docs/a.txt"), "a").unwrap();
        fs::write(local.path().join("docs/sub/b.txt"), "b").unwrap();
        std::os::unix::fs::symlink("a.txt", local.path().join("docs/enlace")).unwrap();
        fake::mkdir(&tree, "/home/docs");

        let dest = RemotePath::new("up", "/home");
        let progress = Progress::default();
        let report = upload(&[local.path().join("docs")], &dest, Op::Copy, &progress);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        // Ocupado: se publica con otro nombre y lo existente queda igual.
        assert_eq!(fake::read(&tree, "/home/docs (2)/sub/b.txt").unwrap(), b"b");
        assert!(fake::exists(&tree, "/home/docs (2)/enlace"));
        assert!(!fake::paths(&tree).iter().any(|p| p.contains(".fex-upload")), "sin temporales");
        assert_eq!(report.remote_created.len(), 1);
        assert_eq!(progress.bytes.load(std::sync::atomic::Ordering::Relaxed), 2);

        // Deshacer borra lo subido; si cambió, no lo toca.
        let undo = revert(Change::Created(report.remote_created.clone()));
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(!fake::exists(&tree, "/home/docs (2)"));
        let again = upload(&[local.path().join("docs/a.txt")], &dest, Op::Copy, &progress);
        fake::write(&tree, "/home/a.txt", b"cambiado");
        assert_eq!(revert(Change::Created(again.remote_created)).errors.len(), 1);
        assert_eq!(fake::read(&tree, "/home/a.txt").unwrap(), b"cambiado");
    }

    #[test]
    fn moving_up_deletes_the_local_source_only_after_publishing() {
        let tree = fake::server("move-up");
        let local = tempfile::tempdir().unwrap();
        fs::write(local.path().join("f.txt"), "f").unwrap();
        let report = upload(&[local.path().join("f.txt")], &RemotePath::new("move-up", "/home"), Op::Move, &Progress::default());
        assert!(report.errors.is_empty());
        assert!(!local.path().join("f.txt").exists());
        assert_eq!(fake::read(&tree, "/home/f.txt").unwrap(), b"f");
        assert!(report.remote_created.is_empty(), "mover entre local y remoto no se deshace");
    }

    #[test]
    fn download_and_move_down() {
        let tree = fake::server("down");
        fake::mkdir(&tree, "/home/d");
        fake::write(&tree, "/home/d/x.txt", b"x");
        let local = tempfile::tempdir().unwrap();
        fs::create_dir(local.path().join("d")).unwrap();
        let report = download(&[RemotePath::new("down", "/home/d")], local.path(), Op::Copy, &Progress::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.created_paths, [local.path().join("d (2)")]);
        assert_eq!(fs::read_to_string(local.path().join("d (2)/x.txt")).unwrap(), "x");
        assert!(fake::exists(&tree, "/home/d"));

        let report = download(&[RemotePath::new("down", "/home/d")], local.path(), Op::Move, &Progress::default());
        assert!(report.errors.is_empty());
        assert!(!fake::exists(&tree, "/home/d"));
        assert_eq!(fs::read_dir(local.path()).unwrap().count(), 3, "sin temporales");
    }

    #[test]
    fn copy_move_rename_mkdir_delete_and_undo_within_and_between_servers() {
        let a = fake::server("srv-a");
        let b = fake::server("srv-b");
        fake::mkdir(&a, "/home/in");
        fake::write(&a, "/home/f.txt", b"f");
        let home = RemotePath::new("srv-a", "/home");
        let file = home.join("f.txt");

        // Duplicar en la misma carpeta: "f (copia).txt".
        let report = copy(&[file.clone()], &home, Op::Copy, "copia", &Progress::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fake::read(&a, "/home/f (copia).txt").unwrap(), b"f");

        // Mover dentro del servidor es un rename, y se deshace.
        let report = copy(&[file.clone()], &home.join("in"), Op::Move, "copia", &Progress::default());
        assert!(report.errors.is_empty());
        assert!(fake::exists(&a, "/home/in/f.txt") && !fake::exists(&a, "/home/f.txt"));
        revert(Change::Moved(report.remote_moved));
        assert!(fake::exists(&a, "/home/f.txt") && !fake::exists(&a, "/home/in/f.txt"));

        // Una carpeta no entra en sí misma.
        let report = copy(&[home.join("in")], &home.join("in"), Op::Move, "copia", &Progress::default());
        assert_eq!(report.errors.len(), 1);

        // Entre servidores: copiar y mover.
        let report = copy(&[file.clone()], &RemotePath::new("srv-b", "/home"), Op::Move, "copia", &Progress::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fake::read(&b, "/home/f.txt").unwrap(), b"f");
        assert!(!fake::exists(&a, "/home/f.txt"));

        // Renombrar no pisa; nueva carpeta con nombre libre; borrar recursivo.
        let moved = RemotePath::new("srv-b", "/home/f.txt");
        fake::write(&b, "/home/g.txt", b"g");
        assert!(matches!(rename(&moved, "g.txt").errors.as_slice(), [OpError::Exists(_)]));
        let renamed = rename(&moved, "h.txt");
        assert!(fake::exists(&b, "/home/h.txt"));
        revert(Change::Moved(renamed.remote_moved));
        assert!(fake::exists(&b, "/home/f.txt"));
        let folder = mkdir(&RemotePath::new("srv-b", "/home"), "Nueva");
        let folder2 = mkdir(&RemotePath::new("srv-b", "/home"), "Nueva");
        assert_eq!(folder2.created, [std::ffi::OsString::from("Nueva (2)")]);
        assert!(revert(Change::Created(folder.remote_created)).errors.is_empty());
        assert!(!fake::exists(&b, "/home/Nueva"));
        fake::write(&b, "/home/Nueva (2)/dentro", b"x");
        assert_eq!(delete(&[RemotePath::new("srv-b", "/home/Nueva (2)")], &Progress::default()).done, 1);
        assert!(!fake::exists(&b, "/home/Nueva (2)/dentro"));
    }

    #[test]
    fn hostile_names_never_escape_the_download_folder() {
        let tree = fake::server("hostile");
        fake::mkdir(&tree, "/home/d");
        fake::write(&tree, "/home/d/ok.txt", b"ok");
        // El servidor falso devuelve el nombre tal cual: "../escape.txt" dentro de /home/d.
        fake::write(&tree, "/home/d/../escape.txt", b"mal");
        let local = tempfile::tempdir().unwrap();
        let report = download(&[RemotePath::new("hostile", "/home/d")], local.path(), Op::Copy, &Progress::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(local.path().join("d/ok.txt").exists());
        assert!(!local.path().join("escape.txt").exists(), "nada fuera de la carpeta");
    }

    #[test]
    fn list_hides_dotfiles_unless_asked() {
        let tree = fake::server("list");
        fake::write(&tree, "/home/.oculto", b"");
        fake::write(&tree, "/home/visible", b"");
        let home = RemotePath::new("list", "/home");
        assert_eq!(super::super::list(&home, false).unwrap().len(), 1);
        assert_eq!(super::super::list(&home, true).unwrap().len(), 2);
        assert_eq!(super::super::start_path("list").unwrap(), "/home");
    }
}
