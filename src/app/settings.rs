//! Ajustes (`Ctrl+,`): las preferencias de `prefs` en un diálogo. Cada cambio se aplica y se
//! guarda al momento; no hay botón de guardar. El render vive en `view/settings.rs`.
//!
//! Teclado: ↑/↓ o Tab cambian de fila, ←/→ cambian la opción, Espacio/Enter alterna o pulsa el
//! botón de la fila y Esc cierra.

use gpui::Context;

use super::{Explorer, Modal};
use crate::{fs::SortColumn, i18n::Lang, theme::Mode};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Theme,
    Lang,
    View,
    Hidden,
    Sort,
    Descending,
    HomeOnly,
    Keymap,
    /// Solo en Linux (`xdg-mime`).
    DefaultApp,
}

/// Cómo se cambia una fila.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    /// Una opción entre varias (control segmentado).
    Choice,
    Switch,
    /// Un botón que lanza una acción.
    Action,
}

impl Row {
    pub fn control(self) -> Control {
        match self {
            Row::Theme | Row::Lang | Row::View | Row::Sort => Control::Choice,
            Row::Hidden | Row::Descending | Row::HomeOnly => Control::Switch,
            Row::Keymap | Row::DefaultApp => Control::Action,
        }
    }
}

const THEMES: [Mode; 3] = [Mode::System, Mode::Light, Mode::Dark];
/// `None` = el idioma del sistema.
pub const LANGS: [Option<Lang>; 4] = [None, Some(Lang::Es), Some(Lang::Ca), Some(Lang::En)];
const SORTS: [SortColumn; 3] = [SortColumn::Name, SortColumn::Size, SortColumn::Modified];

/// Secciones del diálogo, en orden, con sus filas.
pub fn sections() -> Vec<(Section, Vec<Row>)> {
    let mut more = vec![Row::Keymap];
    if cfg!(target_os = "linux") {
        more.push(Row::DefaultApp);
    }
    vec![
        (Section::Appearance, vec![Row::Theme, Row::Lang, Row::View]),
        (Section::Files, vec![Row::Hidden, Row::Sort, Row::Descending]),
        (Section::Navigation, vec![Row::HomeOnly]),
        (Section::More, more),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Appearance,
    Files,
    Navigation,
    More,
}

/// Todas las filas, en el orden en que recibe el foco.
pub fn rows() -> Vec<Row> {
    sections().into_iter().flat_map(|(_, rows)| rows).collect()
}

#[derive(Default)]
pub struct Settings {
    pub focus: usize,
}

impl Settings {
    pub fn focused(&self) -> Row {
        let rows = rows();
        rows[self.focus.min(rows.len() - 1)]
    }

    fn move_focus(&mut self, delta: isize) {
        let count = rows().len() as isize;
        self.focus = (self.focus as isize + delta).rem_euclid(count) as usize;
    }

    pub fn focus_row(&mut self, row: Row) {
        if let Some(index) = rows().iter().position(|r| *r == row) {
            self.focus = index;
        }
    }
}

impl Explorer {
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.modal = Modal::Settings(Settings::default());
        cx.notify();
    }

    /// La opción elegida de una fila de opciones.
    pub fn settings_choice(&self, row: Row) -> usize {
        let index = match row {
            Row::Theme => THEMES.iter().position(|mode| *mode == self.mode),
            Row::Lang => LANGS.iter().position(|lang| *lang == self.prefs.lang),
            Row::View => Some(usize::from(self.grid)),
            Row::Sort => SORTS.iter().position(|column| *column == self.sort_column),
            _ => None,
        };
        index.unwrap_or(0)
    }

    /// El estado de una fila con interruptor.
    pub fn settings_switch(&self, row: Row) -> bool {
        match row {
            Row::Hidden => self.show_hidden,
            Row::Descending => self.sort_descending,
            Row::HomeOnly => self.scope.is_some(),
            _ => false,
        }
    }

    /// Elige la opción `index` de una fila de opciones.
    pub fn set_settings_choice(&mut self, row: Row, index: usize, cx: &mut Context<Self>) {
        match row {
            Row::Theme => {
                let Some(&mode) = THEMES.get(index) else { return };
                self.mode = mode;
                self.prefs.theme = Some(mode);
            }
            Row::Lang => {
                let Some(&lang) = LANGS.get(index) else { return };
                // `None` se guarda como «sin elegir»: se vuelve a detectar del sistema.
                self.prefs.lang = lang;
                self.lang = lang.unwrap_or_else(Lang::detect);
            }
            Row::View => {
                self.set_grid(index == 1, cx);
                return;
            }
            Row::Sort => {
                let Some(&column) = SORTS.get(index) else { return };
                if column != self.sort_column {
                    // Cambiar de columna empieza en ascendente; el sentido va en su propia fila.
                    let descending = self.sort_descending;
                    self.change_sort(column, cx);
                    if descending {
                        self.change_sort(column, cx);
                    }
                }
                return;
            }
            _ => return,
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// Espacio/Enter o clic: alterna un interruptor, pasa a la siguiente opción o pulsa el botón.
    pub fn activate_setting(&mut self, row: Row, cx: &mut Context<Self>) {
        match row {
            Row::Hidden => self.toggle_hidden(cx),
            Row::Descending => {
                let column = self.sort_column;
                self.change_sort(column, cx);
            }
            Row::HomeOnly => self.toggle_home_only(cx),
            Row::Keymap => {
                self.modal = Modal::None;
                self.edit_keymap(cx);
            }
            Row::DefaultApp => self.set_default_file_manager(cx),
            Row::Theme | Row::Lang | Row::View | Row::Sort => self.step_setting(row, 1, cx),
        }
        cx.notify();
    }

    /// ←/→ en una fila: la opción anterior o siguiente (sin dar la vuelta). En un interruptor,
    /// → enciende y ← apaga.
    fn step_setting(&mut self, row: Row, delta: isize, cx: &mut Context<Self>) {
        match row.control() {
            Control::Choice => {
                let count = match row {
                    Row::Theme => THEMES.len(),
                    Row::Lang => LANGS.len(),
                    Row::View => 2,
                    _ => SORTS.len(),
                };
                let index = (self.settings_choice(row) as isize + delta).rem_euclid(count as isize) as usize;
                self.set_settings_choice(row, index, cx);
            }
            Control::Switch if self.settings_switch(row) != (delta > 0) => self.activate_setting(row, cx),
            _ => {}
        }
    }

    /// Teclado con los ajustes abiertos.
    pub(super) fn settings_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let Modal::Settings(settings) = &mut self.modal else { return };
        let row = settings.focused();
        match key {
            "escape" => self.modal = Modal::None,
            "tab" => settings.move_focus(if shift { -1 } else { 1 }),
            "down" => settings.move_focus(1),
            "up" => settings.move_focus(-1),
            "left" => self.step_setting(row, -1, cx),
            "right" => self.step_setting(row, 1, cx),
            "space" | "enter" => self.activate_setting(row, cx),
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_reachable_and_focus_wraps() {
        let all = rows();
        assert_eq!(all.first(), Some(&Row::Theme));
        assert!(all.contains(&Row::HomeOnly));
        assert_eq!(all.contains(&Row::DefaultApp), cfg!(target_os = "linux"));
        let mut settings = Settings::default();
        settings.move_focus(-1);
        assert_eq!(settings.focused(), *all.last().unwrap());
        settings.move_focus(1);
        assert_eq!(settings.focused(), Row::Theme);
        settings.focus_row(Row::Sort);
        assert_eq!(settings.focused(), Row::Sort);
    }
}
