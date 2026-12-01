//! Barra de pestañas y el panel inactivo de la vista dividida.
//!
//! El panel inactivo se pinta ligero (nombre, tamaño y fecha). Un clic lo activa y, si fue
//! sobre una fila, la selecciona; soltar archivos en él los pega en su carpeta.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ExternalPaths, FontWeight, MouseButton, MouseDownEvent, SharedString, Stateful,
    Window, div, prelude::*, px, uniform_list,
};

use super::{COL_DATE_W, COL_SIZE_W, Explorer, ROW_H, age, file_tile, human_size, icon_button, placeholder};
use crate::{
    app::{commands, dnd::DraggedItems},
    icons::Icon,
    theme::Theme,
};

impl Explorer {
    pub(super) fn render_tab_bar(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab_count() < 2 {
            return None;
        }
        let s = self.lang.t();
        let tabs = self.tab_labels().into_iter().enumerate().map(|(i, label)| {
            let active = i == self.active_tab;
            div()
                .id(SharedString::from(format!("tab-{i}")))
                .role(gpui::Role::Tab)
                .aria_label(label.clone())
                .aria_selected(active)
                .h(px(30.))
                .min_w(px(90.))
                .max_w(px(220.))
                .flex_1()
                .pl_3()
                .pr_1()
                .flex()
                .items_center()
                .gap_1()
                .rounded_lg()
                .cursor_pointer()
                .when(active, |d| d.bg(t.bg).border_1().border_color(t.border).font_weight(FontWeight::MEDIUM))
                .when(!active, |d| d.text_color(t.muted).hover(|d| d.bg(t.hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.activate_tab(i, cx)))
                // Clic central: cerrar, como en los navegadores.
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| this.close_tab(i, cx)),
                )
                .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label)))
                .child(
                    icon_button(SharedString::from(format!("tab-close-{i}")), Icon::Close, s.close_tab, "", false, *t)
                        .size(px(22.))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(i, cx);
                        })),
                )
        });
        let new_tab = commands::find("tab.new");
        Some(
            div()
                .mx_3()
                .mb_2()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .children(tabs)
                .child(
                    icon_button("tab-new", Icon::Plus, s.new_tab, self.shortcut(new_tab), false, *t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, new_tab, cx))),
                ),
        )
    }

    /// El panel que no tiene el teclado.
    pub(super) fn render_other_pane(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let other = self.other.as_ref()?;
        let s = self.lang.t();
        let title = super::super::tabs::location_label(&other.source, self.home.as_deref(), s.home);
        let list: AnyElement = if let Some(error) = &other.error {
            placeholder(format!("{}: {error}", s.cannot_open), t.error)
        } else if other.entries.is_empty() {
            placeholder(s.empty.into(), t.faint)
        } else {
            uniform_list("other-entries", other.entries.len(), cx.processor(|this, range, window, cx| this.render_other_rows(range, window, cx)))
                .track_scroll(&other.scroll)
                .flex_1()
                .px_2()
                .pb_2()
                .into_any_element()
        };
        let (accent, highlight) = (t.accent, t.selection);
        Some(
            div()
                .id("other-pane")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .rounded_xl()
                .border_1()
                .border_color(t.border)
                .bg(t.bg)
                .overflow_hidden()
                .opacity(0.92)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.focus_other_pane(cx)))
                .drag_over::<DraggedItems>(move |style, _, _, _| style.border_color(accent).bg(highlight))
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(accent).bg(highlight))
                .on_drop(cx.listener(|this, value: &DraggedItems, window, cx| {
                    if let Some(dest) = this.other.as_ref().map(|o| o.source.clone()) {
                        this.drop_items(value, dest, &window.modifiers(), cx);
                    }
                }))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    if let Some(dest) = this.other.as_ref().map(|o| o.source.clone()) {
                        this.drop_external(paths, dest, &window.modifiers(), cx);
                    }
                }))
                .child(
                    div()
                        .h(px(36.))
                        .px_4()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(t.border)
                        .text_color(t.muted)
                        .child(Icon::Folder.el(14.).text_color(t.faint))
                        .child(div().min_w_0().truncate().child(SharedString::from(title))),
                )
                .child(list),
        )
    }

    fn render_other_rows(&mut self, range: Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let t = self.mode.resolve(window.appearance());
        let lang = self.lang;
        let Some(other) = &self.other else { return Vec::new() };
        range
            .filter_map(|ix| other.entries.get(ix).map(|e| (ix, e)))
            .map(|(ix, e)| {
                let selected = other.selection.is_selected(ix, &e.name);
                div()
                    .id(SharedString::from(format!("other-{ix}")))
                    .w_full()
                    .h(px(ROW_H))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_md()
                    .when(selected, |d| d.bg(t.selection))
                    .when(!selected, |d| d.hover(|d| d.bg(t.hover)))
                    // Activa el panel y deja el clic en la fila.
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.focus_other_pane(cx);
                        this.click_row(ix, ev, cx);
                    }))
                    .child(file_tile(e, &t))
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(e.name.to_string_lossy().into_owned())))
                    .child(
                        div().w(px(COL_SIZE_W)).flex_none().text_right().text_xs().text_color(t.muted).child(
                            match (e.kind.is_dir(), e.size) {
                                (true, _) => SharedString::from("—"),
                                (false, Some(size)) => human_size(size),
                                (false, None) => SharedString::default(),
                            },
                        ),
                    )
                    .child(
                        div()
                            .w(px(COL_DATE_W))
                            .flex_none()
                            .text_right()
                            .text_xs()
                            .text_color(t.muted)
                            .child(e.modified.map(|m| age(lang, m)).unwrap_or_default()),
                    )
            })
            .collect()
    }
}
