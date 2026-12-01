//! Servidores remotos por SFTP y FTP/FTPS.
//!
//! Cada protocolo implementa [`RemoteFs`], una interfaz mínima de sistema de ficheros
//! (listar, stat, crear exclusivo, renombrar sin pisar, borrar, leer y escribir). Toda la
//! lógica de copiar, mover, deshacer… vive una sola vez en [`ops`] sobre esa interfaz, y se
//! prueba contra un sistema de ficheros en memoria ([`fake`]).
//!
//! Las sesiones se reutilizan ([`session`]): abrir una conexión SSH cuesta cientos de ms.
//!
//! Garantías, como en local y S3:
//! - **Nunca sobrescribe.** SFTP crea con `O_EXCL` y su `rename` falla si el destino existe.
//!   FTP no tiene creación exclusiva: se comprueba que el nombre está libre justo antes de
//!   publicar (queda una ventana mínima si otro proceso escribe ese mismo nombre a la vez).
//! - **Nada a medias.** Lo subido se escribe con un nombre temporal oculto y se publica al
//!   final con un renombrado; lo descargado, en una carpeta temporal local.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    sync::Mutex,
    time::SystemTime,
};

use crate::{
    fs::{Entry, Kind},
    ops::Progress,
};

pub mod connection;
#[cfg(test)]
pub mod fake;
mod ftp;
pub mod ops;
mod sftp;

pub use connection::{Connection, Protocol};

/// Algo en un servidor: una carpeta donde se está o un elemento sobre el que actuar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemotePath {
    pub connection: String,
    /// Ruta absoluta POSIX ("/home/ana/fotos").
    pub path: String,
}

impl RemotePath {
    pub fn new(connection: impl Into<String>, path: impl Into<String>) -> Self {
        Self { connection: connection.into(), path: path.into() }
    }

    pub fn name(&self) -> &str {
        name(&self.path)
    }

    pub fn join(&self, child: &str) -> Self {
        Self { connection: self.connection.clone(), path: join(&self.path, child) }
    }

    pub fn parent(&self) -> Option<Self> {
        parent(&self.path).map(|path| Self { connection: self.connection.clone(), path: path.to_owned() })
    }

    /// `sftp://conexión/ruta`: lo que se copia al portapapeles.
    pub fn uri(&self) -> String {
        format!("{}:{}", self.connection, self.path)
    }

    /// Para mostrar: el nombre de la carpeta, o la conexión en la raíz.
    pub fn label(&self) -> String {
        if self.path == "/" { self.connection.clone() } else { self.name().to_owned() }
    }
}

/// ¿Es un nombre que se puede usar tal cual? Un servidor malicioso podría devolver `..`, `a/b`
/// o `../../.bashrc` en un listado para escribir fuera de la carpeta al descargar (o borrar
/// fuera de ella en el servidor). Esos nombres se descartan al listar.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

pub fn join(dir: &str, child: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{child}") } else { format!("{dir}/{child}") }
}

pub fn name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

pub fn parent(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/"),
        Some(i) => Some(&trimmed[..i]),
        None => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteKind {
    Dir,
    File,
    Symlink { to_dir: bool },
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub kind: RemoteKind,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

impl RemoteEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == RemoteKind::Dir
    }

    fn to_entry(&self) -> Entry {
        let kind = match self.kind {
            RemoteKind::Dir => Kind::Dir,
            RemoteKind::File => Kind::File,
            RemoteKind::Symlink { to_dir } => Kind::Symlink { to_dir },
            RemoteKind::Other => Kind::Other,
        };
        let size = (self.kind == RemoteKind::File).then_some(self.size).flatten();
        Entry::remote(&self.name, &self.name, kind, size, self.modified)
    }
}

