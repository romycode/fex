//! Conexiones a servidores SFTP y FTP/FTPS.
//!
//! Se guardan en el fichero `servers` del directorio de configuración. **Sin contraseñas**:
//! esas van al llavero del sistema. Formato:
//!
//! ```text
//! [nas]
//! protocol = sftp
//! host = nas.local
//! port = 22
//! user = ana
//! auth = key            # auto (ssh-agent y claves de ~/.ssh), key o password
//! key = ~/.ssh/id_nas
//! path = /volume1/fotos
//!
//! [web]
//! protocol = ftp
//! host = ftp.example.com
//! user = ana
//! auth = password       # o anonymous
//! plain_ftp = true      # permitir FTP sin cifrar si el servidor no admite FTPS
//! ca_file = ~/nas.pem   # FTPS con certificado propio
//! ```
//!
//! Además, los `Host` de `~/.ssh/config` (sin comodines) aparecen como conexiones SFTP.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::s3::connection::expand_home;

pub const FILE_NAME: &str = "servers";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Sftp,
    Ftp,
}

impl Protocol {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Sftp => 22,
            Self::Ftp => 21,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sftp => "SFTP",
            Self::Ftp => "FTP",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    /// SFTP: ssh-agent y las claves por defecto de `~/.ssh`. FTP: como `Password`.
    Auto,
    /// SFTP: una clave concreta (si está cifrada, su frase va al llavero).
    Key(PathBuf),
    /// Contraseña guardada en el llavero.
    Password,
    /// FTP anónimo.
    Anonymous,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub auth: Auth,
    /// Carpeta inicial. `None`: la del usuario en el servidor.
    pub path: Option<String>,
    /// FTP: permitir conexión sin cifrar si el servidor no admite FTPS.
    pub plain_ftp: bool,
    /// FTPS: certificado CA adicional en PEM (servidores con certificado propio, como un NAS).
    pub ca_file: Option<PathBuf>,
    /// Viene de `~/.ssh/config` (no del fichero de fex).
    pub from_ssh_config: bool,
}

impl Connection {
    pub fn new(name: &str, protocol: Protocol) -> Self {
        Self {
            name: name.to_owned(),
            protocol,
            host: String::new(),
            port: None,
            user: None,
            auth: if protocol == Protocol::Sftp { Auth::Auto } else { Auth::Password },
            path: None,
            plain_ftp: false,
            ca_file: None,
            from_ssh_config: false,
        }
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(self.protocol.default_port())
    }

    /// Usuario del servidor: el de la conexión o el local.
    pub fn user(&self) -> String {
        match (&self.user, &self.auth) {
            (Some(user), _) => user.clone(),
            (None, Auth::Anonymous) => "anonymous".into(),
            (None, _) => std::env::var("USER").unwrap_or_else(|_| "root".into()),
        }
    }

    /// ¿Hace falta pedir una contraseña antes de conectar?
    pub fn needs_password(&self) -> bool {
        match self.auth {
            Auth::Password => true,
            Auth::Auto => self.protocol == Protocol::Ftp,
            Auth::Key(_) | Auth::Anonymous => false,
        }
    }

    /// Clave del llavero para la contraseña de esta conexión.
    pub fn keychain_url(&self) -> String {
        let scheme = match self.protocol {
            Protocol::Sftp => "sftp",
            Protocol::Ftp => "ftp",
        };
        format!("{scheme}://{}@{}:{}", self.user(), self.host, self.port())
    }

    /// "ana@nas.local · SFTP" para la barra lateral.
    pub fn summary(&self) -> String {
        let insecure = if self.protocol == Protocol::Ftp && self.plain_ftp { " ⚠" } else { "" };
        format!("{}@{} · {}{insecure}", self.user(), self.host, self.protocol.label())
    }
}

/// Algo que hacer en el llavero del sistema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeychainAction {
    Write { url: String, user: String, secret: String },
    /// Llevar lo guardado de `from` a `to`: cambiaron el host, el usuario o el puerto.
    Move { from: String, to: String, user: String },
    Delete { url: String },
}

