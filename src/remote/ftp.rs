//! FTP y FTPS (TLS explícito, `AUTH TLS`) con `suppaftp`.
//!
//! - Primero se intenta FTPS, verificando el certificado con los del sistema. Si el servidor
//!   no admite TLS, solo se sigue sin cifrar si la conexión lo permite (`plain_ftp`); si no,
//!   se avisa ([`Prompt::PlainFtp`]).
//! - FTP no tiene creación exclusiva ni `rename` que no pise: se comprueba que el destino
//!   está libre justo antes. Queda una ventana mínima si otro cliente escribe ese mismo
//!   nombre a la vez (con SFTP no pasa).
//! - Listados con `MLSD`/`MLST` si el servidor los tiene (fechas y tipos exactos); si no,
//!   con `LIST` (formato Unix o DOS).

use std::{
    io::{self, Read, Write},
    net::ToSocketAddrs,
    sync::Arc,
    time::{Duration, SystemTime},
};

use suppaftp::{
    FtpError, RustlsConnector, RustlsFtpStream, Status,
    list::{File as Listed, ListParser},
    types::{FileType, Mode},
};

use super::{Connection, Prompt, RemoteEntry, RemoteFs, RemoteKind, connection::Auth};
use crate::ops::Progress;

const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Ftp {
    stream: RustlsFtpStream,
    mlsd: bool,
    mlst: bool,
    mfmt: bool,
}

fn ftp_error(error: FtpError) -> io::Error {
    match error {
        FtpError::ConnectionError(error) => error,
        FtpError::UnexpectedResponse(response) => {
            let kind = match response.status {
                Status::FileUnavailable => io::ErrorKind::NotFound,
                Status::NotLoggedIn => io::ErrorKind::PermissionDenied,
                Status::BadFilename => io::ErrorKind::InvalidInput,
                _ => io::ErrorKind::Other,
            };
            let text = response.as_string().unwrap_or_default();
            io::Error::new(kind, format!("{} {}", response.status.code(), text.trim()))
        }
        other => io::Error::other(other.to_string()),
    }
}

/// Certificados de confianza para FTPS: los del sistema y, si la conexión lo dice, uno propio.
fn tls(config: &Connection) -> io::Result<RustlsConnector> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    for certificate in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(certificate);
    }
    if let Some(path) = &config.ca_file {
        let certificates = CertificateDer::pem_file_iter(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))?;
        for certificate in certificates {
            let certificate = certificate.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))?;
            roots.add(certificate).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        }
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(RustlsConnector::from(Arc::new(config)))
}

fn open(config: &Connection) -> io::Result<RustlsFtpStream> {
    let address = (config.host.as_str(), config.port())
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{}: no se encuentra", config.host)))?;
    let stream = RustlsFtpStream::connect_timeout(address, TIMEOUT).map_err(ftp_error)?;
    stream.get_ref().set_read_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

pub fn connect(config: &Connection, secret: Option<&str>) -> io::Result<Box<dyn RemoteFs>> {
    let mut stream = match open(config)?.into_secure(tls(config)?, &config.host) {
        Ok(secure) => secure,
        // El servidor no admite TLS (o el certificado no es válido).
        // Solo "el servidor no admite AUTH TLS" permite seguir sin cifrar. Un certificado
        // inválido (o cualquier otro fallo de TLS) puede ser un intermediario: nunca se baja
        // a texto plano por eso, aunque la conexión permita FTP sin cifrar.
        Err(FtpError::UnexpectedResponse(_)) if config.plain_ftp => open(config)?,
        Err(FtpError::UnexpectedResponse(_)) => return Err(Prompt::PlainFtp { connection: config.name.clone() }.into()),
        Err(other) => return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("FTPS: {}", ftp_error(other)))),
    };
    let (user, password) = match &config.auth {
        Auth::Anonymous => ("anonymous".to_owned(), "anonymous@".to_owned()),
        _ => match secret {
            Some(password) => (config.user(), password.to_owned()),
            None => return Err(Prompt::Password { connection: config.name.clone(), retry: false }.into()),
        },
    };
    if let Err(error) = stream.login(user.as_str(), password.as_str()) {
        return Err(match error {
            FtpError::UnexpectedResponse(response) if response.status == Status::NotLoggedIn => {
                Prompt::Password { connection: config.name.clone(), retry: true }.into()
            }
            other => ftp_error(other),
        });
    }
    stream.transfer_type(FileType::Binary).map_err(ftp_error)?;
    // EPSV funciona tras NAT e IPv6; si el servidor no lo tiene, PASV con el arreglo de NAT.
    stream.set_mode(Mode::ExtendedPassive);
    stream.set_passive_nat_workaround(true);
    let features = stream.feat().unwrap_or_default();
    let has = |name: &str| features.keys().any(|key| key.eq_ignore_ascii_case(name));
    Ok(Box::new(Ftp { mlsd: has("MLSD") || has("MLST"), mlst: has("MLST"), mfmt: has("MFMT"), stream }))
}

