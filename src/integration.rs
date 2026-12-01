//! Integración con el escritorio: qué abrir cuando otra aplicación pide una ruta, y cómo
//! hacerse explorador predeterminado.
//!
//! - `fex RUTA` y `fex file:///…`: una carpeta se abre; un fichero abre su carpeta con él
//!   seleccionado (lo que piden "Mostrar en la carpeta" y `xdg-open` de una descarga).
//! - Linux: `org.freedesktop.FileManager1` por D-Bus (ver `app::file_manager1`), que usan
//!   Firefox, Chromium y otros para "Mostrar en la carpeta".

use std::{
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Qué abrir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Folder(PathBuf),
    /// Abrir `dir` con `name` seleccionado.
    Item { dir: PathBuf, name: std::ffi::OsString },
}

impl Target {
    pub fn dir(&self) -> &Path {
        match self {
            Self::Folder(dir) | Self::Item { dir, .. } => dir,
        }
    }
}

/// `file:///home/ana/a%20b.txt` → `/home/ana/a b.txt`. Otros esquemas: `None`.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file://localhost/ruta` o `file:///ruta`; otro host no es un fichero local.
    let path = if rest.starts_with('/') { rest } else { rest.strip_prefix("localhost")? };
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(path).collect();
    Some(PathBuf::from(OsStr::from_bytes(&bytes)))
}

/// Interpreta un argumento (ruta o URI `file://`). Un fichero (o algo que ya no existe pero
/// tiene carpeta) → su carpeta con él seleccionado.
pub fn target(arg: &OsStr) -> Target {
    let path = arg.to_str().and_then(|text| text.starts_with("file://").then(|| uri_to_path(text)).flatten());
    let path = path.unwrap_or_else(|| PathBuf::from(arg));
    if path.is_dir() {
        return Target::Folder(path);
    }
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) if dir.is_dir() => Target::Item { dir: dir.to_path_buf(), name: name.to_os_string() },
        _ => Target::Folder(path),
    }
}

/// Agrupa las rutas que pide `ShowItems` por carpeta: una ventana por carpeta.
pub fn group_items(uris: &[String]) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for uri in uris {
        let Some(path) = uri_to_path(uri) else { continue };
        let target = match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => Target::Item { dir: dir.to_path_buf(), name: name.to_os_string() },
            _ => Target::Folder(path),
        };
        if !out.iter().any(|existing| existing.dir() == target.dir()) {
            out.push(target);
        }
    }
    out
}

/// Nombre del `.desktop` con el que está instalado fex (Flatpak usa el id de la app).
pub fn desktop_id() -> String {
    std::env::var("FLATPAK_ID").map_or_else(|_| "fex.desktop".to_owned(), |id| format!("{id}.desktop"))
}

/// Hace de fex el explorador predeterminado para carpetas (`xdg-mime`). Solo Linux: en macOS
/// Finder no se puede sustituir.
pub fn set_default_file_manager() -> io::Result<()> {
    if cfg!(target_os = "macos") {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "en macOS Finder no se puede sustituir"));
    }
    let output = std::process::Command::new("xdg-mime")
        .args(["default", &desktop_id(), "inode/directory"])
        .stdin(std::process::Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_decode_to_paths() {
        assert_eq!(uri_to_path("file:///home/ana/a%20b.txt"), Some(PathBuf::from("/home/ana/a b.txt")));
        assert_eq!(uri_to_path("file://localhost/tmp/x"), Some(PathBuf::from("/tmp/x")));
        assert_eq!(uri_to_path("file:///tmp/ni%C3%B1o"), Some(PathBuf::from("/tmp/niño")));
        assert_eq!(uri_to_path("file://otro/tmp"), None);
        assert_eq!(uri_to_path("sftp://x/y"), None);
    }

    #[test]
    fn files_open_their_folder_selected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a b.txt"), "").unwrap();
        assert_eq!(target(dir.path().as_os_str()), Target::Folder(dir.path().to_path_buf()));
        let file = dir.path().join("a b.txt");
        assert_eq!(target(file.as_os_str()), Target::Item { dir: dir.path().to_path_buf(), name: "a b.txt".into() });
        let uri = format!("file://{}/a%20b.txt", dir.path().display());
        assert_eq!(target(OsStr::new(&uri)), Target::Item { dir: dir.path().to_path_buf(), name: "a b.txt".into() });
    }

    #[test]
    fn show_items_groups_by_folder() {
        let uris = ["file:///a/x", "file:///a/y", "file:///b/z", "http://no"].map(String::from);
        let groups = group_items(&uris);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0], Target::Item { dir: "/a".into(), name: "x".into() });
        assert_eq!(groups[1].dir(), Path::new("/b"));
    }
}
