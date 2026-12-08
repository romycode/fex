//! fex — explorador de archivos con GPUI.
//!
//! Reglas para llegar al primer frame rápido:
//! - La ventana se abre y pinta ANTES de leer el directorio.
//! - El listado usa solo `getdents` (d_type vía `file_type()`), sin `stat`.
//! - Tamaños y fechas se rellenan después, en segundo plano.
//! - El watcher se crea tras el primer listado.
//! - Nada de gvfs, temas de iconos ni miniaturas.
//!
//! Arquitectura: ver `ARCHITECTURE.md`. La aplicación vive en [`app`]; el resto de módulos
//! son dominio puro (sin GPUI) y se testean por separado.

mod app;
mod archive;
mod backend;
mod batch_rename;
mod config;
mod find;
mod fs;
mod history;
mod i18n;
mod icons;
mod integration;
mod input;
mod keymap;
mod launch;
mod network;
#[cfg(target_os = "macos")]
mod macos;
mod ops;
mod prefs;
mod properties;
mod s3;
mod remote;
mod safe_fs;
mod scope;
mod search;
mod sidebar;
mod telemetry;
mod theme;
mod thumbnail;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod trash_view;
mod undo;
mod watch;

#[cfg(all(test, feature = "ui-tests", target_os = "linux"))]
mod ui_tests;

use std::{
    ffi::OsString,
    path::PathBuf,
    sync::OnceLock,
    time::Instant,
};

use gpui::App;
use gpui_platform::application;

use i18n::Lang;
use icons::Assets;
use theme::Mode;

static T0: OnceLock<Instant> = OnceLock::new();
static WINDOW_MS: OnceLock<f64> = OnceLock::new();

fn round1(ms: f64) -> f64 {
    (ms * 10.).round() / 10.
}

/// Detecta bloqueos del hilo de UI: un temporizador que debería despertar cada
/// `TICK` y llega tarde es que algo ocupó el hilo (I/O, un render caro...). Se apunta con el
/// último comando ejecutado. Más de 30 s de retraso es una suspensión del equipo: se ignora.
fn watch_ui_stalls(cx: &mut App) {
    use std::time::Duration;
    const TICK: Duration = Duration::from_millis(250);
    const REPORT: Duration = Duration::from_millis(150);
    cx.spawn(async move |cx| {
        loop {
            let start = Instant::now();
            cx.background_executor().timer(TICK).await;
            let late = start.elapsed().saturating_sub(TICK);
            if late > REPORT && late < Duration::from_secs(30) {
                telemetry::event(
                    "ui_stall",
                    serde_json::json!({ "ms": telemetry::ms(late), "last_command": telemetry::last_command() }),
                );
            }
        }
    })
    .detach();
}

fn since_start_ms() -> f64 {
    T0.get().map(|t| t.elapsed()).unwrap_or_default().as_secs_f64() * 1e3
}

