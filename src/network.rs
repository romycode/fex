//! Ubicaciones de red y dispositivos por medio del sistema, sin clientes propios:
//!
//! - **Linux (GVFS)**: `smb://`, `dav://`, `davs://`, `afp://`, `nfs://`, `mtp://` (teléfonos),
//!   `gphoto2://` (cámaras), `afc://` (iPhone) se montan con `gio mount` y se usan a través de
//!   la carpeta local que expone GVFS (`$XDG_RUNTIME_DIR/gvfs/…`). Así funcionan copiar, mover,
//!   deshacer… como en local. Las credenciales guardadas en el llavero las usa GVFS solo.
//! - **macOS**: `smb://`, `afp://`, `nfs://`, `webdav` se montan con el sistema
//!   (`mount volume`, que pide la contraseña con su diálogo) y aparecen en `/Volumes`.
//!
//! Todo bloqueante: se llama en segundo plano.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Esquemas que se montan con el sistema.
const SCHEMES: &[&str] = &["smb", "dav", "davs", "afp", "nfs", "mtp", "gphoto2", "afc", "webdav", "webdavs"];

/// ¿Es una dirección de red que monta el sistema? (`sftp://`/`ftp://` los hace fex solo.)
pub fn is_network_uri(text: &str) -> bool {
    text.split_once("://").is_some_and(|(scheme, rest)| SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) && !rest.is_empty())
}

/// Credenciales para un montaje que las pide.
pub struct Credentials {
    pub user: String,
    pub domain: Option<String>,
    pub password: String,
}

/// Monta `uri` y devuelve la carpeta local donde se ve.
#[cfg(target_os = "linux")]
pub fn mount(uri: &str, credentials: Option<&Credentials>) -> io::Result<PathBuf> {
    // Ya montado: no hace falta nada más.
    if let Some(path) = local_path(uri) {
        return Ok(path);
    }
    let mut child = Command::new("gio")
        .args(["mount", uri])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => io::Error::new(io::ErrorKind::Unsupported, "hace falta GVFS (gio) para montar ubicaciones de red"),
            _ => error,
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        // `gio mount` pregunta por la terminal: usuario, dominio (solo SMB) y contraseña.
        // Sin credenciales se cierra la entrada: entra como invitado o con lo del llavero.
        if let Some(credentials) = credentials {
            let smb = uri.to_ascii_lowercase().starts_with("smb://");
            let mut answers = format!("{}\n", credentials.user);
            if smb {
                answers.push_str(&format!("{}\n", credentials.domain.as_deref().unwrap_or("WORKGROUP")));
            }
            answers.push_str(&format!("{}\n", credentials.password));
            let _ = stdin.write_all(answers.as_bytes());
        }
    }
    let output = child.wait_with_output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || stderr.contains("Error") {
        // Pidió contraseña y no se le dio (o era mala).
        let asked = stdout.contains("Password") || stdout.contains("User") || stderr.contains("assword");
        let kind = if asked { io::ErrorKind::PermissionDenied } else { io::ErrorKind::Other };
        let message = stderr.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("gio mount falló").trim().to_owned();
        return Err(io::Error::new(kind, message));
    }
    local_path(uri).ok_or_else(|| io::Error::other("montado, pero sin carpeta local (¿falta gvfs-fuse?)"))
}

/// La carpeta local de una dirección ya montada (`gio info`: "local path: …").
#[cfg(target_os = "linux")]
pub fn local_path(uri: &str) -> Option<PathBuf> {
    let output = Command::new("gio").args(["info", "-a", "standard::name", uri]).stdin(Stdio::null()).output().ok()?;
    output.status.success().then(|| parse_local_path(&String::from_utf8_lossy(&output.stdout))).flatten()
}

pub fn parse_local_path(info: &str) -> Option<PathBuf> {
    info.lines().find_map(|line| line.trim().strip_prefix("local path:")).map(|path| PathBuf::from(path.trim()))
}

/// macOS: monta con el sistema (pide la contraseña con su diálogo) y devuelve la carpeta en
/// `/Volumes` que apareció.
#[cfg(target_os = "macos")]
pub fn mount(uri: &str, _credentials: Option<&Credentials>) -> io::Result<PathBuf> {
    let before = volumes();
    let script = format!("mount volume \"{}\"", uri.replace('\\', "\\\\").replace('"', "\\\""));
    let output = Command::new("osascript").args(["-e", &script]).stdin(Stdio::null()).output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    // `mount volume` devuelve la ruta en el formato de AppleScript; más fiable ver qué apareció.
    volumes()
        .into_iter()
        .find(|volume| !before.contains(volume))
        .or_else(|| {
            let share = uri.trim_end_matches('/').rsplit('/').next()?;
            Some(Path::new("/Volumes").join(share)).filter(|path| path.is_dir())
        })
        .ok_or_else(|| io::Error::other("montado, pero no aparece en /Volumes"))
}

