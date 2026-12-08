//! Backends (sistema de ficheros local, Amazon S3) detrás de una interfaz común.
//!
//! - [`Location`]: dónde está el usuario (un directorio, un prefijo de S3…).
//! - [`Item`]: algo concreto sobre lo que actuar (un fichero, una carpeta, un objeto…).
//! - [`Capabilities`]: qué sabe hacer cada backend. La interfaz se adapta sola.
//! - Operaciones ([`paste`], [`delete`], [`rename`], [`mkdir`]): eligen el motor según el
//!   origen y el destino. Todas devuelven un [`Report`] y se ejecutan en un hilo de trabajo.
//!
//! Para añadir un backend: una variante en `Location` e `Item`, sus capacidades y los
//! brazos que falten en estos `match`. El compilador señala todos los sitios.

use std::{
    ffi::{OsStr, OsString},
    io,
    path::PathBuf,
};

use crate::{
    fs::{self, Entry},
    ops::{self, Op, OpError, Progress, Report},
    remote::{self, RemotePath},
    s3,
    undo::{Undo, UndoKind},
};

/// Each backend retains its own location and entry identifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Local(PathBuf),
    S3(s3::Location),
    /// Carpeta de un servidor SFTP o FTP.
    Remote(RemotePath),
}

impl Location {
    /// Nombre corto del backend, para la telemetría.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Location::Local(_) => "local",
            Location::S3(_) => "s3",
            Location::Remote(_) => "remote",
        }
    }
}

/// Un elemento concreto de algún backend: lo que se copia, mueve o borra.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Local(PathBuf),
    S3(s3::Object),
    Remote(RemotePath),
}

impl Item {
    pub fn name(&self) -> String {
        match self {
            Self::Local(path) => ops::file_name(path),
            Self::S3(object) => object.name().to_owned(),
            Self::Remote(path) => path.name().to_owned(),
        }
    }

    /// Texto para el portapapeles del sistema: rutas o URIs `s3://`.
    pub fn to_clipboard(&self) -> String {
        match self {
            Self::Local(path) => path.to_string_lossy().into_owned(),
            Self::S3(object) => object.uri(),
            Self::Remote(path) => path.uri(),
        }
    }
}

/// Qué sabe hacer un backend. Los comandos consultan esto en vez de preguntar
/// "¿es local?", así un backend nuevo solo declara lo que soporta.
#[derive(Clone, Copy, Default)]
pub struct Capabilities {
    /// Pegar, renombrar, borrar y crear carpetas aquí.
    pub write: bool,
    /// Mover a la papelera (si no, borrar es permanente).
    pub trash: bool,
    /// Abrir ficheros con la aplicación del sistema.
    pub open_files: bool,
    /// Descargar entradas a un directorio local elegido.
    pub download: bool,
    /// Detectar cambios y refrescar solo.
    pub watch: bool,
    /// Tiene ficheros ocultos que alternar.
    pub hidden_files: bool,
    /// Rellenar tamaño y fecha en una segunda pasada.
    pub stat_pass: bool,
    /// Se puede fijar en la barra lateral.
    pub pin: bool,
}

impl Location {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub fn capabilities(&self) -> Capabilities {
        match self {
            Self::Local(_) => Capabilities {
                write: true,
                trash: true,
                open_files: true,
                download: false,
                watch: true,
                hidden_files: true,
                stat_pass: true,
                pin: true,
            },
            Self::S3(s3::Location::Prefix { .. }) => Capabilities { write: true, download: true, ..Default::default() },
            Self::S3(_) => Capabilities::default(),
            // Sin papelera: borrar pide confirmación y es permanente.
            Self::Remote(_) => Capabilities { write: true, download: true, hidden_files: true, ..Default::default() },
        }
    }

    pub async fn list(self, show_hidden: bool) -> io::Result<Vec<Entry>> {
        match self {
            Self::Local(path) => fs::list_dir(&path, show_hidden),
            Self::S3(location) => s3::list(location).await,
            Self::Remote(location) => remote::list(&location, show_hidden),
        }
    }