/// Sistema de ficheros remoto mínimo. Bloqueante: se llama desde hilos de trabajo.
/// Las rutas son absolutas y con `/`.
pub trait RemoteFs: Send {
    /// Carpeta inicial del usuario.
    fn home(&mut self) -> io::Result<String>;
    fn list(&mut self, dir: &str) -> io::Result<Vec<RemoteEntry>>;
    /// Como `lstat`: no sigue symlinks. `Ok(None)` si no existe.
    fn stat(&mut self, path: &str) -> io::Result<Option<RemoteEntry>>;
    /// Falla con `AlreadyExists` si ya existe.
    fn mkdir(&mut self, path: &str) -> io::Result<()>;
    fn rmdir(&mut self, path: &str) -> io::Result<()>;
    fn remove(&mut self, path: &str) -> io::Result<()>;
    /// Nunca sobrescribe: `AlreadyExists` si `to` existe.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
    fn read(&mut self, path: &str, sink: &mut dyn Write, progress: Option<&Progress>) -> io::Result<()>;
    /// Crea `path`, que no debe existir, con el contenido de `source`.
    fn write_new(&mut self, path: &str, source: &mut dyn Read, progress: Option<&Progress>) -> io::Result<()>;
    fn symlink(&mut self, path: &str, target: &str) -> io::Result<()>;
    fn read_link(&mut self, path: &str) -> io::Result<String>;
    /// Fecha de modificación. Lo hace si el servidor lo admite; si no, no pasa nada.
    fn set_modified(&mut self, _path: &str, _time: SystemTime) -> io::Result<()> {
        Ok(())
    }
    /// ¿Sigue viva la conexión? Se pregunta antes de reutilizar una sesión guardada.
    fn alive(&mut self) -> bool;
}

/// Copia por bloques sumando el progreso y atendiendo a la cancelación.
pub fn copy_chunks(reader: &mut dyn Read, writer: &mut dyn Write, progress: Option<&Progress>) -> io::Result<u64> {
    let mut buffer = vec![0; 256 * 1024];
    let mut total = 0;
    loop {
        Progress::check(progress)?;
        let n = match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted && !progress.is_some_and(Progress::is_cancelled) => continue,
            Err(error) => return Err(error),
        };
        writer.write_all(&buffer[..n])?;
        total += n as u64;
        if let Some(progress) = progress {
            progress.add(n as u64);
        }
    }
}

// ---------------------------------------------------------------- errores ----

/// Errores que la interfaz resuelve preguntando al usuario. Viajan dentro de un `io::Error`
/// ([`as_prompt`]) para no complicar las firmas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// Hace falta la contraseña (o la frase de la clave) de la conexión.
    Password { connection: String, retry: bool },
    /// Servidor SSH nuevo: confirmar su huella antes de fiarse de él.
    UnknownHost { connection: String, host: String, port: u16, fingerprint: String, key: String },
    /// FTP sin TLS: solo con permiso expreso en la conexión.
    PlainFtp { connection: String },
}

impl std::fmt::Display for Prompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password { connection, .. } => write!(f, "{connection}: hace falta la contraseña"),
            Self::UnknownHost { host, fingerprint, .. } => write!(f, "servidor desconocido {host} ({fingerprint})"),
            Self::PlainFtp { connection } => write!(f, "{connection}: el servidor no admite FTPS"),
        }
    }
}

impl std::error::Error for Prompt {}

impl From<Prompt> for io::Error {
    fn from(prompt: Prompt) -> Self {
        io::Error::new(io::ErrorKind::PermissionDenied, prompt)
    }
}

pub fn as_prompt(error: &io::Error) -> Option<&Prompt> {
    error.get_ref()?.downcast_ref::<Prompt>()
}

// ---------------------------------------------------------------- sesiones ----

/// Conexiones conocidas y contraseñas en memoria (la app las saca del llavero).
#[derive(Default)]
struct Registry {
    connections: Vec<Connection>,
    secrets: HashMap<String, String>,
    idle: HashMap<String, Vec<Box<dyn RemoteFs>>>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut guard = REGISTRY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(guard.get_or_insert_with(Registry::default))
}

/// Sustituye las conexiones. Las sesiones abiertas de las que cambian se cierran.
pub fn set_connections(connections: Vec<Connection>) {
    registry(|registry| {
        registry.idle.retain(|name, _| {
            let old = registry.connections.iter().find(|c| &c.name == name);
            let new = connections.iter().find(|c| &c.name == name);
            old == new && new.is_some()
        });
        registry.connections = connections;
    });
}

pub fn find_connection(name: &str) -> io::Result<Connection> {
    registry(|registry| registry.connections.iter().find(|c| c.name == name).cloned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("la conexión «{name}» no existe")))
}

/// Contraseña (o frase de la clave) para las próximas conexiones. `None` la olvida.
pub fn set_secret(connection: &str, secret: Option<String>) {
    registry(|registry| {
        registry.idle.remove(connection);
        match secret {
            Some(secret) => registry.secrets.insert(connection.to_owned(), secret),
            None => registry.secrets.remove(connection),
        };
    });
}

pub fn has_secret(connection: &str) -> bool {
    registry(|registry| registry.secrets.contains_key(connection))
}

