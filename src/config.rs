//! Directorio de configuración del usuario.
//!
//! - Linux: `$XDG_CONFIG_HOME/fex` o `~/.config/fex`.
//! - macOS: `~/Library/Application Support/fex`.
//! - `FEX_CONFIG_DIR` lo sustituye en ambos (desarrollo).
//! - En los tests nunca se lee la del usuario: ver [`set_test_dir`].

use std::{io, path::PathBuf};

/// Directorio de los tests. `None` = uno vacío propio del proceso. Una variable de entorno no
/// sirve: es global y los tests corren en paralelo, así que uno vería el keymap de otro.
#[cfg(test)]
static TEST_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Los tests que necesitan una configuración propia la fijan aquí, y quien la toque debe
/// tener el candado de [`test_lock`] mientras dure.
#[cfg(test)]
pub fn set_test_dir(dir: Option<PathBuf>) {
    *TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// Serializa los tests que abren la aplicación, que leen la configuración al arrancar.
#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// ¿Fijó este test su propio directorio? Si no, las preferencias no se leen: otro test pudo
/// guardar las suyas en el directorio compartido.
#[cfg(test)]
pub fn has_test_dir() -> bool {
    TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

#[cfg(test)]
pub fn dir() -> io::Result<PathBuf> {
    let dir = TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(dir.unwrap_or_else(|| std::env::temp_dir().join(format!("fex-test-config-{}", std::process::id()))))
}

#[cfg(not(test))]
pub fn dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("FEX_CONFIG_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(dir);
    }
    platform_dir()
}

#[cfg(target_os = "linux")]
#[cfg_attr(test, allow(dead_code))]
fn platform_dir() -> io::Result<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("fex"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_CONFIG_HOME / HOME"))
}

#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
fn platform_dir() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support/fex"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME"))
}

pub fn file(name: &str) -> io::Result<PathBuf> {
    Ok(dir()?.join(name))
}

/// Caché del usuario (copias locales de ficheros remotos abiertos).
/// Linux: `$XDG_CACHE_HOME/fex` o `~/.cache/fex`; macOS: `~/Library/Caches/fex`.
pub fn cache_dir() -> io::Result<PathBuf> {
    #[cfg(test)]
    return Ok(std::env::temp_dir().join(format!("fex-test-cache-{}", std::process::id())));
    #[cfg(not(test))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| io::Error::other("sin HOME"))?;
        if cfg!(target_os = "macos") {
            return Ok(home.join("Library/Caches/fex"));
        }
        let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or(home.join(".cache"));
        Ok(base.join("fex"))
    }
}
