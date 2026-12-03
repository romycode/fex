//! Comprimir en zip y extraer un zip. Bloqueante: se llama desde un hilo de trabajo.
//!
//! Mismas garantías que copiar:
//! - **Nunca sobrescribe.** El zip se escribe en un temporal oculto y se publica con un
//!   renombrado exclusivo; lo extraído se monta en una carpeta temporal y se publica entera.
//!   Si el nombre está ocupado se elige otro ("x (2).zip").
//! - **Nada a medias.** Si falla o se cancela, el temporal se borra.
//! - **Nada fuera del destino.** Entradas con rutas que escapan (`../`, absolutas) se rechazan.
//!   Los symlinks del zip se crean al final, para que ningún fichero se escriba a través de uno.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

use zip::{DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::ops::{self, OpError, Progress, Report};

pub mod formats;
pub use formats::Format;

const CHUNK: usize = 256 * 1024;

/// Copia `reader` en `writer` sumando el progreso y atendiendo a la cancelación.
fn copy(reader: &mut impl Read, writer: &mut impl Write, progress: Option<&Progress>) -> io::Result<()> {
    let mut buffer = vec![0; CHUNK];
    loop {
        Progress::check(progress)?;
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        writer.write_all(&buffer[..n])?;
        if let Some(progress) = progress {
            progress.add(n as u64);
        }
    }
}

fn failed(name: String, error: io::Error) -> Report {
    Report { errors: vec![OpError::Io(name, error)], ..Report::default() }
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    match error {
        zip::result::ZipError::Io(error) => error,
        other => io::Error::other(other.to_string()),
    }
}

// ------------------------------------------------------------ comprimir ----

/// Comprime `sources` en un zip dentro de `dest`. Con un solo elemento se llama como él
/// ("fotos.zip"); con varios, `archive_label` ("Archivo.zip").
pub fn compress(sources: &[PathBuf], dest: &Path, archive_label: &str, progress: Option<&Progress>) -> Report {
    let name = match sources {
        [single] => format!("{}.zip", ops::file_name(single)),
        _ => format!("{archive_label}.zip"),
    };
    if let Some(progress) = progress
        && let Some(total) = Progress::bytes_to_transfer(sources, None, ops::Op::Copy, progress.cancel_flag())
    {
        progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
    }
    let staged = dest.join(format!(".fex-zip-{}-{}", std::process::id(), nanos()));
    let result = File::options()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&staged)
        .and_then(|file| {
            let mut zip = ZipWriter::new(io::BufWriter::new(file));
            for source in sources {
                let root = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                add(&mut zip, source, &root, progress)?;
            }
            let mut writer = zip.finish().map_err(zip_error)?;
            writer.flush()?;
            writer.into_inner().map_err(|error| error.into_error())?.sync_all()
        })
        .and_then(|()| ops::publish(&staged, dest, &name, false));
    match result {
        Ok(path) => Report {
            done: 1,
            created: vec![path.file_name().unwrap_or_default().to_os_string()],
            created_paths: vec![path],
            ..Report::default()
        },
        Err(error) => {
            let _ = fs::remove_file(&staged);
            failed(name, error)
        }
    }
}

fn options(meta: &fs::Metadata) -> SimpleFileOptions {
    let mut options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(meta.permissions().mode() & 0o7777)
        .large_file(meta.len() >= u32::MAX as u64);
    if let Some(time) = meta.modified().ok().and_then(to_zip_time) {
        options = options.last_modified_time(time);
    }
    options
}

/// Añade `path` al zip como `name`, recursivamente y sin seguir symlinks.
fn add<W: Write + io::Seek>(zip: &mut ZipWriter<W>, path: &Path, name: &str, progress: Option<&Progress>) -> io::Result<()> {
    Progress::check(progress)?;
    let meta = fs::symlink_metadata(path)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(path)?;
        zip.add_symlink(name, target.to_string_lossy(), options(&meta)).map_err(zip_error)?;
    } else if kind.is_dir() {
        zip.add_directory(format!("{name}/"), options(&meta)).map_err(zip_error)?;
        let mut children: Vec<_> = fs::read_dir(path)?.collect::<io::Result<_>>()?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let child_name = format!("{name}/{}", child.file_name().to_string_lossy());
            add(zip, &child.path(), &child_name, progress)?;
        }
    } else if kind.is_file() {
        zip.start_file(name, options(&meta)).map_err(zip_error)?;
        copy(&mut File::open(path)?, zip, progress)?;
    }
    // Sockets, FIFOs y dispositivos no tienen sentido en un zip: se omiten.
    Ok(())
}

// --------------------------------------------------------------- extraer ----

