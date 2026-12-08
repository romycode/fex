//! Telemetría local: eventos en un fichero JSONL que nunca sale de la máquina.
//!
//! Sirve para depurar el uso diario: qué comandos se usan y cuánto bloquean el hilo de UI,
//! cuánto tardan los listados y los trabajos, qué errores ve el usuario, bloqueos de la UI y
//! panics. No hay red: solo se escribe en [`path`]. Leerlo o compartirlo es decisión del usuario.
//!
//! - Linux: `$XDG_STATE_HOME/fex/telemetry.jsonl` o `~/.local/state/fex/telemetry.jsonl`.
//! - macOS: `~/Library/Logs/fex/telemetry.jsonl`.
//! - Se desactiva con `FEX_TELEMETRY=0` o `telemetry = false` en `prefs`.
//! - Pasados [`MAX_BYTES`], el fichero pasa a `telemetry.old.jsonl` (se pisa el anterior).
//!
//! Una línea por evento: `{"ts":<unix ms>,"pid":…,"ev":"…",…}`. Las rutas bajo la carpeta
//! personal se escriben como `~/…`; los nombres de archivos y carpetas sí aparecen.
//!
//! La escritura va a un hilo propio: el hilo de UI solo encola una línea.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};

pub const FILE_NAME: &str = "telemetry.jsonl";
const OLD_NAME: &str = "telemetry.old.jsonl";
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

static SENDER: OnceLock<mpsc::Sender<String>> = OnceLock::new();
/// El fichero abierto. Lo comparten el hilo escritor y el gancho de panic, que escribe directo.
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
/// Último comando ejecutado: da contexto a un bloqueo de UI o a un panic.
static LAST_COMMAND: Mutex<&'static str> = Mutex::new("");

/// Directorio donde vive el fichero.
pub fn dir() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| io::Error::other("sin HOME"))?;
    if cfg!(target_os = "macos") {
        return Ok(home.join("Library/Logs/fex"));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/state"));
    Ok(base.join("fex"))
}

pub fn path() -> io::Result<PathBuf> {
    Ok(dir()?.join(FILE_NAME))
}

/// ¿La desactivó el usuario? `FEX_TELEMETRY=0|off|false|no` manda sobre las preferencias.
pub fn enabled(env: Option<&str>, pref: Option<bool>) -> bool {
    match env.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("0" | "off" | "false" | "no") => false,
        Some("1" | "on" | "true" | "yes") => true,
        _ => pref.unwrap_or(true),
    }
}

/// Empieza a registrar: instala el gancho de panic y abre el fichero en un hilo propio.
/// Llamarlo una sola vez, al arrancar.
pub fn init() {
    let Ok(dir) = dir() else { return };
    let (tx, rx) = mpsc::channel::<String>();
    if SENDER.set(tx).is_err() {
        return;
    }
    install_panic_hook();
    let spawned = std::thread::Builder::new().name("fex-telemetry".into()).spawn(move || {
        match Sink::open(&dir) {
            Ok(sink) => *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink),
            Err(error) => {
                eprintln!("[fex] telemetría desactivada: {error}");
                return;
            }
        }
        for line in rx {
            if let Some(sink) = SINK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                sink.write(&line);
            }
        }
    });
    if spawned.is_err() {
        eprintln!("[fex] telemetría desactivada: no se pudo crear su hilo");
    }
}

/// Registra un evento. Sin [`init`] (tests, telemetría desactivada) no hace nada.
pub fn event(name: &str, fields: Value) {
    let Some(tx) = SENDER.get() else { return };
    let _ = tx.send(line(name, fields, now_ms()));
}

/// Como [`event`], pero escribe ya, sin pasar por el hilo escritor: para el cierre, cuando el
/// proceso puede acabar antes de que ese hilo despierte.
pub fn event_now(name: &str, fields: Value) {
    if !is_active() {
        return;
    }
    if let Some(sink) = SINK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        sink.write(&line(name, fields, now_ms()));
    }
}

pub fn set_last_command(id: &'static str) {
    *LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner()) = id;
}

pub fn last_command() -> &'static str {
    *LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn is_active() -> bool {
    SENDER.get().is_some()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Milisegundos con un decimal: suficiente y más legible.
pub fn ms(duration: std::time::Duration) -> f64 {
    (duration.as_secs_f64() * 1e4).round() / 10.
}

/// Una línea JSON con los campos comunes delante.
fn line(name: &str, fields: Value, ts: u64) -> String {
    let mut map = Map::new();
    map.insert("ts".into(), ts.into());
    map.insert("pid".into(), std::process::id().into());
    map.insert("ev".into(), name.into());
    if let Value::Object(fields) = fields {
        map.extend(fields);
    }
    let mut text = Value::Object(map).to_string();
    text.push('\n');
    text
}

/// Cambia la carpeta personal por `~` en un texto (mensajes de error, rutas).
pub fn scrub(text: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) => scrub_home(text, &home),
        Err(_) => text.to_owned(),
    }
}