#[cfg(target_os = "macos")]
fn volumes() -> Vec<PathBuf> {
    std::fs::read_dir("/Volumes").map(|read| read.flatten().map(|entry| entry.path()).collect()).unwrap_or_default()
}

/// Algo de red o un dispositivo que se puede abrir desde la barra lateral.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    /// Montado: su carpeta local. Sin montar: `None` (se monta al abrirlo).
    pub path: Option<PathBuf>,
    /// Lo que hay que montar (`mtp://…`), si aún no lo está.
    pub uri: Option<String>,
}

/// Lo montado por GVFS (cada carpeta de `$XDG_RUNTIME_DIR/gvfs`) y los dispositivos que GVFS
/// ve sin montar (teléfonos, cámaras).
#[cfg(target_os = "linux")]
pub fn places() -> Vec<Place> {
    let mut out: Vec<Place> = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && let Ok(read) = std::fs::read_dir(Path::new(&runtime).join("gvfs"))
    {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            out.push(Place { name: gvfs_label(&name), path: Some(entry.path()), uri: None });
        }
    }
    if let Ok(output) = Command::new("gio").args(["mount", "-li"]).stdin(Stdio::null()).output()
        && output.status.success()
    {
        for (name, uri) in parse_unmounted(&String::from_utf8_lossy(&output.stdout)) {
            if !out.iter().any(|place| place.name == name) {
                out.push(Place { name, path: None, uri: Some(uri) });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// macOS: las nubes que el sistema expone como carpetas (iCloud, Google Drive, Dropbox,
/// OneDrive… en `~/Library/CloudStorage`).
#[cfg(target_os = "macos")]
pub fn places() -> Vec<Place> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let mut out: Vec<Place> = std::fs::read_dir(Path::new(&home).join("Library/CloudStorage"))
        .map(|read| {
            read.flatten()
                .map(|entry| Place {
                    name: entry.file_name().to_string_lossy().replace('-', " "),
                    path: Some(entry.path()),
                    uri: None,
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// "smb-share:server=nas,share=fotos" → "fotos en nas"; "mtp:host=Pixel_7" → "Pixel 7".
pub fn gvfs_label(dir: &str) -> String {
    let Some((kind, rest)) = dir.split_once(':') else { return dir.to_owned() };
    let field = |key: &str| {
        rest.split(',').find_map(|pair| pair.strip_prefix(key).and_then(|v| v.strip_prefix('='))).map(|v| {
            percent_encoding::percent_decode_str(v).decode_utf8_lossy().replace('_', " ")
        })
    };
    match (kind, field("share"), field("server").or_else(|| field("host"))) {
        (_, Some(share), Some(server)) => format!("{share} ({server})"),
        (_, None, Some(server)) => server,
        _ => dir.to_owned(),
    }
}

/// De `gio mount -li`: volúmenes sin montar con raíz de activación (teléfonos, cámaras).
pub fn parse_unmounted(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Volume(") {
            current = rest.split_once(": ").map(|(_, name)| name.trim().to_owned());
        } else if trimmed.starts_with("Mount(") {
            // Ya montado: lo da la carpeta de GVFS.
            current = None;
        } else if let Some(uri) = trimmed.strip_prefix("activation_root=")
            && let Some(name) = current.take()
            && is_network_uri(uri)
        {
            out.push((name, uri.to_owned()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_system_mounted_schemes() {
        assert!(is_network_uri("smb://nas/fotos"));
        assert!(is_network_uri("MTP://Pixel"));
        assert!(!is_network_uri("sftp://x"), "SFTP lo hace fex");
        assert!(!is_network_uri("smb://"));
        assert!(!is_network_uri("/home"));
    }

    #[test]
    fn parses_gio_output() {
        assert_eq!(
            parse_local_path("display name: fotos en nas\nlocal path: /run/user/1000/gvfs/smb-share:server=nas,share=fotos\nuri: smb://nas/fotos/\n"),
            Some(PathBuf::from("/run/user/1000/gvfs/smb-share:server=nas,share=fotos"))
        );
        assert_eq!(parse_local_path("uri: x\n"), None);
        assert_eq!(gvfs_label("smb-share:server=nas.local,share=fotos"), "fotos (nas.local)");
        assert_eq!(gvfs_label("mtp:host=Google_Pixel_7"), "Google Pixel 7");
        assert_eq!(gvfs_label("raro"), "raro");
        let listing = "Drive(0): Samsung SSD\n  Type: GProxyDrive\nVolume(0): Pixel 7\n  Type: GProxyVolume (GProxyVolumeMonitorMTP)\n  activation_root=mtp://Google_Pixel_7_1234/\nVolume(1): USB\n  Mount(0): USB -> file:///media/usb\n  activation_root=file:///x\n";
        assert_eq!(parse_unmounted(listing), [("Pixel 7".to_owned(), "mtp://Google_Pixel_7_1234/".to_owned())]);
    }
}