fn entry(file: &Listed) -> Option<RemoteEntry> {
    let name = file.name();
    if !super::safe_name(name) {
        return None;
    }
    // Un symlink en FTP no se puede seguir sin probar: se trata como fichero (RETR lo sigue).
    let kind = if file.is_directory() { RemoteKind::Dir } else { RemoteKind::File };
    Some(RemoteEntry {
        name: name.to_owned(),
        kind,
        size: (!file.is_directory()).then_some(file.size() as u64),
        modified: Some(file.modified()).filter(|time| *time > SystemTime::UNIX_EPOCH),
    })
}

impl Ftp {
    fn try_mode<T>(&mut self, mut action: impl FnMut(&mut RustlsFtpStream) -> Result<T, FtpError>) -> io::Result<T> {
        match action(&mut self.stream) {
            // Algunos servidores no tienen EPSV: se pasa a PASV para siempre.
            Err(FtpError::UnexpectedResponse(response)) if matches!(response.status.code(), 500 | 501 | 502) => {
                self.stream.set_mode(Mode::Passive);
                action(&mut self.stream).map_err(ftp_error)
            }
            other => other.map_err(ftp_error),
        }
    }

    fn exists(&mut self, path: &str) -> io::Result<bool> {
        Ok(self.stat(path)?.is_some())
    }

    fn must_be_free(&mut self, path: &str) -> io::Result<()> {
        if self.exists(path)? {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{path}: ya existe")));
        }
        Ok(())
    }
}

impl RemoteFs for Ftp {
    fn home(&mut self) -> io::Result<String> {
        self.stream.pwd().map_err(ftp_error)
    }

    fn list(&mut self, dir: &str) -> io::Result<Vec<RemoteEntry>> {
        let lines = if self.mlsd {
            self.try_mode(|stream| stream.mlsd(Some(dir)))?
        } else {
            self.try_mode(|stream| stream.list(Some(dir)))?
        };
        Ok(lines
            .iter()
            .filter_map(|line| if self.mlsd { ListParser::parse_mlsd(line).ok() } else { line.parse::<Listed>().ok() })
            .filter_map(|file| entry(&file))
            .collect())
    }