    pub fn entry_label(&self, entry: &Entry) -> String {
        let key = entry.name.to_string_lossy();
        if let Self::S3(s3::Location::Prefix { prefix, .. }) = self
            && let Some(label) = key.strip_prefix(prefix)
        {
            return label.to_owned();
        }
        key.into_owned()
    }

    /// Nombre editable de una entrada (sin prefijo ni barra final).
    pub fn entry_name(&self, entry: &Entry) -> String {
        let label = self.entry_label(entry);
        match self {
            Self::S3(_) => label.trim_end_matches('/').to_owned(),
            Self::Local(_) | Self::Remote(_) => label,
        }
    }

    /// El elemento que representa una entrada del listado. `None` para buckets.
    pub fn item(&self, entry: &Entry) -> Option<Item> {
        match self {
            Self::Local(path) => Some(Item::Local(path.join(&entry.name))),
            Self::S3(location) => {
                let mut object = location.as_object()?;
                object.key = entry.name.to_str()?.to_owned();
                Some(Item::S3(object))
            }
            Self::Remote(location) => Some(Item::Remote(location.join(entry.name.to_str()?))),
        }
    }

    pub fn child(&self, entry: &Entry) -> Option<Self> {
        if !entry.kind.is_dir() {
            return None;
        }
        match self {
            Self::Local(path) => Some(Self::Local(path.join(&entry.name))),
            Self::S3(location) => location.child(entry.name.to_str()?).map(Self::S3),
            Self::Remote(location) => Some(Self::Remote(location.join(entry.name.to_str()?))),
        }
    }

    pub fn parent(&self) -> Option<(Self, OsString)> {
        match self {
            Self::Local(path) => Some((
                Self::Local(path.parent()?.to_path_buf()),
                path.file_name().unwrap_or(OsStr::new("")).to_os_string(),
            )),
            Self::S3(location) => {
                let (parent, child) = location.parent()?;
                Some((Self::S3(parent), child.into()))
            }
            Self::Remote(location) => Some((Self::Remote(location.parent()?), location.name().into())),
        }
    }
}

// ------------------------------------------------------------ operaciones ---

fn unsupported(what: &str) -> Report {
    Report {
        errors: vec![OpError::Io(what.to_owned(), io::Error::new(io::ErrorKind::Unsupported, "no se puede escribir aquí"))],
        ..Report::default()
    }
}

/// Separa los elementos por backend, conservando el orden dentro de cada grupo.
fn split(items: Vec<Item>) -> (Vec<PathBuf>, Vec<s3::Object>, Vec<RemotePath>) {
    let mut local = Vec::new();
    let mut s3 = Vec::new();
    let mut servers = Vec::new();
    for item in items {
        match item {
            Item::Local(path) => local.push(path),
            Item::S3(object) => s3.push(object),
            Item::Remote(path) => servers.push(path),
        }
    }
    (local, s3, servers)
}

/// Entre S3 y un servidor SFTP/FTP no hay copia directa.
fn not_between_s3_and_servers(count: usize) -> Report {
    Report {
        errors: vec![OpError::Io(
            format!("{count}"),
            io::Error::new(io::ErrorKind::Unsupported, "copiar entre S3 y un servidor SFTP/FTP no está soportado"),
        )],
        ..Report::default()
    }
}

fn merge(mut a: Report, b: Report) -> Report {
    a.created.extend(b.created);
    a.created_paths.extend(b.created_paths);
    a.pairs.extend(b.pairs);
    a.trashed.extend(b.trashed);
    a.s3_created.extend(b.s3_created);
    a.s3_moved.extend(b.s3_moved);
    a.remote_created.extend(b.remote_created);
    a.remote_moved.extend(b.remote_moved);
    a.done += b.done;
    a.errors.extend(b.errors);
    a.retry = a.retry.or(b.retry);
    a
}

