//! SFTP sobre SSH con `russh` (Rust puro).
//!
//! - **Huella del servidor**: se comprueba contra `~/.ssh/known_hosts`, como `ssh`. Si el
//!   servidor no está, se pregunta al usuario ([`Prompt::UnknownHost`]) y solo se apunta si
//!   lo acepta. Si la clave cambió, se rechaza la conexión sin preguntar.
//! - **Autenticación**, por orden: ssh-agent, la clave de la conexión o las de `~/.ssh`
//!   (`id_ed25519`, `id_ecdsa`, `id_rsa`) y, si hace falta, contraseña.
//! - `russh` es asíncrono: cada llamada se ejecuta en un runtime de tokio propio.

use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use russh::{
    client,
    keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate},
};
use russh_sftp::{
    client::{SftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Connection, Prompt, RemoteEntry, RemoteFs, RemoteKind, connection::Auth};
use crate::ops::Progress;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const CHUNK: usize = 256 * 1024;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: once_cell::sync::Lazy<tokio::runtime::Runtime> = once_cell::sync::Lazy::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("fex-ssh")
            .enable_all()
            .build()
            .expect("runtime de tokio para SSH")
    });
    &RUNTIME
}

/// Comprueba la clave del servidor. Lo que haya que contar al usuario queda en `verdict`.
struct Client {
    connection: String,
    host: String,
    port: u16,
    verdict: Arc<Mutex<Option<io::Error>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, server_key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_key else {
            *self.verdict.lock().unwrap() =
                Some(io::Error::new(io::ErrorKind::Unsupported, "certificados de servidor no soportados"));
            return Ok(false);
        };
        match russh::keys::check_known_hosts(&self.host, self.port, key) {
            Ok(true) => Ok(true),
            Err(russh::keys::Error::KeyChanged { line }) => {
                *self.verdict.lock().unwrap() = Some(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "¡LA CLAVE DEL SERVIDOR {} HA CAMBIADO! Puede ser un ataque. Revisa ~/.ssh/known_hosts, línea {line}",
                        self.host
                    ),
                ));
                Ok(false)
            }
            // No está (o no hay known_hosts): preguntar.
            Ok(false) | Err(_) => {
                *self.verdict.lock().unwrap() = Some(
                    Prompt::UnknownHost {
                        connection: self.connection.clone(),
                        host: self.host.clone(),
                        port: self.port,
                        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                        key: key.to_openssh().unwrap_or_default(),
                    }
                    .into(),
                );
                Ok(false)
            }
        }
    }
}

pub struct Sftp {
    handle: client::Handle<Client>,
    sftp: SftpSession,
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn ssh_error(error: russh::Error) -> io::Error {
    match error {
        russh::Error::IO(error) => error,
        russh::Error::Disconnect | russh::Error::HUP | russh::Error::SendError => {
            io::Error::new(io::ErrorKind::ConnectionAborted, error.to_string())
        }
        other => io::Error::other(other.to_string()),
    }
}

fn sftp_error(error: SftpError) -> io::Error {
    match &error {
        SftpError::Status(status) => {
            let kind = match status.status_code {
                StatusCode::NoSuchFile => io::ErrorKind::NotFound,
                StatusCode::PermissionDenied => io::ErrorKind::PermissionDenied,
                StatusCode::NoConnection | StatusCode::ConnectionLost => io::ErrorKind::ConnectionAborted,
                StatusCode::OpUnsupported => io::ErrorKind::Unsupported,
                _ => io::ErrorKind::Other,
            };
            let message = if status.error_message.is_empty() { status.status_code.to_string() } else { status.error_message.clone() };
            io::Error::new(kind, message)
        }
        SftpError::Timeout => io::Error::new(io::ErrorKind::TimedOut, "el servidor no responde"),
        SftpError::IO(message) => io::Error::new(io::ErrorKind::ConnectionAborted, message.clone()),
        _ => other(error),
    }
}

/// Conecta, comprueba la huella, se autentica y abre el subsistema SFTP.
pub fn connect(config: &Connection, secret: Option<&str>) -> io::Result<Box<dyn RemoteFs>> {
    runtime().block_on(async {
        let verdict = Arc::new(Mutex::new(None));
        let handler = Client {
            connection: config.name.clone(),
            host: config.host.clone(),
            port: config.port(),
            verdict: verdict.clone(),
        };
        let ssh = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(600)),
            keepalive_interval: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let connected = tokio::time::timeout(CONNECT_TIMEOUT, client::connect(ssh, (config.host.as_str(), config.port()), handler)).await;
        let mut handle = match connected {
            Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{}: no responde", config.host))),
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => return Err(verdict.lock().unwrap().take().unwrap_or_else(|| ssh_error(error))),
        };
        authenticate(&mut handle, config, secret).await?;
        let channel = handle.channel_open_session().await.map_err(ssh_error)?;
        channel.request_subsystem(true, "sftp").await.map_err(ssh_error)?;
        let sftp = SftpSession::new(channel.into_stream()).await.map_err(sftp_error)?;
        Ok(Box::new(Sftp { handle, sftp }) as Box<dyn RemoteFs>)
    })
}

