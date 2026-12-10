//! Diálogo de ajustes. La lógica (filas, teclado, qué cambia cada opción) está en
//! `app/settings.rs`; aquí solo se pinta y se conectan los clics.

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px, relative};

use super::{
    Explorer,
    connection::switch,
    overlays::{button, dialog, scrim},
};
use crate::{
    app::{
        Modal,
        settings::{Control, LANGS, Row, Section, sections},
    },
    i18n::{Lang, Strings},
    theme::Theme,
};

const LABEL_W: f32 = 300.;

fn title(row: Row, s: &Strings) -> &'static str {
    match row {
        Row::Theme => s.settings_theme,
        Row::Lang => s.settings_lang,
        Row::View => s.settings_view,
        Row::Hidden => s.hidden,
        Row::Sort => s.settings_sort,
        Row::Descending => s.settings_descending,
        Row::HomeOnly => s.home_only,
        Row::Keymap => s.settings_keymap,
        Row::DefaultApp => s.settings_default_app,
    }
}

fn section_title(section: Section, s: &Strings) -> &'static str {
    match section {
        Section::Appearance => s.settings_appearance,
        Section::Files => s.settings_files,
        Section::Navigation => s.settings_navigation,
        Section::More => s.settings_more,
    }
}

/// Texto de cada opción de una fila de opciones. Los idiomas van en su propia lengua.
fn options(row: Row, s: &Strings) -> Vec<&'static str> {
    match row {
        Row::Theme => vec![s.settings_auto, s.settings_light, s.settings_dark],
        Row::Lang => LANGS
            .iter()
            .map(|lang| match lang {
                None => s.settings_system,
                Some(Lang::Es) => "Español",
                Some(Lang::Ca) => "Català",
                Some(Lang::En) => "English",
            })
            .collect(),
        Row::View => vec![s.settings_list, s.settings_icons],
        Row::Sort => vec![s.col_name, s.col_size, s.col_modified],
        _ => Vec::new(),
    }
}

/// Explicación bajo el título, para las filas que la necesitan.
fn hint(row: Row, s: &Strings) -> Option<&'static str> {
    match row {
        Row::HomeOnly => Some(s.settings_home_only_hint),
        _ => None,
    }
}

impl Explorer {
    /// Control segmentado: todas las opciones a la vista, la elegida resaltada.
    fn segmented(&self, row: Row, focused: bool, t: &Theme, cx: &mut Context<Self>) -> Div {
        let selected = self.settings_choice(row);
        let labels = options(row, self.lang.t());
        let segments = labels.into_iter().enumerate().map(|(i, label)| {
            let on = i == selected;
            div()
                .id(SharedString::from(format!("setting-{row:?}-{i}")))
                .role(gpui::Role::RadioButton)
                .aria_label(label)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .h(px(26.))
                .px_2p5()
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .when(on, |d| d.bg(t.popover).text_color(t.text).font_weight(FontWeight::SEMIBOLD).shadow_sm())
                .when(!on, |d| d.text_color(t.muted).hover(|d| d.text_color(t.text)))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Modal::Settings(settings) = &mut this.modal {
                        settings.focus_row(row);
                    }
                    this.set_settings_choice(row, i, cx);
                    cx.stop_propagation();
                }))
        });
        div()
            .flex()
            .items_center()
            .gap_0p5()
            .p(px(2.))
            .rounded_lg()
            .bg(t.control)
            .border_1()
            .border_color(if focused { t.accent } else { gpui::transparent_black().into() })
            .children(segments)
    }

    pub(super) fn render_settings(&self, focused: Row, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let row_el = |row: Row, cx: &mut Context<Self>| {
            let is_focused = row == focused;
            let control: gpui::AnyElement = match row.control() {
                Control::Choice => self.segmented(row, is_focused, t, cx).into_any_element(),
                Control::Switch => switch(self.settings_switch(row), is_focused, "", t).into_any_element(),
                Control::Action => {
                    let label = if row == Row::Keymap { s.settings_edit } else { s.settings_make_default };
                    button(if row == Row::Keymap { "settings-keymap" } else { "settings-default" }, label, t)
                        .border_1()
                        .border_color(if is_focused { t.accent } else { gpui::transparent_black().into() })
                        .into_any_element()
                }
            };
            div()
                .id(SharedString::from(format!("setting-{row:?}")))
                .min_h(px(32.))
                .py_0p5()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Modal::Settings(settings) = &mut this.modal {
                        settings.focus_row(row);
                    }
                    // Las opciones se eligen con su propio clic; el resto de la fila alterna o pulsa.
                    if row.control() != Control::Choice {
                        this.activate_setting(row, cx);
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(LABEL_W))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .child(div().text_color(t.text).child(title(row, s)))
                        .when_some(hint(row, s), |d, hint| d.child(div().text_xs().text_color(t.faint).child(hint))),
                )
                .child(div().flex_1().min_w_0().flex().justify_end().child(control))
        };
        let mut body = Vec::new();
        for (section, rows) in sections() {
            let rows: Vec<_> = rows.into_iter().map(|row| row_el(row, cx)).collect();
            body.push(div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .pt_2()
                        .pb_0p5()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(section_title(section, s)),
                )
                .children(rows));
        }

        scrim("settings-scrim", self.framed, t, cx).child(
            dialog("settings", t)
                .w(px(600.))
                .max_w(relative(0.95))
                .max_h(relative(0.9))
                .p_5()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(s.settings))
                .child(div().id("settings-body").flex_1().min_h_0().flex().flex_col().overflow_y_scroll().children(body))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_xs().text_color(t.faint).child(s.settings_saved))
                        .child(button("settings-close", s.close, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        }))),
                ),
        )
    }
}