/// Copia o mueve `items` (de cualquier backend) a `dest`.
pub async fn paste(items: Vec<Item>, dest: Location, op: Op, label: &'static str, progress: Progress) -> Report {
    let (local, remote, servers) = split(items);
    // Total para el porcentaje. Con orígenes remotos no se conoce sin listar: solo bytes.
    if remote.is_empty() && servers.is_empty() {
        let dir = match &dest {
            Location::Local(dir) => Some(dir.as_path()),
            Location::S3(_) | Location::Remote(_) => None,
        };
        if let Some(total) = Progress::bytes_to_transfer(&local, dir, op, progress.cancel_flag()) {
            progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let mut report = Report::default();
    match &dest {
        Location::Local(dir) => {
            if !local.is_empty() {
                report = merge(report, ops::paste_progress(&local, dir, op, label, Some(&progress)));
            }
            if !remote.is_empty() {
                report = merge(report, s3::download(remote, dir.clone(), op, progress.clone()).await);
            }
            if !servers.is_empty() {
                report = merge(report, remote::ops::download(&servers, dir, op, &progress));
            }
        }
        Location::S3(location) => {
            let Some(prefix) = location.as_object() else { return unsupported(&location.label()) };
            if !local.is_empty() {
                report = merge(report, s3::upload(local, prefix.clone(), op, progress.clone()).await);
            }
            if !remote.is_empty() {
                report = merge(report, s3::copy(remote, prefix, op, label, progress).await);
            }
            if !servers.is_empty() {
                report = merge(report, not_between_s3_and_servers(servers.len()));
            }
        }
        Location::Remote(dir) => {
            if !local.is_empty() {
                report = merge(report, remote::ops::upload(&local, dir, op, &progress));
            }
            if !servers.is_empty() {
                report = merge(report, remote::ops::copy(&servers, dir, op, label, &progress));
            }
            if !remote.is_empty() {
                report = merge(report, not_between_s3_and_servers(remote.len()));
            }
        }
    }
    report
}

/// Pegar reemplazando: cada destino ocupado va antes a la papelera (recuperable; nunca se
/// sobrescribe en sitio). Si no se puede mandar a la papelera, ese elemento no se pega.
pub async fn replace_and_paste(
    sources: Vec<PathBuf>,
    replaced: Vec<(PathBuf, PathBuf)>,
    dest: PathBuf,
    op: Op,
    label: &'static str,
    progress: Progress,
) -> Report {
    let mut trashed = Report::default();
    let mut skip = Vec::new();
    for (source, target) in replaced {
        let report = ops::trash(std::slice::from_ref(&target));
        if !report.errors.is_empty() {
            skip.push(source);
        }
        trashed = merge(trashed, Report { done: 0, ..report });
    }
    let sources: Vec<Item> = sources.into_iter().filter(|source| !skip.contains(source)).map(Item::Local).collect();
    let pasted = paste(sources, Location::Local(dest), op, label, progress).await;
    merge(pasted, Report { created: Vec::new(), created_paths: Vec::new(), ..trashed })
}

/// Pegar fusionando: carpeta sobre carpeta se combina ([`ops::merge_into`]); el resto de
/// conflictos se reemplaza como en [`replace_and_paste`]; lo demás se pega sin más.
pub async fn merge_and_paste(
    sources: Vec<PathBuf>,
    taken: Vec<(PathBuf, PathBuf)>,
    dest: PathBuf,
    op: Op,
    label: &'static str,
    progress: Progress,
) -> Report {
    if let Some(total) = Progress::bytes_to_transfer(&sources, Some(&dest), op, progress.cancel_flag()) {
        progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
    }
    let mut report = Report::default();
    for source in &sources {
        let target = taken.iter().find(|(taken, _)| taken == source).map(|(_, target)| target);
        let both_dirs = |target: &PathBuf| {
            std::fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir())
                && std::fs::symlink_metadata(target).is_ok_and(|meta| meta.is_dir())
        };
        match target {
            Some(target) if both_dirs(target) => ops::merge_into(source, target, op, label, Some(&progress), &mut report),
            Some(target) => {
                let trashed = ops::trash(std::slice::from_ref(target));
                if trashed.errors.is_empty() {
                    report.trashed.extend(trashed.trashed);
                    report = merge(report, ops::paste_progress(std::slice::from_ref(source), &dest, op, label, Some(&progress)));
                } else {
                    report.errors.extend(trashed.errors);
                }
            }
            None => report = merge(report, ops::paste_progress(std::slice::from_ref(source), &dest, op, label, Some(&progress))),
        }
    }
    report
}

/// Borrado permanente.
pub async fn delete(items: Vec<Item>, progress: Progress) -> Report {
    let (local, remote, servers) = split(items);
    let mut report = Report::default();
    if !local.is_empty() {
        report = merge(report, ops::delete(&local));
    }
    if !remote.is_empty() {
        report = merge(report, s3::delete(remote, progress.clone()).await);
    }
    if !servers.is_empty() {
        report = merge(report, remote::ops::delete(&servers, &progress));
    }
    report
}

/// Renombrar en el sitio. Local es un único `rename(2)`; S3 copia y borra.
pub async fn rename(item: Item, new_name: String) -> Report {
    match item {
        Item::Local(path) => {
            let (Some(dir), Some(from)) = (path.parent(), path.file_name()) else { return unsupported(&ops::file_name(&path)) };
            match ops::rename(dir, from, &new_name) {
                Ok(()) => Report {
                    done: 1,
                    created: vec![new_name.clone().into()],
                    created_paths: vec![dir.join(&new_name)],
                    pairs: vec![(path.clone(), dir.join(&new_name))],
                    ..Report::default()
                },
                Err(ops::NameError::Exists(name)) => Report { errors: vec![OpError::Exists(name)], ..Report::default() },
                Err(ops::NameError::Invalid) => Report {
                    errors: vec![OpError::Io(new_name, io::Error::new(io::ErrorKind::InvalidInput, "nombre no válido"))],
                    ..Report::default()
                },
                Err(ops::NameError::Io(error)) => {
                    Report { errors: vec![OpError::Io(ops::file_name(&path), error)], ..Report::default() }
                }
            }
        }
        Item::S3(object) => s3::rename(object, new_name).await,
        Item::Remote(path) => remote::ops::rename(&path, &new_name),
    }
}

/// Nueva carpeta con un nombre libre. `created` lleva el nombre/clave elegido.
pub async fn mkdir(dest: Location, base: &'static str) -> Report {
    match dest {
        Location::Local(dir) => match ops::mkdir(&dir, base) {
            Ok(name) => Report {
                done: 1,
                created_paths: vec![dir.join(&name)],
                created: vec![name],
                ..Report::default()
            },
            Err(ops::NameError::Io(error)) => Report { errors: vec![OpError::Io(base.into(), error)], ..Report::default() },
            Err(_) => unsupported(base),
        },
        Location::S3(location) => match location.as_object() {
            Some(prefix) => s3::mkdir(prefix, base).await,
            None => unsupported(&location.label()),
        },
        Location::Remote(dir) => remote::ops::mkdir(&dir, base),
    }
}

/// Qué apilar en "deshacer" tras pegar. Mover entre backends no se puede deshacer: el
/// origen ya no existe en el mismo sitio.
pub fn paste_undo(report: &Report, op: Op) -> Option<Undo> {
    if !report.s3_created.is_empty() {
        return Some(Undo::S3 { kind: UndoKind::Copy, change: s3::Change::Created(report.s3_created.clone()) });
    }
    if !report.s3_moved.is_empty() {
        return Some(Undo::S3 { kind: UndoKind::Move, change: s3::Change::Moved(report.s3_moved.clone()) });
    }
    if !report.remote_created.is_empty() {
        return Some(Undo::Remote { kind: UndoKind::Copy, change: remote::ops::Change::Created(report.remote_created.clone()) });
    }
    if !report.remote_moved.is_empty() {
        return Some(Undo::Remote { kind: UndoKind::Move, change: remote::ops::Change::Moved(report.remote_moved.clone()) });
    }
    let restore = (!report.trashed.is_empty()).then(|| Undo::Trash { paths: report.trashed.clone() });
    match (paste_undo_inner(report, op), restore) {
        (Some(pasted), Some(restore)) => Some(Undo::Then { first: Box::new(pasted), then: Box::new(restore) }),
        (pasted, restore) => pasted.or(restore),
    }
}

fn paste_undo_inner(report: &Report, op: Op) -> Option<Undo> {
    match op {
        // Copias locales y descargas: deshacer = mandar lo creado a la papelera.
        Op::Copy if !report.created_paths.is_empty() => Some(Undo::Copy { created: report.created_paths.clone() }),
        Op::Move if !report.pairs.is_empty() => Some(Undo::Move { pairs: report.pairs.clone() }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;

    /// dst/proj tiene a.txt (viejo) y keep.txt; src/proj tiene a.txt (nuevo), new.txt y sub/b.txt.
    fn trees() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (src, dst) = (root.path().join("src/proj"), root.path().join("dst/proj"));
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a.txt"), "nuevo").unwrap();
        fs::write(src.join("new.txt"), "n").unwrap();
        fs::write(src.join("sub/b.txt"), "b").unwrap();
        fs::write(dst.join("a.txt"), "viejo").unwrap();
        fs::write(dst.join("keep.txt"), "k").unwrap();
        (root, src, dst)
    }

    fn merge_paste(src: &Path, dst: &Path, op: Op) -> Report {
        let dest = dst.parent().unwrap().to_path_buf();
        let taken = ops::conflicts(&[src.to_path_buf()], &dest);
        assert_eq!(taken.len(), 1);
        futures::executor::block_on(merge_and_paste(vec![src.to_path_buf()], taken, dest, op, "copia", Progress::default()))
    }

    #[test]
    fn merging_a_copy_combines_folders_and_undo_restores_everything() {
        let (_root, src, dst) = trees();
        let report = merge_paste(&src, &dst, Op::Copy);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "nuevo");
        assert_eq!(fs::read_to_string(dst.join("keep.txt")).unwrap(), "k");
        assert!(dst.join("new.txt").exists() && dst.join("sub/b.txt").exists());
        assert!(src.join("a.txt").exists(), "copiar no toca el origen");
        assert_eq!(report.trashed.len(), 1);

        let undo = paste_undo(&report, Op::Copy).unwrap().guard().unwrap();
        let reverted = undo.revert();
        assert!(reverted.errors.is_empty(), "{:?}", reverted.errors);
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "viejo");
        assert!(dst.join("keep.txt").exists());
        assert!(!dst.join("new.txt").exists() && !dst.join("sub").exists());
    }

    #[test]
    fn merging_a_move_empties_the_source_and_undo_puts_it_back() {
        let (_root, src, dst) = trees();
        let report = merge_paste(&src, &dst, Op::Move);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(!src.exists(), "la carpeta de origen vacía se quita");
        assert_eq!(fs::read_to_string(dst.join("sub/b.txt")).unwrap(), "b");

        let undo = paste_undo(&report, Op::Move).unwrap().guard().unwrap();
        let reverted = undo.revert();
        assert!(reverted.errors.is_empty(), "{:?}", reverted.errors);
        assert_eq!(fs::read_to_string(src.join("a.txt")).unwrap(), "nuevo");
        assert_eq!(fs::read_to_string(src.join("sub/b.txt")).unwrap(), "b");
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "viejo");
        assert!(!dst.join("new.txt").exists());
    }
}
