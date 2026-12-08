//! Hasta dónde puede navegar fex. Por defecto, la carpeta personal y lo que el usuario monta
//! (discos externos y montajes de red de GVFS); los servidores SFTP/FTP y S3 no son rutas locales
//! y no se limitan. Se desactiva con `home_only = false` en `prefs` o desde la paleta.
//!
//! Dos comprobaciones:
//! - [`Scope::allows`], léxica y sin E/S: la usa la interfaz antes de navegar.
//! - [`Scope::check`], con la ruta real (`canonicalize`): corre en background antes de listar,
//!   así un enlace simbólico dentro de la carpeta personal no sirve para salir de ella.

use std::{
    io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// Carpetas permitidas, con su ruta tal cual y la real si es distinta.
    roots: Vec<PathBuf>,
}

impl Scope {
    /// La carpeta personal y los puntos donde el sistema monta lo del usuario.
    pub fn user(home: &Path) -> Self {
        let mut roots = vec![home.to_path_buf()];
        #[cfg(target_os = "linux")]
        {
            roots.extend(["/media", "/run/media", "/mnt"].map(PathBuf::from));
            if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
                roots.push(PathBuf::from(runtime).join("gvfs"));
            }
        }
        #[cfg(target_os = "macos")]
        roots.push(PathBuf::from("/Volumes"));
        Self::new(roots)
    }

    pub fn new(roots: Vec<PathBuf>) -> Self {
        let mut all = Vec::new();
        for root in roots {
            let real = std::fs::canonicalize(&root).ok();
            all.push(normalize(&root));
            all.extend(real);
        }
        all.dedup();
        Self { roots: all }
    }

    /// La ruta queda dentro de alguna carpeta permitida, sin mirar el disco (`..` se resuelve
    /// sobre el texto). Una ruta relativa nunca vale.
    pub fn allows(&self, path: &Path) -> bool {
        path.is_absolute() && self.root_of(path).is_some()
    }

    /// La carpeta permitida más específica que contiene `path`.
    pub fn root_of(&self, path: &Path) -> Option<&Path> {
        let path = normalize(path);
        self.roots.iter().filter(|root| path.starts_with(root)).max_by_key(|root| root.as_os_str().len()).map(PathBuf::as_path)
    }

    /// Comprueba la ruta real. `NotFound` y demás errores de E/S pasan tal cual: quien lista ya
    /// los trata. Fuera de lo permitido: `PermissionDenied` con `message`.
    pub fn check(&self, path: &Path, message: &str) -> io::Result<()> {
        let real = std::fs::canonicalize(path)?;
        if self.allows(&real) { Ok(()) } else { Err(io::Error::new(io::ErrorKind::PermissionDenied, message.to_owned())) }
    }
}

/// Quita `.` y resuelve `..` sobre el texto, sin seguir enlaces.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope::new(vec!["/home/ana".into(), "/media".into()])
    }

    #[test]
    fn allows_home_and_mounts_only() {
        let s = scope();
        assert!(s.allows(Path::new("/home/ana")));
        assert!(s.allows(Path::new("/home/ana/Documentos/x")));
        assert!(s.allows(Path::new("/media/ana/USB")));
        assert!(!s.allows(Path::new("/home")));
        assert!(!s.allows(Path::new("/home/anabel")), "un prefijo de texto no es una carpeta");
        assert!(!s.allows(Path::new("/etc")));
        assert!(!s.allows(Path::new("/")));
        assert!(!s.allows(Path::new("Documentos")), "relativa");
    }

    #[test]
    fn dot_dot_cannot_escape() {
        let s = scope();
        assert!(!s.allows(Path::new("/home/ana/../../etc")));
        assert!(!s.allows(Path::new("/home/ana/..")));
        assert!(s.allows(Path::new("/home/ana/a/../b/./c")));
        assert_eq!(s.root_of(Path::new("/media/usb/../usb2")), Some(Path::new("/media")));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_home_are_rejected() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("dentro")).unwrap();
        std::os::unix::fs::symlink(outside.path(), home.path().join("fuga")).unwrap();
        let s = Scope::new(vec![home.path().to_path_buf()]);

        s.check(&home.path().join("dentro"), "fuera").unwrap();
        assert!(s.allows(&home.path().join("fuga")), "el texto parece dentro…");
        let error = s.check(&home.path().join("fuga"), "fuera").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "…pero la ruta real está fuera");
        assert_eq!(error.to_string(), "fuera");
        assert_eq!(s.check(&home.path().join("no-existe"), "fuera").unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_home_is_allowed_by_both_paths() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        let home = links.path().join("home");
        std::os::unix::fs::symlink(real.path(), &home).unwrap();
        let s = Scope::new(vec![home.clone()]);
        assert!(s.allows(&home.join("x")));
        assert!(s.allows(&std::fs::canonicalize(real.path()).unwrap().join("x")));
        s.check(&home, "fuera").unwrap();
    }
}