fn auth_ok(result: Result<client::AuthResult, russh::Error>) -> io::Result<bool> {
    Ok(result.map_err(ssh_error)?.success())
}

async fn authenticate(handle: &mut client::Handle<Client>, config: &Connection, secret: Option<&str>) -> io::Result<()> {
    let user = config.user();
    let rsa_hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
    let password_prompt = |retry| -> io::Error { Prompt::Password { connection: config.name.clone(), retry }.into() };

    // Contraseña elegida expresamente.
    if config.auth == Auth::Password {
        let Some(password) = secret else { return Err(password_prompt(false)) };
        return if auth_ok(handle.authenticate_password(&user, password).await)? { Ok(()) } else { Err(password_prompt(true)) };
    }

    // ssh-agent.
    if let Ok(mut agent) = russh::keys::agent::client::AgentClient::connect_env().await
        && let Ok(identities) = agent.request_identities().await
    {
        for identity in identities {
            let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity else { continue };
            if let Ok(result) = handle.authenticate_publickey_with(&user, key, rsa_hash, &mut agent).await
                && result.success()
            {
                return Ok(());
            }
        }
    }

    // Claves en disco: la de la conexión o las habituales.
    let keys: Vec<PathBuf> = match &config.auth {
        Auth::Key(path) => vec![path.clone()],
        _ => std::env::var_os("HOME")
            .map(|home| ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|name| PathBuf::from(&home).join(".ssh").join(name)).collect())
            .unwrap_or_default(),
    };
    let mut encrypted_without_secret = false;
    for path in keys.iter().filter(|path| path.exists()) {
        let key = match russh::keys::load_secret_key(path, secret) {
            Ok(key) => key,
            Err(russh::keys::Error::KeyIsEncrypted) => {
                encrypted_without_secret |= secret.is_none();
                continue;
            }
            Err(_) if secret.is_some() && matches!(config.auth, Auth::Key(_)) => return Err(password_prompt(true)),
            Err(_) => continue,
        };
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
        if auth_ok(handle.authenticate_publickey(&user, key).await)? {
            return Ok(());
        }
    }

    // Una clave cifrada propia de la conexión: su frase.
    if encrypted_without_secret && matches!(config.auth, Auth::Key(_)) {
        return Err(password_prompt(false));
    }
    // Con una clave elegida, el secreto es su frase de paso: nunca se manda al servidor
    // como contraseña (un servidor que rechaza la clave no debe aprender la frase).
    if matches!(config.auth, Auth::Key(_)) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "el servidor no acepta la clave"));
    }
    // Último recurso: contraseña (si el servidor la admite).
    match secret {
        Some(password) if auth_ok(handle.authenticate_password(&user, password).await)? => Ok(()),
        Some(_) => Err(password_prompt(true)),
        None => Err(password_prompt(false)),
    }
}

