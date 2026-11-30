use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io,
    time::{Duration, Instant},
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

/// Cuánto se espera a cada programa. `gio` puede mostrar el diálogo de permisos de polkit:
/// se le da tiempo para que la persona conteste.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// Expulsa (o desmonta) el volumen montado en `path`. Bloquea: llamar en background.
///
/// Linux, por orden: `gio mount -e` (lo que hace Nautilus; apaga el USB si puede), `udisksctl
/// unmount` sobre el dispositivo, `fusermount -u` si es FUSE y, como último recurso, `umount`
/// (montajes `user` de fstab). Ninguno fuerza nada: con ficheros abiertos fallan con "ocupado".
/// Devuelve el error del último intento.
#[cfg(target_os = "linux")]
pub fn eject(path: &Path) -> Result<(), String> {
    let mount = fs::read("/proc/self/mountinfo").ok().and_then(|contents| mount_info(&contents, path));
    let mut attempts: Vec<Attempt> = vec![("gio", vec!["mount".into(), "-e".into(), path.into()], PROMPT_TIMEOUT)];
    if let Some((_, Some(device))) = &mount {
        let args = vec!["unmount".into(), "--no-user-interaction".into(), "-b".into(), device.into()];
        attempts.push(("udisksctl", args, COMMAND_TIMEOUT));
    }
    if mount.as_ref().is_some_and(|(filesystem, _)| filesystem.starts_with("fuse")) {
        attempts.push(("fusermount3", vec!["-u".into(), path.into()], COMMAND_TIMEOUT));
        attempts.push(("fusermount", vec!["-u".into(), path.into()], COMMAND_TIMEOUT));
    }
    attempts.push(("umount", vec![path.into()], COMMAND_TIMEOUT));
    run_first_ok(&attempts)
}

#[cfg(target_os = "macos")]
pub fn eject(path: &Path) -> Result<(), String> {
    run_first_ok(&[("diskutil", vec!["eject".into(), path.into()], COMMAND_TIMEOUT)])
}

type Attempt = (&'static str, Vec<OsString>, Duration);

fn run_first_ok(attempts: &[Attempt]) -> Result<(), String> {
    let mut last = String::new();
    for (program, args, timeout) in attempts {
        match run(program, args, *timeout) {
            Ok(()) => return Ok(()),
            // Programa no instalado: probar el siguiente sin pisar un error más útil.
            Err(Failure::Missing(error)) => {
                if last.is_empty() {
                    last = error;
                }
            }
            Err(Failure::Failed(error)) => last = error,
        }
    }
    Err(last)
}

enum Failure {
    Missing(String),
    Failed(String),
}

/// Ejecuta `program` y espera como mucho `timeout`; si no acaba, lo mata.
fn run(program: &str, args: &[OsString], timeout: Duration) -> Result<(), Failure> {
    use std::{io::Read, process::{Command, Stdio}};
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Failure::Missing(format!("{program}: {error}")),
            _ => Failure::Failed(format!("{program}: {error}")),
        })?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Failed(format!("{program}: sin respuesta en {} s", timeout.as_secs())));
            }
            Err(error) => return Err(Failure::Failed(format!("{program}: {error}"))),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let stderr = stderr.trim();
    Err(Failure::Failed(if stderr.is_empty() { format!("{program}: {status}") } else { stderr.to_owned() }))
}

/// Tipo de sistema de ficheros y dispositivo de bloque (`/dev/…`, si lo es) montado en `target`.
#[cfg(target_os = "linux")]
fn mount_info(contents: &[u8], target: &Path) -> Option<(String, Option<PathBuf>)> {
    contents.split(|byte| *byte == b'\n').rev().find_map(|line| {
        let mut fields = line.split(|byte| *byte == b' ');
        let mount_target = decode_mount_path(fields.nth(4)?);
        let filesystem = fields.find(|field| *field == b"-").and_then(|_| fields.next())?;
        let source = fields.next()?;
        (mount_target == target).then(|| {
            let device = source.starts_with(b"/dev/").then(|| decode_mount_path(source));
            (String::from_utf8_lossy(filesystem).into_owned(), device)
        })
    })
}

/// Discos que tiene sentido expulsar: los montados por el escritorio (`/media`, `/run/media`)
/// y los de un dispositivo extraíble o USB. Un disco interno no muestra el botón: desmontarlo
/// pide root y casi nunca es lo que se quiere.
#[cfg(target_os = "linux")]
pub fn ejectable(disks: &[PathBuf]) -> Vec<PathBuf> {
    let Ok(contents) = fs::read("/proc/self/mountinfo") else { return Vec::new() };
    disks
        .iter()
        .filter(|disk| {
            let desktop = ["/media", "/run/media"].iter().any(|root| disk.starts_with(root));
            desktop
                || mount_info(&contents, disk)
                    .and_then(|(_, device)| device)
                    .is_some_and(|device| removable_device(Path::new("/sys/class/block"), &device))
        })
        .cloned()
        .collect()
}

