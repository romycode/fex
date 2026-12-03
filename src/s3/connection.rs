//! Conexiones S3 guardadas: con qué credenciales y contra qué servidor.
//!
//! Se guardan en el fichero `s3` del directorio de configuración (permisos 0600). La clave
//! secreta y el token de sesión van al llavero del sistema (entrada `fex-s3://<nombre>`); en el
//! fichero solo queda `access_key`, que identifica la clave pero no da acceso. Si el llavero no
//! está disponible, el secreto se queda en el fichero, como en versiones anteriores. Formato:
//!
//! ```text
//! [AWS]
//! # credenciales del sistema (~/.aws, variables de entorno)
//! profile = default
//!
//! [Emulador]
//! endpoint = https://127.0.0.1:9297
//! region = us-east-1
//! access_key = AKIA...
//! path_style = true
//! ca_file = ~/.aws/emulator/9297/ca.pem
//! ```
//!
//! Con `access_key` se usan esas claves (el secreto, del llavero; o `secret_key` en el fichero si
//! no hay llavero); si no, las del sistema (con `profile` opcional).

use std::{
    io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "s3";
/// Conexión por defecto cuando no hay fichero: credenciales del sistema, perfil por defecto.
pub const DEFAULT_NAME: &str = "AWS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Credentials {
    /// Cadena estándar de AWS: variables de entorno, `~/.aws/credentials`, SSO, IMDS…
    System { profile: Option<String> },
    /// Claves escritas por el usuario. `secret_key` vacío: aún no se ha leído del llavero (o
    /// no estaba).
    Keys { access_key: String, secret_key: String, session_token: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub credentials: Credentials,
    /// Servidor propio (emulador, MinIO, R2…). `None` = AWS.
    pub endpoint: Option<String>,
    pub region: Option<String>,
    /// `https://host/bucket/clave` en vez de `https://bucket.host/clave`. Necesario en casi
    /// todos los servidores compatibles y cuando el endpoint es una IP.
    pub path_style: bool,
    /// Certificado CA adicional en PEM (servidores con certificado propio).
    pub ca_file: Option<PathBuf>,
}

impl Connection {
    pub fn system(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            credentials: Credentials::System { profile: None },
            endpoint: None,
            region: None,
            path_style: false,
            ca_file: None,
        }
    }

    /// Descripción corta para la barra lateral y la paleta.
    pub fn summary(&self) -> String {
        let who = match &self.credentials {
            Credentials::System { profile: Some(profile) } => profile.clone(),
            Credentials::System { profile: None } => "default".into(),
            Credentials::Keys { access_key, .. } => {
                let visible: String = access_key.chars().take(4).collect();
                format!("{visible}…")
            }
        };
        match &self.endpoint {
            Some(endpoint) => format!("{who} · {endpoint}"),
            None => who,
        }
    }
}

/// Usuario de las entradas S3 del llavero. Siempre el mismo: el llavero (Secret Service) solo
/// sustituye una entrada si coinciden la URL *y* el usuario; con la access key como usuario,
/// cambiarla dejaría dos entradas para la misma conexión, y leer o borrar tocaría una al azar.
/// La access key ya está en el fichero.
pub const KEYCHAIN_USER: &str = "fex";

/// Entrada del llavero con el secreto de la conexión `name`.
pub fn keychain_url(name: &str) -> String {
    format!("fex-s3://{name}")
}

/// Lo que se guarda en el llavero: la clave secreta y, si hay, el token de sesión (en otra línea;
/// ninguno de los dos lleva saltos de línea).
pub fn keychain_secret(secret_key: &str, session_token: Option<&str>) -> String {
    match session_token {
        Some(token) => format!("{secret_key}\n{token}"),
        None => secret_key.to_owned(),
    }
}

pub fn parse_keychain_secret(bytes: &[u8]) -> Option<(String, Option<String>)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (secret, token) = match text.split_once('\n') {
        Some((secret, token)) => (secret, Some(token.to_owned()).filter(|t| !t.is_empty())),
        None => (text, None),
    };
    (!secret.is_empty()).then(|| (secret.to_owned(), token))
}

/// Entradas del llavero que sobran al pasar de `old` a `new`: conexiones con claves que se
/// borraron, se renombraron o pasaron a las credenciales del sistema.
pub fn stale_keychain_urls(old: &[Connection], new: &[Connection]) -> Vec<String> {
    let has_keys = |list: &[Connection], name: &str| {
        list.iter().any(|c| c.name == name && matches!(c.credentials, Credentials::Keys { .. }))
    };
    old.iter()
        .filter(|c| matches!(c.credentials, Credentials::Keys { .. }) && !has_keys(new, &c.name))
        .map(|c| keychain_url(&c.name))
        .collect()
}