/// Qué hacer en el llavero al guardar un servidor (`old` es como estaba; `None` si es nuevo).
///
/// - Sin «Recordar», o con acceso anónimo: se borra lo que hubiera guardado.
/// - Con una contraseña escrita: se guarda en la entrada nueva (y se quita la vieja).
/// - Sin escribirla, si la entrada cambió de dirección: se mueve, para no dejarla huérfana.
pub fn keychain_plan(old: Option<&Connection>, new: &Connection, typed: Option<String>, remember: bool) -> Vec<KeychainAction> {
    let new_url = new.keychain_url();
    let old_url = old.map(Connection::keychain_url).filter(|url| *url != new_url);
    let mut actions = Vec::new();
    if !remember || new.auth == Auth::Anonymous {
        actions.push(KeychainAction::Delete { url: new_url });
        actions.extend(old_url.map(|url| KeychainAction::Delete { url }));
        return actions;
    }
    match typed {
        Some(secret) => {
            actions.push(KeychainAction::Write { url: new_url, user: new.user(), secret });
            actions.extend(old_url.map(|url| KeychainAction::Delete { url }));
        }
        None => actions.extend(old_url.map(|from| KeychainAction::Move { from, to: new_url, user: new.user() })),
    }
    actions
}

/// Lee el fichero de fex. Devuelve las conexiones válidas y un mensaje por error.
pub fn parse(text: &str) -> (Vec<Connection>, Vec<String>) {
    let mut out: Vec<Connection> = Vec::new();
    let mut errors = Vec::new();
    struct Raw {
        name: String,
        line: usize,
        fields: Vec<(String, String)>,
    }
    let mut sections: Vec<Raw> = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let number = number + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push(Raw { name: name.trim().to_owned(), line: number, fields: Vec::new() });
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            errors.push(format!("{number}: falta '='"));
            continue;
        };
        let Some(section) = sections.last_mut() else {
            errors.push(format!("{number}: clave fuera de una sección [nombre]"));
            continue;
        };
        let value = value.split(" #").next().unwrap_or(value).trim();
        section.fields.push((key.trim().to_owned(), value.to_owned()));
    }
    for section in sections {
        let get = |key: &str| {
            section.fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
        };
        let fail = |errors: &mut Vec<String>, message: String| errors.push(format!("{}: {message}", section.line));
        if section.name.is_empty() {
            fail(&mut errors, "conexión sin nombre".into());
            continue;
        }
        if out.iter().any(|c| c.name == section.name) {
            fail(&mut errors, format!("conexión repetida «{}»", section.name));
            continue;
        }
        if let Some((unknown, _)) = section.fields.iter().find(|(k, _)| !KEYS.contains(&k.as_str())) {
            fail(&mut errors, format!("clave desconocida «{unknown}» en «{}»", section.name));
            continue;
        }
        let protocol = match get("protocol").as_deref() {
            Some("sftp") | None => Protocol::Sftp,
            Some("ftp" | "ftps") => Protocol::Ftp,
            Some(other) => {
                fail(&mut errors, format!("protocolo no válido «{other}» (sftp o ftp)"));
                continue;
            }
        };
        let Some(host) = get("host") else {
            fail(&mut errors, format!("«{}» necesita host", section.name));
            continue;
        };
        let port = match get("port").map(|p| p.parse::<u16>()) {
            None => None,
            Some(Ok(port)) if port > 0 => Some(port),
            Some(_) => {
                fail(&mut errors, "puerto no válido".into());
                continue;
            }
        };
        let auth = match (get("auth").as_deref(), get("key")) {
            (Some("key"), Some(key)) | (None, Some(key)) => Auth::Key(expand_home(&key)),
            (Some("key"), None) => {
                fail(&mut errors, "auth = key necesita key = ruta".into());
                continue;
            }
            (Some("password"), _) => Auth::Password,
            (Some("anonymous"), _) => Auth::Anonymous,
            (Some("auto") | None, _) => if protocol == Protocol::Sftp { Auth::Auto } else { Auth::Password },
            (Some(other), _) => {
                fail(&mut errors, format!("auth no válido «{other}»"));
                continue;
            }
        };
        let plain_ftp = matches!(get("plain_ftp").as_deref(), Some("true" | "yes" | "1"));
        out.push(Connection {
            name: section.name,
            protocol,
            host,
            port,
            user: get("user"),
            auth,
            path: get("path"),
            plain_ftp,
            ca_file: get("ca_file").map(|path| expand_home(&path)),
            from_ssh_config: false,
        });
    }
    (out, errors)
}