/// Extrae `archive` (zip, tar…, 7z, rar; ver [`Format`]) en `dest`. Si tiene una sola entrada
/// raíz (lo habitual: una carpeta), se publica tal cual; si no, dentro de una carpeta con el
/// nombre del archivo sin la extensión.
pub fn extract(archive: &Path, dest: &Path, progress: Option<&Progress>) -> Report {
    let name = ops::file_name(archive);
    let Some(format) = Format::detect(archive) else {
        return failed(name, io::Error::new(io::ErrorKind::Unsupported, "formato de archivo no soportado"));
    };
    let staging = match tempfile::Builder::new().prefix(".fex-unzip-").tempdir_in(dest) {
        Ok(dir) => dir,
        Err(error) => return failed(name, error),
    };
    let mut report = Report::default();
    let mut budget = formats::Budget::for_dest(dest);
    let unpacked = extract_into(format, archive, staging.path(), progress, &mut budget, &mut report);
    if let Err(error) = unpacked {
        report.errors.push(OpError::Io(name, error));
        return report;
    }
    if !report.errors.is_empty() {
        return report; // `staging` se borra al salir: nada a medias.
    }
    ops::inherit_quarantine(archive, staging.path());
    // Una sola raíz: se publica ella; si no, la carpeta entera con el nombre del zip.
    let roots: Vec<_> = fs::read_dir(staging.path()).map(|read| read.flatten().collect()).unwrap_or_default();
    let published = match roots.as_slice() {
        [root] => {
            let is_dir = root.file_type().is_ok_and(|kind| kind.is_dir());
            ops::publish(&root.path(), dest, &root.file_name().to_string_lossy(), is_dir)
        }
        _ => {
            let stem = format.stem(&name);
            let staged = staging.keep();
            ops::publish(&staged, dest, &stem, true).inspect_err(|_| {
                let _ = fs::remove_dir_all(&staged);
            })
        }
    };
    match published {
        Ok(path) => {
            report.done = 1;
            report.created.push(path.file_name().unwrap_or_default().to_os_string());
            report.created_paths.push(path);
        }
        Err(error) => report.errors.push(OpError::Io(name, error)),
    }
    report
}

/// Extrae en `root` sin pasar de `budget` (ver [`formats::Budget`]).
pub fn extract_into(
    format: Format,
    archive: &Path,
    root: &Path,
    progress: Option<&Progress>,
    budget: &mut formats::Budget,
    report: &mut Report,
) -> io::Result<()> {
    match format {
        Format::Zip => unpack(archive, root, progress, budget, report),
        other => formats::unpack(other, archive, root, progress, budget, report),
    }
}

fn unpack(archive: &Path, root: &Path, progress: Option<&Progress>, budget: &mut formats::Budget, report: &mut Report) -> io::Result<()> {
    let mut zip = ZipArchive::new(io::BufReader::new(File::open(archive)?)).map_err(zip_error)?;
    if let Some(progress) = progress {
        let total: u64 = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|file| file.size())).sum();
        progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
    }
    let mut links = Vec::new();
    let mut times = Vec::new();
    for i in 0..zip.len() {
        Progress::check(progress)?;
        let mut file = zip.by_index(i).map_err(zip_error)?;
        budget.entry()?;
        let raw = file.name().map(|name| name.into_owned()).unwrap_or_else(|_| format!("#{i}"));
        let Some(relative) = file.enclosed_name() else {
            report.errors.push(OpError::Io(raw, io::Error::new(io::ErrorKind::InvalidData, "ruta fuera del destino")));
            continue;
        };
        let path = root.join(&relative);
        if file.encrypted() {
            report.errors.push(OpError::Io(raw, io::Error::new(io::ErrorKind::Unsupported, "cifrado no soportado")));
            continue;
        }
        if file.is_dir() {
            fs::create_dir_all(&path)?;
        } else if file.is_symlink() {
            // El destino de un symlink es corto: un "symlink" de gigas no se lee entero en memoria.
            let mut target = String::new();
            (&mut file).take(4096).read_to_string(&mut target)?;
            links.push((path, target));
            continue;
        } else {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            // Sin setuid/setgid/sticky: un zip no debe poder crear ejecutables privilegiados.
            let mode = file.unix_mode().map_or(0o644, |mode| mode & 0o777);
            let out = File::options().write(true).create_new(true).mode(mode | 0o600).open(&path)?;
            copy(&mut file, &mut budget.writer(out), progress)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
        }
        if let Some(time) = file.last_modified().and_then(from_zip_time) {
            times.push((path, time));
        }
    }
    for (path, target) in links {
        if let Err(error) = std::os::unix::fs::symlink(&target, &path) {
            report.errors.push(OpError::Io(ops::file_name(&path), error));
        }
    }
    // Las fechas al final: escribir dentro de una carpeta cambia la suya.
    for (path, time) in times.into_iter().rev() {
        if let Ok(file) = File::open(&path) {
            let _ = file.set_modified(time);
        }
    }
    Ok(())
}