/// La conexión cambió de nombre: la contraseña en memoria la acompaña.
pub fn rename_secret(from: &str, to: &str) {
    if from == to {
        return;
    }
    registry(|registry| {
        registry.idle.remove(from);
        if let Some(secret) = registry.secrets.remove(from) {
            registry.secrets.insert(to.to_owned(), secret);
        }
    });
}

/// Una sesión prestada. Vuelve a la reserva al soltarla, salvo que haya fallado la conexión.
pub struct Session {
    name: String,
    fs: Option<Box<dyn RemoteFs>>,
    broken: bool,
}

impl Session {
    /// Marca la sesión como rota si el error es de conexión (no se reutilizará).
    pub fn check<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if let Err(error) = &result
            && matches!(
                error.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::NotConnected
                    | io::ErrorKind::TimedOut
                    | io::ErrorKind::Interrupted
            )
        {
            self.broken = true;
        }
        result
    }
}

impl std::ops::Deref for Session {
    type Target = dyn RemoteFs;
    fn deref(&self) -> &Self::Target {
        self.fs.as_deref().expect("sesión viva")
    }
}

impl std::ops::DerefMut for Session {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.fs.as_deref_mut().expect("sesión viva")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.broken
            && let Some(fs) = self.fs.take()
        {
            registry(|registry| {
                let idle = registry.idle.entry(self.name.clone()).or_default();
                // Pocas sesiones en reposo: lo normal es una para listar y otra para un trabajo.
                if idle.len() < 3 {
                    idle.push(fs);
                }
            });
        }
    }
}

/// Toma una sesión libre de la conexión o abre otra.
pub fn session(connection: &str) -> io::Result<Session> {
    while let Some(mut fs) = registry(|registry| registry.idle.get_mut(connection).and_then(Vec::pop)) {
        if fs.alive() {
            return Ok(Session { name: connection.to_owned(), fs: Some(fs), broken: false });
        }
    }
    let config = find_connection(connection)?;
    let secret = registry(|registry| registry.secrets.get(connection).cloned());
    let fs = connect(&config, secret.as_deref())?;
    Ok(Session { name: connection.to_owned(), fs: Some(fs), broken: false })
}

fn connect(config: &Connection, secret: Option<&str>) -> io::Result<Box<dyn RemoteFs>> {
    #[cfg(test)]
    if let Some(fs) = fake::open(&config.name) {
        return Ok(fs);
    }
    match config.protocol {
        Protocol::Sftp => sftp::connect(config, secret),
        Protocol::Ftp => ftp::connect(config, secret),
    }
}

/// Apunta en `~/.ssh/known_hosts` la clave de un servidor que el usuario aceptó.
pub fn trust_host(host: &str, port: u16, key: &str) -> io::Result<()> {
    sftp::trust_host(host, port, key)
}

// ----------------------------------------------------------------- listar ----

/// Lista una carpeta remota para la interfaz. Sin ruta (`""`), la carpeta inicial.
pub fn list(location: &RemotePath, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut session = session(&location.connection)?;
    let entries = session.list(&location.path);
    let entries = session.check(entries)?;
    Ok(entries
        .iter()
        .filter(|entry| show_hidden || !entry.name.starts_with('.'))
        .map(RemoteEntry::to_entry)
        .collect())
}

/// Carpeta inicial de la conexión: la que diga la conexión o la del usuario en el servidor.
pub fn start_path(connection: &str) -> io::Result<String> {
    let config = find_connection(connection)?;
    if let Some(path) = config.path.filter(|path| path.starts_with('/')) {
        return Ok(path);
    }
    let mut session = session(connection)?;
    let home = session.home();
    session.check(home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_paths() {
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(name("/a/b/"), "b");
        assert_eq!(parent("/a/b"), Some("/a"));
        assert_eq!(parent("/a"), Some("/"));
        assert_eq!(parent("/"), None);
        let path = RemotePath::new("srv", "/");
        assert_eq!(path.label(), "srv");
        assert_eq!(path.join("x").label(), "x");
    }

    #[test]
    fn unsafe_names_from_servers_are_rejected() {
        for bad in ["", ".", "..", "../x", "a/b", "/etc", "a\0b"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        for good in ["a", ".oculto", "a b", "niño.txt", "..a"] {
            assert!(safe_name(good), "{good:?}");
        }
    }

    #[test]
    fn prompts_survive_inside_io_errors() {
        let error: io::Error = Prompt::Password { connection: "srv".into(), retry: false }.into();
        assert_eq!(as_prompt(&error), Some(&Prompt::Password { connection: "srv".into(), retry: false }));
        assert!(as_prompt(&io::Error::other("x")).is_none());
    }
}