/// Apunta la clave aceptada en `~/.ssh/known_hosts`.
pub fn trust_host(host: &str, port: u16, key: &str) -> io::Result<()> {
    let key = PublicKey::from_openssh(key).map_err(other)?;
    russh::keys::known_hosts::learn_known_hosts(host, port, &key).map_err(other)
}

fn entry(name: String, attrs: &FileAttributes, target_is_dir: bool) -> RemoteEntry {
    let kind = if attrs.is_dir() {
        RemoteKind::Dir
    } else if attrs.is_symlink() {
        RemoteKind::Symlink { to_dir: target_is_dir }
    } else if attrs.is_regular() {
        RemoteKind::File
    } else {
        RemoteKind::Other
    };
    RemoteEntry {
        name,
        kind,
        size: attrs.size,
        modified: attrs.mtime.map(|secs| UNIX_EPOCH + Duration::from_secs(secs as u64)),
    }
}

impl Sftp {
    fn block<T>(&self, future: impl Future<Output = Result<T, SftpError>>) -> io::Result<T> {
        runtime().block_on(future).map_err(sftp_error)
    }

    fn exists(&self, path: &str) -> bool {
        self.block(self.sftp.symlink_metadata(path)).is_ok()
    }

    /// SFTP v3 responde "Failure" genérico cuando el destino ya existe: se comprueba.
    fn exclusive<T>(&self, path: &str, result: io::Result<T>) -> io::Result<T> {
        match result {
            Err(error) if error.kind() == io::ErrorKind::Other && self.exists(path) => {
                Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{path}: ya existe")))
            }
            other => other,
        }
    }
}

impl RemoteFs for Sftp {
    fn home(&mut self) -> io::Result<String> {
        self.block(self.sftp.canonicalize("."))
    }

    fn list(&mut self, dir: &str) -> io::Result<Vec<RemoteEntry>> {
        let entries = self.block(self.sftp.read_dir(dir))?;
        let mut out = Vec::new();
        for item in entries {
            let name = item.file_name();
            if !super::safe_name(&name) {
                continue;
            }
            let attrs = item.metadata();
            let target_is_dir = attrs.is_symlink()
                && self.block(self.sftp.metadata(super::join(dir, &name))).is_ok_and(|target| target.is_dir());
            out.push(entry(name, &attrs, target_is_dir));
        }
        Ok(out)
    }