// ----------------------------------------------------------------- fechas ----

/// Los zip guardan la hora local, sin zona.
fn to_zip_time(time: SystemTime) -> Option<DateTime> {
    let secs = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    // SAFETY: `localtime_r` escribe solo en `tm`, que vive en esta pila.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return None;
    }
    DateTime::from_date_and_time(
        (tm.tm_year + 1900) as u16,
        (tm.tm_mon + 1) as u8,
        tm.tm_mday as u8,
        tm.tm_hour as u8,
        tm.tm_min as u8,
        tm.tm_sec as u8,
    )
    .ok()
}

fn from_zip_time(time: DateTime) -> Option<SystemTime> {
    // SAFETY: `tm` se rellena entero antes de `mktime`, que solo lo lee y normaliza.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = time.year() as i32 - 1900;
    tm.tm_mon = time.month() as i32 - 1;
    tm.tm_mday = time.day() as i32;
    tm.tm_hour = time.hour() as i32;
    tm.tm_min = time.minute() as i32;
    tm.tm_sec = time.second() as i32;
    tm.tm_isdst = -1;
    let secs = unsafe { libc::mktime(&mut tm) };
    (secs >= 0).then(|| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
}

fn nanos() -> u128 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(root: &Path) -> PathBuf {
        let folder = root.join("fotos");
        fs::create_dir_all(folder.join("viaje")).unwrap();
        fs::write(folder.join("a.txt"), "hola").unwrap();
        fs::write(folder.join("viaje/niño.jpg"), vec![7u8; 300_000]).unwrap();
        fs::set_permissions(folder.join("a.txt"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("a.txt", folder.join("enlace")).unwrap();
        folder
    }

    #[test]
    fn compress_and_extract_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let folder = tree(dir.path());
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();

        let progress = Progress::default();
        let report = compress(std::slice::from_ref(&folder), &out, "Archivo", Some(&progress));
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let archive = out.join("fotos.zip");
        assert_eq!(report.created_paths, [archive.clone()]);
        assert!(progress.bytes.load(std::sync::atomic::Ordering::Relaxed) >= 300_000);
        // No quedan temporales.
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);

        // Una sola raíz: se publica "fotos" tal cual.
        let report = extract(&archive, &out, None);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let extracted = out.join("fotos");
        assert_eq!(report.created_paths, [extracted.clone()]);
        assert_eq!(fs::read_to_string(extracted.join("a.txt")).unwrap(), "hola");
        assert_eq!(fs::read(extracted.join("viaje/niño.jpg")).unwrap().len(), 300_000);
        assert_eq!(fs::metadata(extracted.join("a.txt")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_link(extracted.join("enlace")).unwrap(), Path::new("a.txt"));
        let original = fs::metadata(folder.join("a.txt")).unwrap().modified().unwrap();
        let restored = fs::metadata(extracted.join("a.txt")).unwrap().modified().unwrap();
        let drift = original.duration_since(restored).unwrap_or_else(|e| e.duration());
        assert!(drift.as_secs() <= 2, "la fecha se conserva (precisión de 2 s del formato)");

        // Extraer otra vez no pisa: "fotos (2)".
        let again = extract(&archive, &out, None);
        assert_eq!(again.created_paths, [out.join("fotos (2)")]);
        // Comprimir otra vez tampoco.
        let again = compress(std::slice::from_ref(&folder), &out, "Archivo", None);
        assert_eq!(again.created_paths, [out.join("fotos (2).zip")]);
    }

    #[test]
    fn several_roots_go_into_a_folder_named_after_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("x.txt"), "x").unwrap();
        fs::write(dir.path().join("y.txt"), "y").unwrap();
        let report = compress(&[dir.path().join("x.txt"), dir.path().join("y.txt")], dir.path(), "Archivo", None);
        let archive = report.created_paths[0].clone();
        assert_eq!(archive, dir.path().join("Archivo.zip"));
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let report = extract(&archive, &out, None);
        assert_eq!(report.created_paths, [out.join("Archivo")]);
        assert_eq!(fs::read_to_string(out.join("Archivo/y.txt")).unwrap(), "y");
    }

    #[test]
    fn entries_escaping_the_destination_are_rejected_and_nothing_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("malo.zip");
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("bien.txt", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"ok").unwrap();
        zip.start_file("../fuera.txt", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"mal").unwrap();
        zip.finish().unwrap();

        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let report = extract(&archive, &out, None);
        assert_eq!(report.errors.len(), 1);
        assert!(!dir.path().join("fuera.txt").exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nada a medias en el destino");
    }

    #[test]
    fn cancelling_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let folder = tree(dir.path());
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let progress = Progress::default();
        progress.cancel();
        let report = compress(&[folder], &out, "Archivo", Some(&progress));
        assert!(!report.errors.is_empty());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }
}
