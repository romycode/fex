//! Vista de iconos (cuadrícula) y la ventana de vista previa.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit, SharedString, Stateful,
    StyledImage, Window, div, img, prelude::*, px, relative, uniform_list,
};

use super::{Explorer, file_tile, human_size, overlays::scrim, placeholder};
use crate::{
    app::{
        Modal,
        dnd::DraggedItems,
        preview::{Preview, PreviewContent},
    },
    backend::Location,
    fs::Entry,
    icons::Icon,
    theme::Theme,
};

/// Ancho y alto de una celda de la cuadrícula.
pub const CELL_W: f32 = 116.;
pub const CELL_H: f32 = 124.;
const ICON: f32 = 72.;

impl Explorer {
    /// Miniatura de una entrada local que la admite (o `None`: se pinta el icono).
    pub(super) fn entry_thumbnail(&mut self, entry: &Entry, cx: &mut Context<Self>) -> Option<std::path::PathBuf> {
        let Location::Local(dir) = &self.source else { return None };
        let path = dir.join(&entry.name);
        (!entry.kind.is_dir() && crate::thumbnail::supported(&path)).then(|| self.thumbnail(path, cx)).flatten()
    }

    pub(super) fn render_grid(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = self.lang.t();
        if let Some(err) = &self.error {
            return placeholder(format!("{}: {err}", s.cannot_open), t.error);
        }
        if self.entries.is_empty() {
            return placeholder(if self.loading { s.loading } else { s.empty }.into(), t.faint);
        }
        let cols = self.grid_cols.get().max(1);
        let rows = self.entries.len().div_ceil(cols);
        uniform_list("grid", rows, cx.processor(|this, range, window, cx| this.render_grid_rows(range, window, cx)))
            .track_scroll(&self.scroll)
            .flex_1()
            .p_2()
            .into_any_element()
    }

    fn render_grid_rows(&mut self, range: Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let t = self.mode.resolve(window.appearance());
        let cols = self.grid_cols.get().max(1);
        let focused = window.is_window_active() && self.focus.is_focused(window) && matches!(self.modal, Modal::None);
        let dragged_selection = self.dragged_selection(t);
        let mut rows = Vec::new();
        for row in range {
            let start = row * cols;
            let end = (start + cols).min(self.entries.len());
            let mut cells = Vec::new();
            for ix in start..end {
                let entry = self.entries[ix].clone();
                let selected = self.selection.is_selected(ix, &entry.name);
                let thumb = self.entry_thumbnail(&entry, cx);
                let icon: AnyElement = match thumb {
                    Some(thumb) => img(thumb).size(px(ICON)).object_fit(ObjectFit::Contain).rounded_md().into_any_element(),
                    None => div().size(px(ICON)).flex().items_center().justify_center().child(file_tile(&entry, &t).size(px(48.))).into_any_element(),
                };
                let label = self.source.entry_label(&entry);
                cells.push(
                    div()
                        .id(SharedString::from(format!("cell-{ix}")))
                        .role(gpui::Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_selected(selected)
                        .aria_position_in_set(ix + 1)
                        .aria_size_of_set(self.entries.len())
                        .when(focused && ix == self.selection.cursor, |d| d.aria_active_descendant())
                        .w(px(CELL_W))
                        .h(px(CELL_H))
                        .p_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(if focused && ix == self.selection.cursor { t.accent } else { gpui::transparent_black().into() })
                        .when(selected, |d| d.bg(t.selection))
                        .when(!selected, |d| d.hover(|d| d.bg(t.hover)))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click_row(ix, ev, cx)))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.right_click_row(ix, ev.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .when_some(self.dragged_for(ix, dragged_selection.as_ref(), t), |d, value| {
                            d.on_drag(value, |value: &DraggedItems, _, _, cx| cx.new(|_| value.clone()))
                                .external_drag_payload(|value: &DraggedItems, _, _| value.external_payload())
                        })
                        .child(icon)
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_center()
                                .line_clamp(2)
                                .when(entry.kind.is_dir(), |d| d.font_weight(FontWeight::MEDIUM))
                                .child(SharedString::from(label)),
                        ),
                );
            }
            rows.push(div().id(SharedString::from(format!("grid-row-{row}"))).h(px(CELL_H + 4.)).flex().gap_1().children(cells));
        }
        rows
    }

    pub(super) fn render_preview(&self, preview: &Preview, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let entry = self.cursor_entry();
        let details = entry
            .map(|e| {
                let size = if e.kind.is_dir() { s.folder.to_string() } else { e.size.map(|b| human_size(b).to_string()).unwrap_or_default() };
                let when = e.modified.map(|m| super::age(self.lang, m).to_string()).unwrap_or_default();
                [size, when].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
            })
            .unwrap_or_default();
        let body: AnyElement = match &preview.content {
            PreviewContent::Loading => div().p_6().text_color(t.faint).child(s.loading).into_any_element(),
            PreviewContent::Image(path) => img(path.clone())
                .max_w(relative(1.))
                .max_h(px(560.))
                .object_fit(ObjectFit::Contain)
                .with_fallback({
                    let color = t.faint;
                    let text = s.no_preview;
                    move || div().p_6().text_color(color).child(text).into_any_element()
                })
                .into_any_element(),
            PreviewContent::Text(text) => div()
                .id("preview-text")
                .max_h(px(560.))
                .w_full()
                .overflow_y_scroll()
                .p_3()
                .rounded_md()
                .bg(t.control)
                .font_family("monospace")
                .text_xs()
                .whitespace_normal()
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            PreviewContent::Info => div()
                .p_6()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .children(entry.map(|e| file_tile(e, t).size(px(64.))))
                .child(div().text_color(t.muted).child(s.no_preview))
                .into_any_element(),
        };
        scrim("preview-scrim", self.framed, t, cx).child(
            div()
                .id("preview")
                .w(px(760.))
                .max_w(relative(0.92))
                .p_4()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .rounded_xl()
                .border_1()
                .border_color(t.border)
                .bg(t.popover)
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::Eye.el(14.).text_color(t.muted))
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(preview.name.clone())))
                        .child(div().flex_none().text_xs().text_color(t.muted).child(SharedString::from(details))),
                )
                .child(body),
        )
    }
}