    fn stat(&mut self, path: &str) -> io::Result<Option<RemoteEntry>> {
        if self.mlst {
            return match self.stream.mlst(Some(path)) {
                Ok(line) => Ok(ListParser::parse_mlst(line.trim()).ok().as_ref().and_then(entry).map(|mut found| {
                    // MLST puede devolver la ruta entera como nombre.
                    found.name = super::name(path).to_owned();
                    found
                })),
                Err(FtpError::UnexpectedResponse(response)) if response.status == Status::FileUnavailable => Ok(None),
                Err(error) => Err(ftp_error(error)),
            };
        }
        // Sin MLST: buscarlo en el listado de su carpeta.
        let Some(parent) = super::parent(path) else { return Ok(Some(RemoteEntry { name: "/".into(), kind: RemoteKind::Dir, size: None, modified: None })) };
        let name = super::name(path);
        match self.list(parent) {
            Ok(entries) => Ok(entries.into_iter().find(|entry| entry.name == name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn mkdir(&mut self, path: &str) -> io::Result<()> {
        match self.stream.mkdir(path).map_err(ftp_error) {
            Err(error) if self.exists(path).unwrap_or(false) => {
                Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{path}: ya existe ({error})")))
            }
            other => other,
        }
    }

    fn rmdir(&mut self, path: &str) -> io::Result<()> {
        self.stream.rmdir(path).map_err(ftp_error)
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.stream.rm(path).map_err(ftp_error)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.must_be_free(to)?;
        self.stream.rename(from, to).map_err(ftp_error)
    }

    fn read(&mut self, path: &str, sink: &mut dyn Write, progress: Option<&Progress>) -> io::Result<()> {
        let mut transfer = self.try_mode(|stream| stream.retr_as_stream(path))?;
        let copied = super::copy_chunks(&mut transfer, sink, progress);
        let finished = transfer.finish().map_err(ftp_error);
        copied?;
        finished
    }

    fn write_new(&mut self, path: &str, source: &mut dyn Read, progress: Option<&Progress>) -> io::Result<()> {
        self.must_be_free(path)?;
        let mut transfer = self.try_mode(|stream| stream.put_with_stream(path))?;
        let copied = super::copy_chunks(source, &mut transfer, progress);
        let finished = transfer.finish().map_err(ftp_error);
        copied?;
        finished
    }

    fn symlink(&mut self, _path: &str, _target: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "FTP no admite enlaces simbólicos"))
    }

    fn read_link(&mut self, _path: &str) -> io::Result<String> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "FTP no admite enlaces simbólicos"))
    }

    fn set_modified(&mut self, path: &str, time: SystemTime) -> io::Result<()> {
        if !self.mfmt {
            return Ok(());
        }
        let secs = time.duration_since(SystemTime::UNIX_EPOCH).map_err(io::Error::other)?.as_secs() as i64;
        // MFMT va en UTC: AAAAMMDDhhmmss.
        let time = secs as libc::time_t;
        // SAFETY: `gmtime_r` solo escribe en `tm`, que vive en esta pila.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::gmtime_r(&time, &mut tm) }.is_null() {
            return Ok(());
        }
        let stamp = format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        );
        self.stream.custom_command(format!("MFMT {stamp} {path}"), &[Status::File]).map(drop).map_err(ftp_error)
    }

    fn alive(&mut self) -> bool {
        self.stream.noop().is_ok()
    }
}

