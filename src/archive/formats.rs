//! Formatos de archivo además de zip: tar (sin comprimir, gz, xz, zst, bz2), 7z, rar (con el
//! programa `unrar`, si está) y ficheros sueltos comprimidos (`.gz`, `.xz`, `.zst`, `.bz2`).
//!
//! Todos se extraen en la carpeta temporal que prepara [`super::extract`], con las mismas
//! reglas que el zip: nada fuera del destino, sin setuid/setgid, symlinks al final.

use std::{
    fs::{self, File},
    io::{self, BufReader, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

use crate::ops::{OpError, Progress, Report};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarZst,
    TarBz2,
    SevenZ,
    Rar,
    /// Un solo fichero comprimido: se descomprime quitando la extensión.
    Gz,
    Xz,
    Zst,
    Bz2,
}

impl Format {
    /// Por la extensión, sin distinguir mayúsculas.
    pub fn detect(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let ends = |suffixes: &[&str]| suffixes.iter().any(|suffix| name.ends_with(suffix));
        Some(if ends(&[".tar.gz", ".tgz"]) {
            Self::TarGz
        } else if ends(&[".tar.xz", ".txz"]) {
            Self::TarXz
        } else if ends(&[".tar.zst", ".tzst"]) {
            Self::TarZst
        } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
            Self::TarBz2
        } else if ends(&[".tar"]) {
            Self::Tar
        } else if ends(&[".zip"]) {
            Self::Zip
        } else if ends(&[".7z"]) {
            Self::SevenZ
        } else if ends(&[".rar"]) {
            Self::Rar
        } else if ends(&[".gz"]) {
            Self::Gz
        } else if ends(&[".xz"]) {
            Self::Xz
        } else if ends(&[".zst"]) {
            Self::Zst
        } else if ends(&[".bz2"]) {
            Self::Bz2
        } else {
            return None;
        })
    }

    /// El nombre sin la extensión del formato ("fotos.tar.gz" → "fotos").
    pub fn stem(self, name: &str) -> String {
        let lower = name.to_lowercase();
        let suffixes: &[&str] = match self {
            Self::Zip => &[".zip"],
            Self::Tar => &[".tar"],
            Self::TarGz => &[".tar.gz", ".tgz"],
            Self::TarXz => &[".tar.xz", ".txz"],
            Self::TarZst => &[".tar.zst", ".tzst"],
            Self::TarBz2 => &[".tar.bz2", ".tbz2", ".tbz"],
            Self::SevenZ => &[".7z"],
            Self::Rar => &[".rar"],
            Self::Gz => &[".gz"],
            Self::Xz => &[".xz"],
            Self::Zst => &[".zst"],
            Self::Bz2 => &[".bz2"],
        };
        suffixes
            .iter()
            .find(|suffix| lower.ends_with(*suffix))
            .map_or_else(|| name.to_owned(), |suffix| name[..name.len() - suffix.len()].to_owned())
    }
}

/// Cuenta los bytes leídos del archivo comprimido (para el progreso) y atiende a cancelar.
struct Counting<'a, R> {
    inner: R,
    progress: Option<&'a Progress>,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Progress::check(self.progress)?;
        let n = self.inner.read(buf)?;
        if let Some(progress) = self.progress {
            progress.add(n as u64);
        }
        Ok(n)
    }
}

/// Abre el archivo con el progreso medido sobre su tamaño comprimido.
fn open_counted<'a>(archive: &Path, progress: Option<&'a Progress>) -> io::Result<Counting<'a, BufReader<File>>> {
    let file = File::open(archive)?;
    if let Some(progress) = progress {
        progress.total.store(file.metadata()?.len(), std::sync::atomic::Ordering::Relaxed);
    }
    Ok(Counting { inner: BufReader::new(file), progress })
}

