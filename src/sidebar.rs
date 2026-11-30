use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

fn pins_file() -> io::Result<PathBuf> {
    crate::config::file("pins")
}

fn read_pins(file: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read(file) {
        Ok(bytes) => Ok(bytes
            .split(|byte| *byte == 0)
            .filter(|path| path.starts_with(b"/"))
            .map(|path| PathBuf::from(OsString::from_vec(path.to_vec())))
            .collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub fn load_pins() -> io::Result<Vec<PathBuf>> {
    read_pins(&pins_file()?)
}

pub fn set_pinned(path: &Path, pinned: bool) -> io::Result<Vec<PathBuf>> {
    update_pins(&pins_file()?, path, pinned)
}

fn update_pins(file: &Path, path: &Path, pinned: bool) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(file.parent().unwrap())?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(file.with_extension("lock"))?;
    lock.lock()?;

    let mut pins = read_pins(file)?;
    if pinned && !pins.iter().any(|existing| existing == path) {
        pins.push(path.to_path_buf());
    } else if !pinned {
        pins.retain(|existing| existing != path);
    }
    // NUL conserva rutas con saltos de línea o bytes no UTF-8.
    let bytes: Vec<_> = pins
        .iter()
        .flat_map(|pin| pin.as_os_str().as_bytes().iter().copied().chain([0]))
        .collect();
    let pending = file.with_extension("tmp");
    fs::write(&pending, bytes)?;
    fs::rename(pending, file)?;
    Ok(pins)
}

#[cfg(target_os = "linux")]
pub fn mounted_disks() -> io::Result<Vec<PathBuf>> {
    fs::read("/proc/self/mountinfo").map(|contents| parse_mounts(&contents))
}

#[cfg(target_os = "macos")]
pub use crate::macos::mounted_disks;

#[cfg(target_os = "linux")]
fn parse_mounts(contents: &[u8]) -> Vec<PathBuf> {
    let mut disks = contents
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|byte| *byte == b' ');
            let mount_root = fields.nth(3)?;
            let target = decode_mount_path(fields.next()?);
            let filesystem = fields
                .find(|field| *field == b"-")
                .and_then(|_| fields.next())?;
            let source = fields.next()?;
            if !target.is_absolute()
                || target == Path::new("/")
                || [b"tmpfs".as_slice(), b"autofs"].contains(&filesystem)
            {
                return None;
            }
            let removable = ["/media", "/run/media", "/mnt"]
                .iter()
                .any(|root| target != Path::new(root) && target.starts_with(root));
            let system = ["/boot", "/dev", "/proc", "/run", "/snap", "/sys", "/var"]
                .iter()
                .any(|root| target.starts_with(root));
            (removable || (source.starts_with(b"/dev/") && mount_root == b"/" && !system))
                .then_some(target)
        })
        .collect::<Vec<_>>();
    disks.sort_unstable();
    disks.dedup();
    disks
}

/// Expulsa (o desmonta) el volumen montado en `path`. Bloquea: llamar en background.
///
/// Linux: `gio mount -e` (lo que hace Nautilus; apaga el USB si puede). Si no hay GIO o no
/// conoce el montaje, `udisksctl unmount` sobre el dispositivo y, como último recurso,
/// `umount` (montajes `user` de fstab). Devuelve el error del último intento.
#[cfg(target_os = "linux")]
pub fn eject(path: &Path) -> Result<(), String> {
    let device = fs::read("/proc/self/mountinfo").ok().and_then(|contents| mount_source(&contents, path));
    let mut attempts: Vec<(&str, Vec<std::ffi::OsString>)> = vec![("gio", vec!["mount".into(), "-e".into(), path.into()])];
    if let Some(device) = device {
        attempts.push(("udisksctl", vec!["unmount".into(), "--no-user-interaction".into(), "-b".into(), device.into()]));
    }
    attempts.push(("umount", vec![path.into()]));
    run_first_ok(&attempts)
}

#[cfg(target_os = "macos")]
pub fn eject(path: &Path) -> Result<(), String> {
    run_first_ok(&[("diskutil", vec!["eject".into(), path.into()])])
}