/// `~/x` → `$HOME/x`.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Lee el fichero. Devuelve las conexiones válidas y un mensaje por error (con nº de línea).
pub fn parse(text: &str) -> (Vec<Connection>, Vec<String>) {
    let mut out: Vec<Connection> = Vec::new();
    let mut errors = Vec::new();
    // Valores en bruto de la sección actual.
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
        // Sin comentarios al final de línea: un secreto puede contener '#'.
        let value = value.trim();
        section.fields.push((key.trim().to_owned(), value.to_owned()));
    }
    for section in sections {
        let get = |key: &str| {
            section.fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
        };
        if section.name.is_empty() {
            errors.push(format!("{}: conexión sin nombre", section.line));
            continue;
        }
        if out.iter().any(|c| c.name == section.name) {
            errors.push(format!("{}: conexión repetida «{}»", section.line, section.name));
            continue;
        }
        if let Some((unknown, _)) = section.fields.iter().find(|(k, _)| !KEYS.contains(&k.as_str())) {
            errors.push(format!("{}: clave desconocida «{unknown}» en «{}»", section.line, section.name));
            continue;
        }
        let credentials = match (get("access_key"), get("secret_key")) {
            (Some(access_key), Some(secret_key)) => {
                Credentials::Keys { access_key, secret_key, session_token: get("session_token") }
            }
            // El secreto está en el llavero: se lee después, desde la app.
            (Some(access_key), None) => Credentials::Keys { access_key, secret_key: String::new(), session_token: None },
            (None, None) => Credentials::System { profile: get("profile") },
            _ => {
                errors.push(format!("{}: «{}» necesita access_key y secret_key", section.line, section.name));
                continue;
            }
        };
        let path_style = match get("path_style").as_deref() {
            None => false,
            Some("true" | "yes" | "1") => true,
            Some("false" | "no" | "0") => false,
            Some(other) => {
                errors.push(format!("{}: path_style no válido «{other}»", section.line));
                continue;
            }
        };
        let endpoint = get("endpoint");
        if let Some(endpoint) = &endpoint
            && !(endpoint.starts_with("http://") || endpoint.starts_with("https://"))
        {
            errors.push(format!("{}: el endpoint debe empezar por http:// o https://", section.line));
            continue;
        }
        out.push(Connection {
            name: section.name,
            credentials,
            endpoint,
            region: get("region"),
            path_style,
            ca_file: get("ca_file").map(|p| expand_home(&p)),
        });
    }
    (out, errors)
}

const KEYS: &[&str] =
    &["profile", "access_key", "secret_key", "session_token", "endpoint", "region", "path_style", "ca_file"];

/// El fichero de conexiones. Los secretos solo se escriben para las conexiones de `inline`
/// (las que no se pudieron guardar en el llavero).
pub fn serialize(connections: &[Connection], inline: &[String]) -> String {
    let mut out = String::from("# Conexiones S3 de fex. Ver el README para el formato.\n");
    for c in connections {
        out.push_str(&format!("\n[{}]\n", c.name));
        let mut field = |key: &str, value: &str| out.push_str(&format!("{key} = {value}\n"));
        match &c.credentials {
            Credentials::System { profile } => {
                if let Some(profile) = profile {
                    field("profile", profile);
                }
            }
            Credentials::Keys { access_key, secret_key, session_token } => {
                field("access_key", access_key);
                if inline.contains(&c.name) && !secret_key.is_empty() {
                    field("secret_key", secret_key);
                    if let Some(token) = session_token {
                        field("session_token", token);
                    }
                }
            }
        }
        if let Some(endpoint) = &c.endpoint {
            field("endpoint", endpoint);
        }
        if let Some(region) = &c.region {
            field("region", region);
        }
        if c.path_style {
            field("path_style", "true");
        }
        if let Some(ca) = &c.ca_file {
            field("ca_file", &ca.to_string_lossy());
        }
    }
    out
}

/// Conexiones guardadas. Sin fichero, una conexión con las credenciales del sistema.
pub fn load() -> io::Result<(Vec<Connection>, Vec<String>)> {
    let path = crate::config::file(FILE_NAME)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (connections, errors) = parse(&text);
            let errors = errors.into_iter().map(|e| format!("{}:{e}", path.display())).collect();
            Ok((connections, errors))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((vec![Connection::system(DEFAULT_NAME)], Vec::new())),
        Err(error) => Err(error),
    }
}