/// Ruta relativa segura dentro del destino: sin raíz, sin `..`.
pub fn safe_relative(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Extrae `archive` (de formato `format`, que no es zip) dentro de `root`.
pub fn unpack(format: Format, archive: &Path, root: &Path, progress: Option<&Progress>, report: &mut Report) -> io::Result<()> {
    let input = open_counted(archive, progress)?;
    match format {
        Format::Tar => unpack_tar(input, root, report),
        Format::TarGz => unpack_tar(flate2::read::MultiGzDecoder::new(input), root, report),
        Format::TarXz => unpack_tar(lzma_rust2::XzReader::new(input, true), root, report),
        Format::TarZst => unpack_tar(zstd::stream::read::Decoder::new(input)?, root, report),
        Format::TarBz2 => unpack_tar(bzip2::read::MultiBzDecoder::new(input), root, report),
        Format::Gz => single(flate2::read::MultiGzDecoder::new(input), format, archive, root),
        Format::Xz => single(lzma_rust2::XzReader::new(input, true), format, archive, root),
        Format::Zst => single(zstd::stream::read::Decoder::new(input)?, format, archive, root),
        Format::Bz2 => single(bzip2::read::MultiBzDecoder::new(input), format, archive, root),
        Format::SevenZ => unpack_7z(archive, root, progress, report),
        Format::Rar => unpack_rar(archive, root),
        Format::Zip => unreachable!("el zip lo extrae super::unpack"),
    }
}

/// Un fichero suelto comprimido: se descomprime con el nombre sin la extensión.
fn single(mut reader: impl Read, format: Format, archive: &Path, root: &Path) -> io::Result<()> {
    let name = format.stem(&archive.file_name().unwrap_or_default().to_string_lossy());
    let name = if name.is_empty() { "descomprimido".to_owned() } else { name };
    let mut out = File::options().write(true).create_new(true).mode(0o644).open(root.join(name))?;
    io::copy(&mut reader, &mut out)?;
    Ok(())
}

fn unpack_tar(reader: impl Read, root: &Path, report: &mut Report) -> io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    let mut links: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut hard: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut times = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw = entry.path()?.into_owned();
        let Some(relative) = safe_relative(&raw) else {
            report.errors.push(OpError::Io(raw.display().to_string(), io::Error::new(io::ErrorKind::InvalidData, "ruta fuera del destino")));
            continue;
        };
        let path = root.join(&relative);
        let header = entry.header();
        let mode = header.mode().unwrap_or(0o644) & 0o777;
        let mtime = header.mtime().ok().map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        match header.entry_type() {
            tar::EntryType::Directory => fs::create_dir_all(&path)?,
            tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out = File::options().write(true).create_new(true).mode(mode | 0o600).open(&path)?;
                io::copy(&mut entry, &mut out)?;
                fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            }
            tar::EntryType::Symlink => {
                if let Some(target) = entry.link_name()? {
                    links.push((path, target.into_owned()));
                }
                continue;
            }
            tar::EntryType::Link => {
                // Un enlace duro apunta a otra entrada del mismo tar: se copia al final.
                if let Some(target) = entry.link_name()?.and_then(|t| safe_relative(&t)) {
                    hard.push((path, root.join(target)));
                }
                continue;
            }
            // Dispositivos, FIFOs, cabeceras extendidas…: no se crean.
            _ => continue,
        }
        if let Some(time) = mtime {
            times.push((path, time));
        }
    }
    for (path, target) in hard {
        if let Err(error) = fs::copy(&target, &path) {
            report.errors.push(OpError::Io(crate::ops::file_name(&path), error));
        }
    }
    finish(links, times, report);
    Ok(())
}

/// Symlinks al final (ningún fichero se escribe a través de uno) y fechas al final del todo.
fn finish(links: Vec<(PathBuf, PathBuf)>, times: Vec<(PathBuf, SystemTime)>, report: &mut Report) {
    for (path, target) in links {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(error) = std::os::unix::fs::symlink(&target, &path) {
            report.errors.push(OpError::Io(crate::ops::file_name(&path), error));
        }
    }
    for (path, time) in times.into_iter().rev() {
        if let Ok(file) = File::open(&path) {
            let _ = file.set_modified(time);
        }
    }
}

fn unpack_7z(archive: &Path, root: &Path, progress: Option<&Progress>, report: &mut Report) -> io::Result<()> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty()).map_err(io::Error::other)?;
    let mut errors = Vec::new();
    reader
        .for_each_entries(|entry, data| {
            Progress::check(progress).map_err(sevenz_rust2::Error::from)?;
            let Some(relative) = safe_relative(Path::new(entry.name())) else {
                errors.push(OpError::Io(entry.name().to_owned(), io::Error::new(io::ErrorKind::InvalidData, "ruta fuera del destino")));
                return Ok(true);
            };
            let path = root.join(relative);
            if entry.is_directory() {
                fs::create_dir_all(&path)?;
                return Ok(true);
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::options().write(true).create_new(true).mode(0o644).open(&path)?;
            let copied = io::copy(data, &mut out)?;
            if let Some(progress) = progress {
                progress.add(copied);
            }
            Ok(true)
        })
        .map_err(io::Error::other)?;
    report.errors.extend(errors);
    Ok(())
}