fn run_first_ok(attempts: &[(&str, Vec<std::ffi::OsString>)]) -> Result<(), String> {
    let mut last = String::new();
    for (program, args) in attempts {
        match std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).output() {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                last = if stderr.is_empty() { format!("{program}: {}", out.status) } else { stderr };
            }
            // Programa no instalado: probar el siguiente sin pisar un error más útil.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if last.is_empty() {
                    last = format!("{program}: {error}");
                }
            }
            Err(error) => last = format!("{program}: {error}"),
        }
    }
    Err(last)
}

/// Dispositivo de bloque (`/dev/…`) montado en `target`, si lo hay.
#[cfg(target_os = "linux")]
fn mount_source(contents: &[u8], target: &Path) -> Option<PathBuf> {
    contents.split(|byte| *byte == b'\n').rev().find_map(|line| {
        let mut fields = line.split(|byte| *byte == b' ');
        let mount_target = decode_mount_path(fields.nth(4)?);
        let source = fields.find(|field| *field == b"-").and_then(|_| fields.nth(1))?;
        (mount_target == target && source.starts_with(b"/dev/"))
            .then(|| decode_mount_path(source))
    })
}

#[cfg(target_os = "linux")]
fn decode_mount_path(mut encoded: &[u8]) -> PathBuf {
    let mut bytes = Vec::with_capacity(encoded.len());
    while let Some((&byte, rest)) = encoded.split_first() {
        let escaped = match rest.get(..3) {
            Some(b"040") => Some(b' '),
            Some(b"011") => Some(b'\t'),
            Some(b"012") => Some(b'\n'),
            Some(b"134") => Some(b'\\'),
            _ => None,
        };
        if byte == b'\\'
            && let Some(decoded) = escaped
        {
            bytes.push(decoded);
            encoded = &rest[3..];
        } else {
            bytes.push(byte);
            encoded = rest;
        }
    }
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn mounted_disks_use_decoded_paths_and_skip_system_mounts() {
        let entries = br"1 0 8:1 / / rw - ext4 /dev/sda1 rw
2 1 8:2 / /media/USB\040Drive rw shared:9 - exfat /dev/sdb1 rw
3 1 8:3 / /data rw - ext4 /dev/sdc1 rw
4 1 8:4 / /boot rw - ext4 /dev/sdd1 rw
5 1 0:1 / /run/user rw - tmpfs tmpfs rw
6 1 0:2 / /run/media/me/Shared\134Drive rw - fuse.rclone remote rw
7 1 8:1 /subdir /var/cache rw - ext4 /dev/sda1 rw
8 1 8:2 / /media/USB\040Drive rw - exfat /dev/sdb1 rw";
        assert_eq!(
            parse_mounts(entries),
            [
                PathBuf::from("/data"),
                PathBuf::from("/media/USB Drive"),
                PathBuf::from("/run/media/me/Shared\\Drive"),
            ]
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn mount_source_finds_the_device_of_a_mount() {
        let entries = br"1 0 8:1 / / rw - ext4 /dev/sda1 rw
2 1 8:2 / /media/USB\040Drive rw shared:9 - exfat /dev/sdb1 rw
3 1 0:2 / /run/media/me/remote rw - fuse.rclone remote rw";
        assert_eq!(mount_source(entries, Path::new("/media/USB Drive")), Some(PathBuf::from("/dev/sdb1")));
        assert_eq!(mount_source(entries, Path::new("/run/media/me/remote")), None);
        assert_eq!(mount_source(entries, Path::new("/nope")), None);
    }

    #[test]
    fn pinned_paths_survive_save_and_remove() {
        let dir = std::env::temp_dir().join(format!("fex-pins-test-{}", std::process::id()));
        let file = dir.join("pins");
        let odd = PathBuf::from(OsString::from_vec(b"/fex/new\nline\xff".to_vec()));
        assert_eq!(update_pins(&file, &odd, true).unwrap(), std::slice::from_ref(&odd));
        assert_eq!(update_pins(&file, &odd, true).unwrap(), std::slice::from_ref(&odd));
        assert_eq!(read_pins(&file).unwrap(), std::slice::from_ref(&odd));
        assert!(update_pins(&file, &odd, false).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
