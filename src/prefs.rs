//! Preferencias que se recuerdan entre sesiones: ocultos, orden, tema, idioma y ventana.
//!
//! Fichero `prefs` del directorio de configuración, `clave = valor`. Lo que falte o no se
//! entienda se queda en su valor por defecto: un fichero roto nunca impide arrancar.
//!
//! ```text
//! hidden = true
//! sort = size
//! descending = true
//! theme = dark          # auto, light o dark
//! lang = ca             # solo si se eligió a mano; si no, se detecta del sistema
//! window = 1200x800
//! maximized = false
//! home_only = false     # salir de la carpeta personal (por defecto, no)
//! telemetry = true      # eventos en un fichero local (ver `crate::telemetry`)
//! ```

use std::io;

use crate::{fs::SortColumn, i18n::Lang, theme::Mode};

pub const FILE_NAME: &str = "prefs";

/// Lo más pequeño que se restaura: una ventana guardada diminuta no se debe quedar así.
const MIN_WINDOW: (f32, f32) = (480., 320.);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Prefs {
    pub show_hidden: Option<bool>,
    pub sort: Option<SortColumn>,
    pub descending: Option<bool>,
    pub theme: Option<Mode>,
    pub lang: Option<Lang>,
    /// Ancho y alto de la ventana (sin maximizar).
    pub window: Option<(f32, f32)>,
    pub maximized: Option<bool>,
    /// Vista de iconos en vez de lista.
    pub grid: Option<bool>,
    /// Navegar solo por la carpeta personal y lo montado por el usuario (ver [`crate::scope`]).
    pub home_only: Option<bool>,
    /// Telemetría local (ver [`crate::telemetry`]). Sin valor: activada.
    pub telemetry: Option<bool>,
}

fn sort_name(column: SortColumn) -> &'static str {
    match column {
        SortColumn::Name => "name",
        SortColumn::Size => "size",
        SortColumn::Modified => "modified",
    }
}

fn theme_name(mode: Mode) -> &'static str {
    match mode {
        Mode::System => "auto",
        Mode::Light => "light",
        Mode::Dark => "dark",
    }
}

fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" | "yes" | "1" => Some(true),
        "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

impl Prefs {
    pub fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "hidden" => prefs.show_hidden = boolean(value),
                "sort" => {
                    prefs.sort = match value {
                        "name" => Some(SortColumn::Name),
                        "size" => Some(SortColumn::Size),
                        "modified" => Some(SortColumn::Modified),
                        _ => None,
                    }
                }
                "descending" => prefs.descending = boolean(value),
                "theme" => {
                    prefs.theme = match value {
                        "auto" => Some(Mode::System),
                        "light" => Some(Mode::Light),
                        "dark" => Some(Mode::Dark),
                        _ => None,
                    }
                }
                "lang" => prefs.lang = Lang::parse(value),
                "window" => {
                    prefs.window = value.split_once('x').and_then(|(w, h)| {
                        let (w, h) = (w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?);
                        (w.is_finite() && h.is_finite()).then(|| (w.max(MIN_WINDOW.0), h.max(MIN_WINDOW.1)))
                    })
                }
                "maximized" => prefs.maximized = boolean(value),
                "grid" => prefs.grid = boolean(value),
                "home_only" => prefs.home_only = boolean(value),
                "telemetry" => prefs.telemetry = boolean(value),
                _ => {}
            }
        }
        prefs
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("# Preferencias de fex. Se reescribe solo al cambiarlas en la app.\n");
        let mut field = |key: &str, value: String| out.push_str(&format!("{key} = {value}\n"));
        if let Some(hidden) = self.show_hidden {
            field("hidden", hidden.to_string());
        }
        if let Some(sort) = self.sort {
            field("sort", sort_name(sort).into());
        }
        if let Some(descending) = self.descending {
            field("descending", descending.to_string());
        }
        if let Some(theme) = self.theme {
            field("theme", theme_name(theme).into());
        }
        if let Some(lang) = self.lang {
            field("lang", lang.code().to_lowercase());
        }
        if let Some((width, height)) = self.window {
            field("window", format!("{}x{}", width.round(), height.round()));
        }
        if let Some(maximized) = self.maximized {
            field("maximized", maximized.to_string());
        }
        if let Some(grid) = self.grid {
            field("grid", grid.to_string());
        }
        if let Some(home_only) = self.home_only {
            field("home_only", home_only.to_string());
        }
        if let Some(telemetry) = self.telemetry {
            field("telemetry", telemetry.to_string());
        }
        out
    }
}

/// Lee las preferencias. Sin fichero o ilegible: todo por defecto.
pub fn load() -> Prefs {
    #[cfg(test)]
    if !crate::config::has_test_dir() {
        return Prefs::default();
    }
    crate::config::file(FILE_NAME)
        .and_then(std::fs::read_to_string)
        .map(|text| Prefs::parse(&text))
        .unwrap_or_default()
}

static LAST: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// Escribe de forma atómica (un temporal y un renombrado): nunca queda medio fichero.
///
/// `order` crece con cada cambio. Los guardados corren en background y pueden acabar
/// desordenados: uno anterior al último ya escrito se descarta en vez de pisarlo.
pub fn save(prefs: &Prefs, order: u64) -> io::Result<()> {
    use std::io::Write;
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if order < *last {
        return Ok(());
    }
    *last = order;
    let path = crate::config::file(FILE_NAME)?;
    let dir = path.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(dir)?;
    let mut pending = tempfile::Builder::new().prefix(".prefs-").tempfile_in(dir)?;
    pending.write_all(prefs.serialize().as_bytes())?;
    pending.persist(&path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_tolerates_junk() {
        let prefs = Prefs {
            show_hidden: Some(true),
            sort: Some(SortColumn::Size),
            descending: Some(true),
            theme: Some(Mode::Dark),
            lang: Some(Lang::Ca),
            window: Some((1200., 800.)),
            maximized: Some(false),
            grid: Some(true),
            home_only: Some(false),
            telemetry: Some(false),
        };
        assert_eq!(Prefs::parse(&prefs.serialize()), prefs);
        assert_eq!(Prefs::parse(""), Prefs::default());
        // Valores raros: se ignoran sin romper el resto.
        let parsed = Prefs::parse("hidden = quizá\nsort = color\ntheme = dark # comentario\nwindow = 10x5\nwindow2 = 1\nbasura\n");
        assert_eq!(parsed.show_hidden, None);
        assert_eq!(parsed.sort, None);
        assert_eq!(parsed.theme, Some(Mode::Dark));
        assert_eq!(parsed.window, Some(MIN_WINDOW), "una ventana diminuta no se restaura así");
        assert_eq!(Prefs::parse("window = NaNxinf").window, None);
    }

    #[test]
    fn an_older_save_never_overwrites_a_newer_one() {
        let _lock = crate::config::test_lock();
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_test_dir(Some(dir.path().to_path_buf()));
        *LAST.lock().unwrap() = 0;
        let new = Prefs { show_hidden: Some(true), ..Prefs::default() };
        save(&new, 10).unwrap();
        save(&Prefs::default(), 5).unwrap();
        assert_eq!(load(), new);
        *LAST.lock().unwrap() = 0;
        crate::config::set_test_dir(None);
    }
}