const KEYS: &[&str] = &["protocol", "host", "port", "user", "auth", "key", "path", "plain_ftp", "ca_file"];

pub fn serialize(connections: &[Connection]) -> String {
    let mut out = String::from("# Servidores SFTP y FTP de fex. Las contraseñas van al llavero del sistema.\n");
    for c in connections.iter().filter(|c| !c.from_ssh_config) {
        out.push_str(&format!("\n[{}]\n", c.name));
        let mut field = |key: &str, value: &str| out.push_str(&format!("{key} = {value}\n"));
        field("protocol", if c.protocol == Protocol::Sftp { "sftp" } else { "ftp" });
        field("host", &c.host);
        if let Some(port) = c.port {
            field("port", &port.to_string());
        }
        if let Some(user) = &c.user {
            field("user", user);
        }
        match &c.auth {
            Auth::Auto => field("auth", "auto"),
            Auth::Key(path) => {
                field("auth", "key");
                field("key", &path.to_string_lossy());
            }
            Auth::Password => field("auth", "password"),
            Auth::Anonymous => field("auth", "anonymous"),
        }
        if let Some(path) = &c.path {
            field("path", path);
        }
        if c.plain_ftp {
            field("plain_ftp", "true");
        }
        if let Some(ca) = &c.ca_file {
            field("ca_file", &ca.to_string_lossy());
        }
    }
    out
}