/// Contra servidores FTP reales. No corre por defecto:
/// `FEX_FTP_TEST=/ruta cargo test -- --ignored ftp_real`, con FTPS en 127.0.0.1:2121 (certificado
/// firmado por `/ruta/ca.pem`), FTP sin cifrar en :2122, usuario `fex` / `clave-ftp` y raíz
/// `/ruta/data` (ver README).
#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;
    use crate::remote::{Protocol, RemotePath, as_prompt, ops, set_connections, set_secret};

    fn connection(port: u16, ca: Option<PathBuf>) -> Connection {
        let mut c = Connection::new("ftpd-test", Protocol::Ftp);
        c.host = "127.0.0.1".into();
        c.port = Some(port);
        c.user = Some("fex".into());
        c.ca_file = ca;
        c
    }

    #[test]
    #[ignore]
    fn ftp_real() {
        let dir = PathBuf::from(std::env::var("FEX_FTP_TEST").expect("FEX_FTP_TEST"));
        let ca = dir.join("ca.pem");

        // Certificado propio sin su CA: no se conecta (ni se cae a FTP sin cifrar).
        let error = connect(&connection(2121, None), Some("clave-ftp")).err().unwrap();
        assert!(as_prompt(&error).is_none() && error.to_string().contains("FTPS"), "{error}");

        // Con su CA: pide contraseña, rechaza la mala y entra con la buena.
        let config = connection(2121, Some(ca.clone()));
        let error = connect(&config, None).err().unwrap();
        assert!(matches!(as_prompt(&error), Some(Prompt::Password { retry: false, .. })), "{error}");
        let error = connect(&config, Some("mala")).err().unwrap();
        assert!(matches!(as_prompt(&error), Some(Prompt::Password { retry: true, .. })), "{error}");
        let mut fs = connect(&config, Some("clave-ftp")).expect("FTPS con su CA");
        assert_eq!(fs.home().unwrap(), "/");

        let name = format!("t{}", std::process::id());
        let root = format!("/{name}");
        let base = dir.join("data").join(&name);
        let _ = fs::remove_dir_all(&base);
        fs.mkdir(&root).unwrap();
        assert_eq!(fs.mkdir(&root).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let file = format!("{root}/a b.txt");
        fs.write_new(&file, &mut &b"hola"[..], None).unwrap();
        assert_eq!(fs.write_new(&file, &mut &b"pisar"[..], None).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(base.join("a b.txt")).unwrap(), "hola");
        fs.write_new(&format!("{root}/b.txt"), &mut &b"b"[..], None).unwrap();
        assert_eq!(fs.rename(&file, &format!("{root}/b.txt")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs.set_modified(&file, when).unwrap();
        assert_eq!(fs::metadata(base.join("a b.txt")).unwrap().modified().unwrap(), when);
        let stat = fs.stat(&file).unwrap().unwrap();
        assert_eq!((stat.name.as_str(), stat.kind, stat.size), ("a b.txt", RemoteKind::File, Some(4)));
        assert!(fs.stat(&format!("{root}/nada")).unwrap().is_none());
        let mut names: Vec<_> = fs.list(&root).unwrap().into_iter().map(|e| e.name).collect();
        names.sort();
        assert_eq!(names, ["a b.txt", "b.txt"]);
        let mut read = Vec::new();
        fs.read(&file, &mut read, None).unwrap();
        assert_eq!(read, b"hola");
        assert!(fs.alive());

        // La capa común sobre FTPS: subir, bajar, mover dentro, deshacer.
        set_connections(vec![config.clone()]);
        set_secret("ftpd-test", Some("clave-ftp".into()));
        let local = tempfile::tempdir().unwrap();
        fs::create_dir_all(local.path().join("docs/sub")).unwrap();
        fs::write(local.path().join("docs/sub/x.bin"), vec![7u8; 2 * 1024 * 1024]).unwrap();
        let dest = RemotePath::new("ftpd-test", &root);
        let progress = crate::ops::Progress::default();
        let up = ops::upload(&[local.path().join("docs")], &dest, crate::ops::Op::Copy, &progress);
        assert!(up.errors.is_empty(), "{:?}", up.errors);
        assert_eq!(fs::read(base.join("docs/sub/x.bin")).unwrap().len(), 2 * 1024 * 1024);
        assert!(!fs::read_dir(&base).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".fex")));
        let down = ops::download(&[dest.join("docs")], local.path(), crate::ops::Op::Copy, &progress);
        assert!(down.errors.is_empty(), "{:?}", down.errors);
        assert_eq!(fs::read(local.path().join("docs (2)/sub/x.bin")).unwrap().len(), 2 * 1024 * 1024);
        let moved = ops::copy(&[dest.join("b.txt")], &dest.join("docs"), crate::ops::Op::Move, "copia", &progress);
        assert!(moved.errors.is_empty(), "{:?}", moved.errors);
        assert!(base.join("docs/b.txt").exists());
        assert!(ops::revert(ops::Change::Moved(moved.remote_moved)).errors.is_empty());
        assert!(base.join("b.txt").exists());
        assert!(ops::revert(ops::Change::Created(up.remote_created)).errors.is_empty());
        assert!(!base.join("docs").exists());
        set_secret("ftpd-test", None);

        // Servidor sin TLS: se pregunta; con permiso expreso, conecta.
        let mut plain = connection(2122, None);
        let error = connect(&plain, Some("clave-ftp")).err().unwrap();
        assert!(matches!(as_prompt(&error), Some(Prompt::PlainFtp { .. })), "{error}");
        plain.plain_ftp = true;
        let mut fs2 = connect(&plain, Some("clave-ftp")).expect("FTP sin cifrar permitido");
        assert!(fs2.stat(&file).unwrap().is_some());
        // Anónimo.
        plain.auth = Auth::Anonymous;
        let mut anonymous = connect(&plain, None).expect("anónimo");
        assert!(anonymous.stat(&file).unwrap().is_some());

        fs::remove_dir_all(&base).unwrap();
    }
}