    fn stat(&mut self, path: &str) -> io::Result<Option<RemoteEntry>> {
        match self.block(self.sftp.symlink_metadata(path)) {
            Ok(attrs) => {
                let target_is_dir = attrs.is_symlink() && self.block(self.sftp.metadata(path)).is_ok_and(|t| t.is_dir());
                Ok(Some(entry(super::name(path).to_owned(), &attrs, target_is_dir)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn mkdir(&mut self, path: &str) -> io::Result<()> {
        let result = self.block(self.sftp.create_dir(path));
        self.exclusive(path, result)
    }

    fn rmdir(&mut self, path: &str) -> io::Result<()> {
        self.block(self.sftp.remove_dir(path))
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.block(self.sftp.remove_file(path))
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        // OpenSSH no pisa ficheros al renombrar, pero sí carpetas vacías: se comprueba antes.
        if self.exists(to) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{to}: ya existe")));
        }
        let result = self.block(self.sftp.rename(from, to));
        self.exclusive(to, result)
    }

    fn read(&mut self, path: &str, sink: &mut dyn Write, progress: Option<&Progress>) -> io::Result<()> {
        runtime().block_on(async {
            let mut file = self.sftp.open(path).await.map_err(sftp_error)?;
            let mut buffer = vec![0; CHUNK];
            loop {
                Progress::check(progress)?;
                let n = file.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                sink.write_all(&buffer[..n])?;
                if let Some(progress) = progress {
                    progress.add(n as u64);
                }
            }
            file.shutdown().await.ok();
            Ok(())
        })
    }

    fn write_new(&mut self, path: &str, source: &mut dyn Read, progress: Option<&Progress>) -> io::Result<()> {
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let opened = self.block(self.sftp.open_with_flags(path, flags));
        let mut file = self.exclusive(path, opened)?;
        runtime().block_on(async {
            let mut buffer = vec![0; CHUNK];
            loop {
                Progress::check(progress)?;
                let n = source.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n]).await?;
                if let Some(progress) = progress {
                    progress.add(n as u64);
                }
            }
            file.shutdown().await
        })
    }

    fn symlink(&mut self, path: &str, target: &str) -> io::Result<()> {
        // OpenSSH invierte los argumentos de SSH_FXP_SYMLINK respecto a la especificación (y casi
        // todos los servidores son OpenSSH): se envían en su orden.
        let result = self.block(self.sftp.symlink(target, path));
        self.exclusive(path, result)
    }

    fn read_link(&mut self, path: &str) -> io::Result<String> {
        self.block(self.sftp.read_link(path))
    }

    fn set_modified(&mut self, path: &str, time: SystemTime) -> io::Result<()> {
        let secs = time.duration_since(UNIX_EPOCH).map_err(other)?.as_secs() as u32;
        let attrs = FileAttributes { mtime: Some(secs), atime: Some(secs), ..FileAttributes::empty() };
        self.block(self.sftp.set_metadata(path, attrs))
    }

    fn alive(&mut self) -> bool {
        !self.handle.is_closed()
            && runtime().block_on(async { tokio::time::timeout(Duration::from_secs(5), self.sftp.canonicalize(".")).await })
                .is_ok_and(|result| result.is_ok())
    }
}

/// Contra un OpenSSH real. No corre por defecto:
/// `FEX_SFTP_TEST=/ruta cargo test -- --ignored sftp_real`, donde `/ruta` tiene
/// `client_ed25519`, `client_enc` (frase `frase-secreta`) y `data/`, y un `sshd` en
/// 127.0.0.1:2222 que acepta esas claves (ver README).
#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::remote::{RemotePath, as_prompt, ops, set_connections, set_secret};

    fn connection(dir: &Path, key: &str) -> Connection {
        let mut c = Connection::new("sshd-test", super::super::Protocol::Sftp);
        c.host = "127.0.0.1".into();
        c.port = Some(2222);
        c.user = Some(std::env::var("USER").unwrap_or_else(|_| "root".into()));
        c.auth = Auth::Key(dir.join(key));
        c
    }

    #[test]
    #[ignore]
    fn sftp_real() {
        let dir = PathBuf::from(std::env::var("FEX_SFTP_TEST").expect("FEX_SFTP_TEST"));
        // known_hosts propio: el de verdad no se toca.
        let home = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("HOME", home.path()) };
        let config = connection(&dir, "client_ed25519");

        // Servidor desconocido: se pregunta; aceptado, se conecta.
        let Err(error) = connect(&config, None) else { panic!("debería preguntar por la huella") };
        let Some(Prompt::UnknownHost { host, port, fingerprint, key, .. }) = as_prompt(&error).cloned() else {
            panic!("{error}")
        };
        assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
        trust_host(&host, port, &key).unwrap();
        let mut fs = connect(&config, None).expect("conecta tras aceptar la huella");

        // Operaciones básicas contra OpenSSH.
        let base = dir.join("data").join(format!("t{}", std::process::id()));
        let root = base.to_string_lossy().into_owned();
        let _ = fs::remove_dir_all(&base);
        fs.mkdir(&root).unwrap();
        assert_eq!(fs.mkdir(&root).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let file = format!("{root}/a.txt");
        fs.write_new(&file, &mut &b"hola"[..], None).unwrap();
        assert_eq!(fs.write_new(&file, &mut &b"pisar"[..], None).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(base.join("a.txt")).unwrap(), "hola");
        fs.write_new(&format!("{root}/b.txt"), &mut &b"b"[..], None).unwrap();
        assert_eq!(fs.rename(&file, &format!("{root}/b.txt")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(base.join("b.txt")).unwrap(), "b", "rename no pisa");
        fs.symlink(&format!("{root}/enlace"), "a.txt").unwrap();
        assert_eq!(fs::read_link(base.join("enlace")).unwrap(), Path::new("a.txt"), "orden de argumentos de SYMLINK");
        assert_eq!(fs.read_link(&format!("{root}/enlace")).unwrap(), "a.txt");
        let when = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs.set_modified(&file, when).unwrap();
        assert_eq!(fs::metadata(base.join("a.txt")).unwrap().modified().unwrap(), when);
        let mut names: Vec<_> = fs.list(&root).unwrap().into_iter().map(|e| (e.name, e.kind)).collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            names,
            [
                ("a.txt".into(), RemoteKind::File),
                ("b.txt".into(), RemoteKind::File),
                ("enlace".into(), RemoteKind::Symlink { to_dir: false })
            ]
        );
        let mut read = Vec::new();
        fs.read(&file, &mut read, None).unwrap();
        assert_eq!(read, b"hola");
        assert!(fs.stat(&format!("{root}/nada")).unwrap().is_none());
        assert!(fs.alive());

        // La capa común sobre SSH de verdad: subir, bajar, deshacer.
        set_connections(vec![config.clone()]);
        let local = tempfile::tempdir().unwrap();
        fs::create_dir_all(local.path().join("docs/sub")).unwrap();
        fs::write(local.path().join("docs/sub/x.bin"), vec![9u8; 3 * 1024 * 1024]).unwrap();
        let dest = RemotePath::new("sshd-test", &root);
        let progress = crate::ops::Progress::default();
        let up = ops::upload(&[local.path().join("docs")], &dest, crate::ops::Op::Copy, &progress);
        assert!(up.errors.is_empty(), "{:?}", up.errors);
        assert_eq!(fs::read(base.join("docs/sub/x.bin")).unwrap().len(), 3 * 1024 * 1024);
        let down = ops::download(&[dest.join("docs")], local.path(), crate::ops::Op::Copy, &progress);
        assert!(down.errors.is_empty(), "{:?}", down.errors);
        assert_eq!(fs::read(local.path().join("docs (2)/sub/x.bin")).unwrap().len(), 3 * 1024 * 1024);
        assert!(ops::revert(ops::Change::Created(up.remote_created)).errors.is_empty());
        assert!(!base.join("docs").exists());

        // Clave cifrada: sin frase pregunta; con frase entra.
        let encrypted = connection(&dir, "client_enc");
        let error = connect(&encrypted, None).err().unwrap();
        assert!(matches!(as_prompt(&error), Some(Prompt::Password { retry: false, .. })), "{error}");
        connect(&encrypted, Some("frase-secreta")).expect("clave cifrada con su frase");
        let error = connect(&encrypted, Some("mala")).err().unwrap();
        assert!(matches!(as_prompt(&error), Some(Prompt::Password { retry: true, .. })), "{error}");
        set_secret("sshd-test", None);

        // Si la huella cambia, se rechaza sin preguntar.
        let other = fs::read_to_string(dir.join("client_ed25519.pub")).unwrap();
        let other = other.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        fs::write(home.path().join(".ssh/known_hosts"), format!("[127.0.0.1]:2222 {other}\n")).unwrap();
        let error = connect(&config, None).err().unwrap();
        assert!(error.to_string().contains("HA CAMBIADO"), "{error}");
        assert!(as_prompt(&error).is_none());

        fs::remove_dir_all(&base).unwrap();
    }
}
