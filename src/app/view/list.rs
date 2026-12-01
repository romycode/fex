use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

use gpui::{
    AnyElement, ClickEvent, Context, Div, ExternalPaths, FontFeatures, FontWeight, MouseButton, MouseDownEvent, ObjectFit,
    SharedString, Stateful, StyledImage, Window, div, img, prelude::*, px, uniform_list,
};

use super::{COL_DATE_W, COL_SIZE_W, Explorer, FILE_TILE_W, ROW_H, age, file_tile, human_size, placeholder};
use crate::{
    app::{Modal, dnd::DraggedItems},
    fs::{Entry, Kind},
    ops::Op,
    theme::{Theme, alpha},
};

impl Explorer {
    pub(super) fn render_list(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = self.lang.t();
        if let Some(err) = &self.error {
            placeholder(format!("{}: {err}", s.cannot_open), t.error)
        } else if self.loading && self.entries.is_empty() {
            placeholder(s.loading.into(), t.faint)
        } else if self.entries.is_empty() {
            placeholder(s.empty.into(), t.faint)
        } else {
            uniform_list(
                "entries",
                self.entries.len(),
                cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .px_2()
            .pb_2()
            .into_any_element()
        }
    }

    fn render_name(&self, e: &Entry, is_cut: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Modal::Rename(r) = &self.modal
            && r.original == e.name
        {
            let field = super::text_field::TextField::new(cx.entity(), &r.input, t.text_selection, t.accent);
            return super::text_field::field_box(self.lang.t().rename, Some(&r.input.text), cx)
                .flex_1()
                .min_w_0()
                .h(px(24.))
                .px_1p5()
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .rounded_sm()
                .bg(t.bg)
                .border_1()
                .border_color(t.accent)
                .cursor_text()
                .child(field)
                .into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(if e.kind == Kind::Other { t.muted } else { t.text })
            .when(is_cut, |d| d.opacity(0.55))
            .when(e.kind.is_dir(), |d| d.font_weight(FontWeight::MEDIUM))
            .child(SharedString::from(self.source.entry_label(e)))
            .into_any_element()
    }

    fn render_rows(&mut self, range: Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let t = self.mode.resolve(window.appearance());
        let lang = self.lang;
        static TABULAR_NUMBERS: OnceLock<FontFeatures> = OnceLock::new();
        let tabular_numbers = TABULAR_NUMBERS.get_or_init(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
        let list_focused =
            window.is_window_active() && self.focus.is_focused(window) && matches!(self.modal, Modal::None);
        // Miniaturas de las filas visibles (las que falten se piden en segundo plano).
        let first = range.start;
        let thumbs: Vec<_> = range
            .clone()
            .map(|ix| self.entries.get(ix).cloned().and_then(|entry| self.entry_thumbnail(&entry, cx)))
            .collect();
        let cut = self.clip.as_ref().filter(|c| c.op == Op::Move).map(|c| &c.set);
        let dragged_selection = self.dragged_selection(t);
        range
            .filter_map(|ix| self.entries.get(ix).map(|e| (ix, e)))
            .map(|(ix, e)| {
                let selected = self.selection.is_selected(ix, &e.name);
                let focused = list_focused && ix == self.selection.cursor;
                let is_cut = cut.is_some_and(|set| self.source.item(e).is_some_and(|item| set.contains(&item)));
                div()
                    .id(ix)
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(self.source.entry_label(e))
                    .aria_selected(selected)
                    .aria_position_in_set(ix + 1)
                    .aria_size_of_set(self.entries.len())
                    .when(focused, |d| d.aria_active_descendant())
                    .w_full()
                    .h(px(ROW_H))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_md()
                    .border_1()
                    .border_color(if focused { t.accent } else { alpha(t.accent, 0.) })
                    .when(selected, |d| d.bg(t.selection))
                    .when(!selected, |d| d.hover(|d| d.bg(t.hover)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _w, cx| this.click_row(ix, ev, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                            this.right_click_row(ix, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .when_some(self.dragged_for(ix, dragged_selection.as_ref(), t), |d, value| {
                        d.on_drag(value, |value: &DraggedItems, _, _, cx| cx.new(|_| value.clone()))
                            .external_drag_payload(|value: &DraggedItems, _, _| value.external_payload())
                    })
                    // Soltar sobre una carpeta: dentro de ella.
                    .when_some(e.kind.is_dir().then(|| self.source.child(e)).flatten(), |d, dest| {
                        let (over, can, drop, external) = (dest.clone(), dest.clone(), dest.clone(), dest);
                        let (accent, highlight) = (t.accent, t.selection);
                        d.drag_over::<DraggedItems>(move |style, value, _, _| {
                            if value.can_drop_into(&over) { style.bg(highlight).border_color(accent) } else { style }
                        })
                        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(highlight).border_color(accent))
                        .can_drop(move |value, _, _| {
                            value.downcast_ref::<DraggedItems>().is_none_or(|value| value.can_drop_into(&can))
                        })
                        .on_drop(cx.listener(move |this, value: &DraggedItems, window, cx| {
                            this.drop_items(value, drop.clone(), &window.modifiers(), cx)
                        }))
                        .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                            this.drop_external(paths, external.clone(), &window.modifiers(), cx)
                        }))
                    })
                    .child(match thumbs.get(ix - first).cloned().flatten() {
                        Some(thumb) => img(thumb)
                            .size(px(FILE_TILE_W))
                            .flex_none()
                            .rounded_md()
                            .object_fit(ObjectFit::Cover)
                            .when(is_cut, |d| d.opacity(0.45))
                            .into_any_element(),
                        None => file_tile(e, &t).when(is_cut, |d| d.opacity(0.45)).into_any_element(),
                    })
                    .child(self.render_name(e, is_cut, &t, cx))
                    .child(
                        div()
                            .w(px(COL_SIZE_W))
                            .flex_none()
                            .text_right()
                            .text_xs()
                            .font_features(tabular_numbers.clone())
                            .text_color(t.muted)
                            .child(match (e.kind.is_dir(), e.size) {
                                (true, _) => SharedString::from("—"),
                                (false, Some(s)) => human_size(s),
                                (false, None) => SharedString::default(),
                            }),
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