/// RAR solo con el programa `unrar` (su licencia no permite incluir el código).
fn unpack_rar(archive: &Path, root: &Path) -> io::Result<()> {
    let output = std::process::Command::new("unrar")
        // x: con carpetas; -o-: nunca sobrescribir; -y: sin preguntas; -p-: sin contraseña.
        .args(["x", "-o-", "-y", "-p-", "--"])
        .arg(archive)
        .arg(format!("{}/", root.display()))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => io::Error::new(io::ErrorKind::Unsupported, "para extraer RAR instala unrar"),
            _ => error,
        })?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(io::Error::other(format!("unrar: {}", stderr.trim())))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn detects_formats_and_stems() {
        let cases = [
            ("a.tar.gz", Format::TarGz, "a"),
            ("a.TGZ", Format::TarGz, "a"),
            ("a.tar.xz", Format::TarXz, "a"),
            ("a.tar.zst", Format::TarZst, "a"),
            ("a.tar.bz2", Format::TarBz2, "a"),
            ("a.tar", Format::Tar, "a"),
            ("a.7z", Format::SevenZ, "a"),
            ("a.rar", Format::Rar, "a"),
            ("notas.txt.gz", Format::Gz, "notas.txt"),
            ("b.zip", Format::Zip, "b"),
        ];
        for (name, format, stem) in cases {
            assert_eq!(Format::detect(Path::new(name)), Some(format), "{name}");
            assert_eq!(format.stem(name), stem, "{name}");
        }
        assert_eq!(Format::detect(Path::new("a.txt")), None);
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        assert_eq!(safe_relative(Path::new("a/./b")), Some(PathBuf::from("a/b")));
        assert_eq!(safe_relative(Path::new("../x")), None);
        assert_eq!(safe_relative(Path::new("/etc/passwd")), None);
        assert_eq!(safe_relative(Path::new("a/../../x")), None);
    }

    fn tar_bytes() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o4755); // setuid: se quita al extraer
        header.set_mtime(1_700_000_000);
        header.set_cksum();
        builder.append_data(&mut header, "dir/a.txt", &b"hola"[..]).unwrap();
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_cksum();
        builder.append_link(&mut link, "dir/enlace", "a.txt").unwrap();
        builder.into_inner().unwrap()
    }

    #[test]
    fn tar_variants_round_trip_with_the_same_rules() {
        let raw = tar_bytes();
        let compressed: Vec<(Format, Vec<u8>)> = vec![
            (Format::Tar, raw.clone()),
            (Format::TarGz, {
                let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                e.write_all(&raw).unwrap();
                e.finish().unwrap()
            }),
            (Format::TarZst, zstd::stream::encode_all(&raw[..], 1).unwrap()),
            (Format::TarBz2, {
                let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
                e.write_all(&raw).unwrap();
                e.finish().unwrap()
            }),
            (Format::TarXz, {
                let mut e = lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
                e.write_all(&raw).unwrap();
                e.finish().unwrap()
            }),
        ];
        for (format, bytes) in compressed {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("x.archive");
            fs::write(&archive, bytes).unwrap();
            let root = dir.path().join("out");
            fs::create_dir(&root).unwrap();
            let mut report = Report::default();
            let progress = Progress::default();
            unpack(format, &archive, &root, Some(&progress), &mut report).unwrap();
            assert!(report.errors.is_empty(), "{format:?}: {:?}", report.errors);
            assert_eq!(fs::read_to_string(root.join("dir/a.txt")).unwrap(), "hola", "{format:?}");
            let mode = fs::metadata(root.join("dir/a.txt")).unwrap().permissions().mode();
            assert_eq!(mode & 0o7777, 0o755, "{format:?}: sin setuid");
            assert_eq!(fs::read_link(root.join("dir/enlace")).unwrap(), Path::new("a.txt"));
            assert!(progress.bytes.load(std::sync::atomic::Ordering::Relaxed) > 0);
        }
    }

    #[test]
    fn tar_entries_escaping_are_rejected() {
        // `tar::Builder` se niega a escribir "../": se arma la cabecera a mano.
        let mut header = tar::Header::new_old();
        header.set_size(1);
        header.set_mode(0o644);
        header.as_old_mut().name[..9].copy_from_slice(b"../fuera1");
        header.set_cksum();
        let mut raw = Vec::new();
        raw.extend_from_slice(header.as_bytes());
        raw.extend_from_slice(&[b'x']);
        raw.resize(1024, 0);
        raw.extend_from_slice(&[0; 1024]);
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("malo.tar");
        fs::write(&archive, raw).unwrap();
        let root = dir.path().join("out");
        fs::create_dir(&root).unwrap();
        let mut report = Report::default();
        unpack(Format::Tar, &archive, &root, None, &mut report).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(!dir.path().join("fuera1").exists());
    }

    #[test]
    fn single_compressed_files() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("notas.txt.gz");
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(b"texto").unwrap();
        fs::write(&archive, e.finish().unwrap()).unwrap();
        let root = dir.path().join("out");
        fs::create_dir(&root).unwrap();
        unpack(Format::Gz, &archive, &root, None, &mut Report::default()).unwrap();
        assert_eq!(fs::read_to_string(root.join("notas.txt")).unwrap(), "texto");
    }
}