/// `Host` concretos de un `~/.ssh/config` (sin `*` ni `?`), como conexiones SFTP.
pub fn parse_ssh_config(text: &str) -> Vec<Connection> {
    let mut out: Vec<Connection> = Vec::new();
    // Índices de los hosts del bloque `Host` actual (una línea puede declarar varios).
    let mut current: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c == '=' || c.is_whitespace()) {
            Some((key, value)) => (key.trim().to_ascii_lowercase(), value.trim().trim_start_matches('=').trim()),
            None => continue,
        };
        let value = value.trim_matches('"');
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) || out.iter().any(|c| c.name == alias) {
                        continue;
                    }
                    let mut connection = Connection::new(alias, Protocol::Sftp);
                    connection.host = alias.to_owned();
                    connection.from_ssh_config = true;
                    current.push(out.len());
                    out.push(connection);
                }
            }
            // Un bloque `Match` termina el `Host` anterior; no se interpreta.
            "match" => current.clear(),
            _ => {
                for &i in &current {
                    let connection = &mut out[i];
                    match key.as_str() {
                        "hostname" => connection.host = value.to_owned(),
                        "user" => connection.user = Some(value.to_owned()),
                        "port" => connection.port = value.parse().ok(),
                        // La primera gana, como en ssh.
                        "identityfile" if connection.auth == Auth::Auto => {
                            connection.auth = Auth::Key(expand_home(value));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

/// Conexiones de fex más las de `~/.ssh/config` que no tengan ya una con el mismo nombre.
pub fn load() -> io::Result<(Vec<Connection>, Vec<String>)> {
    let path = crate::config::file(FILE_NAME)?;
    let (mut connections, errors) = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (connections, errors) = parse(&text);
            (connections, errors.into_iter().map(|e| format!("{}:{e}", path.display())).collect())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Vec::new(), Vec::new()),
        Err(error) => return Err(error),
    };
    if let Some(home) = std::env::var_os("HOME")
        && let Ok(text) = std::fs::read_to_string(Path::new(&home).join(".ssh/config"))
    {
        for host in parse_ssh_config(&text) {
            if !connections.iter().any(|c| c.name == host.name) {
                connections.push(host);
            }
        }
    }
    Ok((connections, errors))
}

/// Guarda las conexiones de fex (las de `~/.ssh/config` no se tocan). Sin secretos, pero
/// con permisos 0600 igualmente: dice a qué servidores te conectas y con qué usuario.
pub fn save(connections: &[Connection]) -> io::Result<()> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let path = crate::config::file(FILE_NAME)?;
    let dir = path.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(dir)?;
    let mut pending = tempfile::Builder::new().prefix(".servers-").tempfile_in(dir)?;
    std::fs::set_permissions(pending.path(), std::fs::Permissions::from_mode(0o600))?;
    pending.write_all(serialize(connections).as_bytes())?;
    pending.as_file().sync_all()?;
    pending.persist(&path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_round_trips() {
        let (connections, errors) = parse(
            "[nas]\nprotocol = sftp\nhost = nas.local\nport = 2222\nuser = ana\nauth = key\nkey = /k/id\npath = /fotos\n\
             [web]\nprotocol = ftp\nhost = ftp.example.com\nauth = anonymous\nplain_ftp = true\nca_file = /ca.pem\n\
             [mal]\nprotocol = gopher\nhost = x\n\
             [sin host]\n",
        );
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(connections.len(), 2);
        let nas = &connections[0];
        assert_eq!((nas.port(), nas.user(), nas.auth.clone()), (2222, "ana".into(), Auth::Key("/k/id".into())));
        assert_eq!(nas.keychain_url(), "sftp://ana@nas.local:2222");
        let web = &connections[1];
        assert_eq!((web.protocol, web.port(), web.user()), (Protocol::Ftp, 21, "anonymous".into()));
        assert!(web.plain_ftp && !web.needs_password());
        let (again, errors) = parse(&serialize(&connections));
        assert!(errors.is_empty());
        assert_eq!(again, connections);
    }

    #[test]
    fn ssh_config_hosts_become_connections() {
        let hosts = parse_ssh_config(
            "Host *\n  ServerAliveInterval 30\n\
             Host nas backup\n  HostName 192.168.1.10\n  User ana\n  Port 2222\n  IdentityFile ~/.ssh/id_nas\n  IdentityFile ~/.ssh/other\n\
             Host web-?\n  User x\n\
             Host=git\n  HostName=github.com\n",
        );
        let names: Vec<_> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["nas", "backup", "git"]);
        assert_eq!(hosts[0].host, "192.168.1.10");
        assert_eq!(hosts[1].port(), 2222);
        assert!(matches!(&hosts[0].auth, Auth::Key(path) if path.ends_with(".ssh/id_nas")));
        assert_eq!(hosts[2].host, "github.com");
        assert!(hosts.iter().all(|h| h.from_ssh_config));
        // No se guardan en el fichero de fex.
        assert!(!serialize(&hosts).contains("[nas]"));
    }

    #[test]
    fn keychain_plan_moves_writes_and_forgets() {
        let mut old = Connection::new("nas", Protocol::Sftp);
        old.host = "nas.local".into();
        old.user = Some("ana".into());
        old.auth = Auth::Password;
        let old_url = old.keychain_url();

        // Nada cambia en la dirección y no se escribe contraseña: nada que hacer.
        assert_eq!(keychain_plan(Some(&old), &old, None, true), []);

        // Cambia el host: lo guardado se mueve a la entrada nueva.
        let mut moved = old.clone();
        moved.host = "nas.lan".into();
        assert_eq!(
            keychain_plan(Some(&old), &moved, None, true),
            [KeychainAction::Move { from: old_url.clone(), to: moved.keychain_url(), user: "ana".into() }]
        );

        // Con contraseña nueva: se escribe la nueva y se quita la vieja.
        assert_eq!(
            keychain_plan(Some(&old), &moved, Some("x".into()), true),
            [
                KeychainAction::Write { url: moved.keychain_url(), user: "ana".into(), secret: "x".into() },
                KeychainAction::Delete { url: old_url.clone() },
            ]
        );

        // Sin «Recordar»: se olvida todo, aunque se escriba una.
        assert_eq!(
            keychain_plan(Some(&old), &moved, Some("x".into()), false),
            [KeychainAction::Delete { url: moved.keychain_url() }, KeychainAction::Delete { url: old_url.clone() }]
        );

        // Anónimo: no hay nada que guardar.
        let mut anonymous = Connection::new("web", Protocol::Ftp);
        anonymous.host = "ftp.example.com".into();
        anonymous.auth = Auth::Anonymous;
        assert_eq!(keychain_plan(None, &anonymous, Some("x".into()), true), [KeychainAction::Delete { url: anonymous.keychain_url() }]);

        // Servidor nuevo con contraseña.
        assert_eq!(
            keychain_plan(None, &old, Some("s".into()), true),
            [KeychainAction::Write { url: old_url, user: "ana".into(), secret: "s".into() }]
        );
    }
}