#[cfg(target_os = "macos")]
pub fn ejectable(disks: &[PathBuf]) -> Vec<PathBuf> {
    // Los volúmenes que lista Foundation (salvo `/`) cuelgan de /Volumes y se pueden expulsar.
    disks.iter().filter(|disk| disk.starts_with("/Volumes")).cloned().collect()
}

/// `/dev/sdb1` es extraíble si su disco tiene `removable = 1` o cuelga de un bus USB en sysfs.
#[cfg(target_os = "linux")]
fn removable_device(sys_block: &Path, device: &Path) -> bool {
    let Some(name) = device.file_name() else { return false };
    let Ok(real) = fs::canonicalize(sys_block.join(name)) else { return false };
    if real.components().any(|part| part.as_os_str() == "usb" || part.as_os_str().to_string_lossy().starts_with("usb")) {
        return true;
    }
    // Una partición vive dentro de la carpeta de su disco; el disco tiene `removable`.
    [real.as_path(), real.parent().unwrap_or(&real)]
        .iter()
        .any(|dir| fs::read_to_string(dir.join("removable")).is_ok_and(|value| value.trim() == "1"))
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
    fn mount_info_finds_filesystem_and_device() {
        let entries = br"1 0 8:1 / / rw - ext4 /dev/sda1 rw
2 1 8:2 / /media/USB\040Drive rw shared:9 - exfat /dev/sdb1 rw
3 1 0:2 / /run/media/me/remote rw - fuse.rclone remote rw";
        assert_eq!(
            mount_info(entries, Path::new("/media/USB Drive")),
            Some(("exfat".into(), Some(PathBuf::from("/dev/sdb1"))))
        );
        assert_eq!(mount_info(entries, Path::new("/run/media/me/remote")), Some(("fuse.rclone".into(), None)));
        assert_eq!(mount_info(entries, Path::new("/nope")), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn removable_devices_are_detected_from_sysfs() {
        let sys = tempfile::tempdir().unwrap();
        let devices = sys.path().join("devices");
        // USB: la ruta real pasa por usb1/…
        let usb = devices.join("pci0000:00/usb1/1-1/host6/block/sdb");
        fs::create_dir_all(usb.join("sdb1")).unwrap();
        fs::write(usb.join("removable"), "0\n").unwrap();
        // Lector de tarjetas: removable = 1.
        let card = devices.join("platform/mmc/block/mmcblk0");
        fs::create_dir_all(card.join("mmcblk0p1")).unwrap();
        fs::write(card.join("removable"), "1\n").unwrap();
        // Disco interno.
        let internal = devices.join("pci0000:00/ata1/block/sda");
        fs::create_dir_all(internal.join("sda2")).unwrap();
        fs::write(internal.join("removable"), "0\n").unwrap();
        let block = sys.path().join("class/block");
        fs::create_dir_all(&block).unwrap();
        std::os::unix::fs::symlink(usb.join("sdb1"), block.join("sdb1")).unwrap();
        std::os::unix::fs::symlink(card.join("mmcblk0p1"), block.join("mmcblk0p1")).unwrap();
        std::os::unix::fs::symlink(internal.join("sda2"), block.join("sda2")).unwrap();

        assert!(removable_device(&block, Path::new("/dev/sdb1")));
        assert!(removable_device(&block, Path::new("/dev/mmcblk0p1")));
        assert!(!removable_device(&block, Path::new("/dev/sda2")));
        assert!(!removable_device(&block, Path::new("/dev/missing")));
    }

    #[test]
    fn slow_commands_are_killed() {
        let started = Instant::now();
        let result = run_first_ok(&[("sleep", vec!["5".into()], Duration::from_millis(200))]);
        assert!(result.unwrap_err().contains("sleep"));
        assert!(started.elapsed() < Duration::from_secs(2));
        // Un programa que no existe no tapa el error útil del siguiente.
        let result = run_first_ok(&[
            ("fex-no-existe", Vec::new(), COMMAND_TIMEOUT),
            ("sh", vec!["-c".into(), "echo ocupado >&2; exit 1".into()], COMMAND_TIMEOUT),
        ]);
        assert_eq!(result.unwrap_err(), "ocupado");
        assert!(run_first_ok(&[("true", Vec::new(), COMMAND_TIMEOUT)]).is_ok());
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