fn scrub_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return text.to_owned();
    }
    text.replace(home, "~")
}

/// Datos de la sesión: versión, sistema y escritorio.
pub fn session_start() {
    let env = |name: &str| std::env::var(name).ok();
    event(
        "session_start",
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "session_type": env("XDG_SESSION_TYPE"),
            "desktop": env("XDG_CURRENT_DESKTOP"),
            "debug": cfg!(debug_assertions),
        }),
    );
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let fields = json!({
            "msg": scrub(&message),
            "at": info.location().map(|l| format!("{}:{}", l.file(), l.line())),
            "thread": std::thread::current().name().map(str::to_owned),
            "last_command": last_command(),
        });
        // Directo, sin el hilo escritor: en release un panic aborta el proceso justo después.
        // `try_lock`: si el panic ocurrió escribiendo, no hay que bloquearse esperándose a sí mismo.
        if let Ok(mut guard) = SINK.try_lock()
            && let Some(sink) = guard.as_mut()
        {
            sink.write(&line("panic", fields, now_ms()));
        }
        previous(info);
    }));
}

/// El fichero de eventos, con su tamaño para rotarlo.
struct Sink {
    dir: PathBuf,
    file: File,
    written: u64,
}

impl Sink {
    fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(FILE_NAME);
        let written = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if written >= MAX_BYTES {
            std::fs::rename(&path, dir.join(OLD_NAME))?;
        }
        Self::create(dir)
    }

    fn create(dir: &Path) -> io::Result<Self> {
        let path = dir.join(FILE_NAME);
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self { dir: dir.to_path_buf(), file, written })
    }

    /// Escribe una línea entera de una vez (con `O_APPEND`, dos procesos no se mezclan) y rota
    /// al pasar del límite. Los errores se ignoran: la telemetría nunca debe molestar.
    fn write(&mut self, line: &str) {
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.written += line.len() as u64;
        }
        if self.written >= MAX_BYTES
            && std::fs::rename(self.dir.join(FILE_NAME), self.dir.join(OLD_NAME)).is_ok()
            && let Ok(fresh) = Self::create(&self.dir)
        {
            *self = fresh;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_json_with_common_fields_first() {
        let text = line("job_end", json!({"job": "copy", "ms": 12.5}), 42);
        assert!(text.ends_with('\n'));
        assert!(text.starts_with(r#"{"ts":42,"pid":"#), "{text}");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["ev"], "job_end");
        assert_eq!(value["job"], "copy");
        assert_eq!(value["ms"], 12.5);
    }

    #[test]
    fn home_becomes_tilde() {
        assert_eq!(scrub_home("/home/ana/Docs/x: denied", "/home/ana"), "~/Docs/x: denied");
        assert_eq!(scrub_home("/home/ana/", "/home/ana/"), "~/");
        assert_eq!(scrub_home("/tmp/x", ""), "/tmp/x");
    }

    #[test]
    fn environment_overrides_preference() {
        assert!(enabled(None, None));
        assert!(!enabled(None, Some(false)));
        assert!(!enabled(Some("0"), Some(true)));
        assert!(!enabled(Some("OFF"), None));
        assert!(enabled(Some("1"), Some(false)));
        assert!(!enabled(Some(""), Some(false)), "vacío = no dice nada");
    }

    #[test]
    fn rotates_past_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = Sink::open(dir.path()).unwrap();
        sink.written = MAX_BYTES - 3;
        sink.write("{\"a\":1}\n");
        assert!(dir.path().join(OLD_NAME).exists());
        assert_eq!(sink.written, 0);
        sink.write("{\"b\":2}\n");
        assert_eq!(std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(), "{\"b\":2}\n");
        assert_eq!(std::fs::read_to_string(dir.path().join(OLD_NAME)).unwrap(), "{\"a\":1}\n");
    }

    #[test]
    fn an_oversized_file_is_rotated_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let big = std::fs::File::create(dir.path().join(FILE_NAME)).unwrap();
        big.set_len(MAX_BYTES).unwrap();
        let sink = Sink::open(dir.path()).unwrap();
        assert_eq!(sink.written, 0);
        assert_eq!(std::fs::metadata(dir.path().join(OLD_NAME)).unwrap().len(), MAX_BYTES);
    }
}