/// Guarda de forma atómica y con permisos 0600 (puede llevar secretos, ver [`serialize`]).
pub fn save(connections: &[Connection], inline: &[String]) -> io::Result<()> {
    write_private(&crate::config::file(FILE_NAME)?, &serialize(connections, inline))
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let dir = path.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(dir)?;
    let mut pending = tempfile::Builder::new().prefix(".s3-").tempfile_in(dir)?;
    // tempfile ya crea con 0600; se fija por si el umask o la plataforma difieren.
    std::fs::set_permissions(pending.path(), std::fs::Permissions::from_mode(0o600))?;
    pending.write_all(text.as_bytes())?;
    pending.as_file().sync_all()?;
    pending.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_system_keys_and_custom_endpoints() {
        let (connections, errors) = parse(
            "# comentario\n\
             [AWS]\n\
             profile = prod\n\
             \n\
             [Emulador]\n\
             endpoint = https://127.0.0.1:9297\n\
             region = us-east-1\n\
             access_key = AKIATEST\n\
             secret_key = s3cr#t\n\
             path_style = true\n\
             ca_file = /tmp/ca.pem\n",
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(connections.len(), 2);
        assert_eq!(connections[0].credentials, Credentials::System { profile: Some("prod".into()) });
        let emulator = &connections[1];
        assert_eq!(
            emulator.credentials,
            Credentials::Keys { access_key: "AKIATEST".into(), secret_key: "s3cr#t".into(), session_token: None }
        );
        assert_eq!(emulator.endpoint.as_deref(), Some("https://127.0.0.1:9297"));
        assert!(emulator.path_style);
        assert_eq!(emulator.ca_file.as_deref(), Some(Path::new("/tmp/ca.pem")));
        assert_eq!(emulator.summary(), "AKIA… · https://127.0.0.1:9297");
    }

    #[test]
    fn reports_bad_sections_and_keeps_the_good_ones() {
        let (connections, errors) = parse(
            "huérfana = 1\n\
             [Sin clave]\nsecret_key = S\n\
             [Mal host]\nendpoint = 127.0.0.1\n\
             [Rara]\nfoo = bar\n\
             [Bien]\n\
             [Bien]\n",
        );
        assert_eq!(connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Bien"]);
        assert_eq!(errors.len(), 5, "{errors:?}");
    }

    #[test]
    fn serialize_round_trips() {
        let connections = vec![
            Connection::system("AWS"),
            Connection {
                name: "MinIO local".into(),
                credentials: Credentials::Keys {
                    access_key: "minio".into(),
                    secret_key: "a=b # c".into(),
                    session_token: Some("tok".into()),
                },
                endpoint: Some("http://127.0.0.1:9000".into()),
                region: Some("eu-west-1".into()),
                path_style: true,
                ca_file: Some("/etc/ca.pem".into()),
            },
        ];
        // Sin llavero (el secreto queda en el fichero): ida y vuelta exacta.
        let (parsed, errors) = parse(&serialize(&connections, &["MinIO local".into()]));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(parsed, connections);
    }

    #[test]
    fn secrets_go_to_the_keychain_not_the_file() {
        let keys = Connection {
            name: "MinIO".into(),
            credentials: Credentials::Keys { access_key: "AKIA".into(), secret_key: "s3cr#t".into(), session_token: Some("tok".into()) },
            ..Connection::system("x")
        };
        let text = serialize(std::slice::from_ref(&keys), &[]);
        assert!(text.contains("access_key = AKIA"), "{text}");
        assert!(!text.contains("s3cr#t") && !text.contains("tok") && !text.contains("secret_key"), "{text}");
        // Al leerlo, la conexión tiene claves pero el secreto está por leer del llavero.
        let (parsed, errors) = parse(&text);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(parsed[0].credentials, Credentials::Keys { access_key: "AKIA".into(), secret_key: String::new(), session_token: None });

        // Lo que va al llavero, ida y vuelta.
        let stored = keychain_secret("s3cr#t", Some("tok"));
        assert_eq!(parse_keychain_secret(stored.as_bytes()), Some(("s3cr#t".into(), Some("tok".into()))));
        assert_eq!(parse_keychain_secret(b"solo"), Some(("solo".into(), None)));
        assert_eq!(parse_keychain_secret(b""), None);
        assert_eq!(keychain_url("MinIO"), "fex-s3://MinIO");
    }

    #[test]
    fn stale_keychain_entries_are_found() {
        let keys = |name: &str| Connection {
            name: name.into(),
            credentials: Credentials::Keys { access_key: "A".into(), secret_key: "S".into(), session_token: None },
            ..Connection::system(name)
        };
        let old = vec![keys("Borrada"), keys("Vieja"), keys("Igual"), keys("A sistema"), Connection::system("AWS")];
        let new = vec![keys("Nueva"), keys("Igual"), Connection::system("A sistema"), Connection::system("AWS")];
        assert_eq!(stale_keychain_urls(&old, &new), ["fex-s3://Borrada", "fex-s3://Vieja", "fex-s3://A sistema"]);
    }

    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s3");
        write_private(&path, "[x]\n").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