fn start_dir(arg: Option<OsString>) -> PathBuf {
    arg.map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `fex --bench DIR`: mide listado + stat sin GUI.
fn bench(dir: PathBuf) {
    for show_hidden in [false, true] {
        let t = Instant::now();
        let entries = fs::list_dir(&dir, show_hidden).expect("no se pudo leer el directorio");
        let list = t.elapsed();
        let t = Instant::now();
        let _ = fs::stat_all(&dir, entries.iter().map(|e| e.name.clone()).collect());
        let stat = t.elapsed();
        println!(
            "hidden={show_hidden:<5} entradas={:<7} listado={:>7.2} ms  stat={:>7.2} ms",
            entries.len(),
            list.as_secs_f64() * 1e3,
            stat.as_secs_f64() * 1e3
        );
    }
}

fn main() {
    T0.set(Instant::now()).ok();

    let mut exit_after_first_frame = std::env::var_os("FEX_EXIT_AFTER_FIRST_FRAME").is_some();
    let mut forced_mode = None;
    let mut forced_lang = None;
    let mut dir_arg = None;
    let mut bench_mode = false;
    for a in std::env::args_os().skip(1) {
        match a.to_str().unwrap_or("") {
            "--bench" => bench_mode = true,
            "--bench-search" => {
                // fex --bench-search DIR CONSULTA…
                let mut rest = std::env::args_os().skip_while(|arg| arg != "--bench-search").skip(1);
                let dir = rest.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                let queries: Vec<String> = rest.map(|arg| arg.to_string_lossy().into_owned()).collect();
                search::bench(&dir, &queries);
                return;
            }
            "--list-commands" => {
                // Plantilla del fichero `keymap`: todos los comandos con sus atajos por defecto.
                if let Ok(path) = config::file(app::bindings::FILE_NAME) {
                    println!("# {}", path.display());
                }
                print!("{}", app::bindings::template(Lang::detect()));
                return;
            }
            "--telemetry-path" => {
                // Dónde se guarda la telemetría local (ver `telemetry.rs`).
                match telemetry::path() {
                    Ok(path) => println!("{}", path.display()),
                    Err(error) => eprintln!("{error}"),
                }
                return;
            }
            "--exit-after-first-frame" => exit_after_first_frame = true,
            "--light" => forced_mode = Some(Mode::Light),
            "--dark" => forced_mode = Some(Mode::Dark),
            value if value.starts_with("--lang=") => forced_lang = Lang::parse(&value[7..]),
            _ => dir_arg = Some(a),
        }
    }
    // Una carpeta, un fichero (se abre su carpeta con él seleccionado) o una URI file://.
    let target = match dir_arg {
        Some(arg) => integration::target(&arg),
        None => integration::Target::Folder(start_dir(None)),
    };
    let (dir, select) = match target {
        integration::Target::Folder(dir) => (dir, None),
        integration::Target::Item { dir, name } => (dir, Some(name)),
    };
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);

    if bench_mode {
        bench(dir);
        return;
    }

    let env = std::env::var("FEX_TELEMETRY").ok();
    if !exit_after_first_frame && telemetry::enabled(env.as_deref(), prefs::load().telemetry) {
        telemetry::init();
        telemetry::session_start();
    }

    application().with_assets(Assets).run(move |cx: &mut App| {
        eprintln!("[fex] app lista: {:.1} ms", since_start_ms());
        let app_ready = since_start_ms();
        let select_dir = dir.clone();
        let window = app::tabs::open_window(cx, dir, None, move |explorer, cx| {
            eprintln!("[fex] ventana creada: {:.1} ms", since_start_ms());
            WINDOW_MS.set(since_start_ms()).ok();
            if let Some(name) = select {
                explorer.navigate(select_dir, Some(name), cx);
            }
            if let Some(m) = forced_mode {
                explorer.mode = m;
            }
            if let Some(l) = forced_lang {
                explorer.lang = l;
            }
        })
        .expect("no se pudo abrir la ventana");
        window
            .update(cx, |_, window, _| {
                window.on_next_frame(move |_window, cx| {
                    let first_frame = since_start_ms();
                    eprintln!("[fex] primer frame: {:.1} ms", first_frame);
                    telemetry::event(
                        "startup",
                        serde_json::json!({
                            "app_ready_ms": round1(app_ready),
                            "window_ms": WINDOW_MS.get().copied().map(round1),
                            "first_frame_ms": round1(first_frame),
                        }),
                    );
                    if exit_after_first_frame {
                        cx.quit();
                    }
                });
            })
            .ok();
        #[cfg(target_os = "linux")]
        app::file_manager1::serve(cx);
        if telemetry::is_active() {
            watch_ui_stalls(cx);
            cx.on_app_quit(|_| async { telemetry::event_now("session_end", serde_json::json!({})) }).detach();
        }
        cx.activate(true);
    });
}
