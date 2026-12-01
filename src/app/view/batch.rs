//! Diálogo de renombrar varios a la vez.

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px, relative};

use super::{
    Explorer,
    connection::{switch, text_box},
    overlays::{button, dialog, filled_button, scrim},
};
use crate::{
    app::{
        Modal,
        batch::{BatchRename, Field, Mode},
    },
    batch_rename::{Problem, applicable},
    icons::Icon,
    theme::Theme,
};

/// Filas de la vista previa como mucho (el resto se resume).
const PREVIEW_ROWS: usize = 12;

impl Explorer {
    pub(super) fn render_batch_rename(&self, batch: &BatchRename, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let plan = batch.plan();
        let ok = applicable(&plan);
        let mode_button = |mode: Mode, label: &'static str, cx: &mut Context<Self>| {
            let on = batch.mode == mode;
            div()
                .id(SharedString::from(format!("batch-mode-{mode:?}")))
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .when(on, |d| d.bg(t.bg).text_color(t.text).font_weight(FontWeight::MEDIUM))
                .when(!on, |d| d.text_color(t.muted))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Modal::BatchRename(batch) = &mut this.modal {
                        batch.set_mode(mode);
                        cx.notify();
                    }
                }))
                .child(label)
        };
        let modes = div()
            .flex()
            .gap_1()
            .p(px(2.))
            .rounded_md()
            .bg(t.control)
            .child(mode_button(Mode::Replace, s.batch_replace, cx))
            .child(mode_button(Mode::Template, s.batch_template, cx))
            .child(mode_button(Mode::Case, s.batch_case, cx));
        let field = |field: Field, label: &'static str, placeholder: Option<&'static str>, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("batch-field-{field:?}")))
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Modal::BatchRename(batch) = &mut this.modal {
                        batch.focus = field;
                        cx.notify();
                    }
                }))
                .child(div().w(px(120.)).flex_none().text_color(t.muted).child(label))
                .child(text_box(batch.input(field), batch.focus == field, false, placeholder, t))
        };
        let controls: Vec<gpui::AnyElement> = match batch.mode {
            Mode::Replace => vec![
                field(Field::Find, s.batch_find, None, cx).into_any_element(),
                field(Field::With, s.batch_with, None, cx).into_any_element(),
                div()
                    .id("batch-case-sensitive")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Modal::BatchRename(batch) = &mut this.modal {
                            batch.case_sensitive = !batch.case_sensitive;
                            cx.notify();
                        }
                    }))
                    .child(switch(batch.case_sensitive, false, s.batch_case_sensitive, t))
                    .into_any_element(),
            ],
            Mode::Template => vec![
                field(Field::Template, s.batch_name, Some("Foto {n}"), cx).into_any_element(),
                field(Field::Start, s.batch_start, Some("1"), cx).into_any_element(),
            ],
            Mode::Case => vec![
                div()
                    .id("batch-upper")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Modal::BatchRename(batch) = &mut this.modal {
                            batch.upper = !batch.upper;
                            cx.notify();
                        }
                    }))
                    .child(switch(batch.upper, false, s.batch_upper, t))
                    .into_any_element(),
            ],
        };
        let rows = plan.iter().take(PREVIEW_ROWS).map(|planned| {
            let problem = planned.problem.map(|p| match p {
                Problem::Invalid => s.batch_invalid,
                Problem::Duplicate => s.batch_duplicate,
                Problem::Taken => s.batch_taken,
            });
            div()
                .h(px(24.))
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(div().flex_1().min_w_0().truncate().text_color(t.muted).child(SharedString::from(planned.old.to_string_lossy().into_owned())))
                .child(Icon::ArrowRight.el(11.).text_color(t.faint))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if problem.is_some() { t.error } else { t.text })
                        .child(SharedString::from(planned.new.clone())),
                )
                .children(problem.map(|text| div().flex_none().text_color(t.error).child(text)))
        });
        let more = plan.len().saturating_sub(PREVIEW_ROWS);
        scrim("batch-scrim", self.framed, t, cx).child(
            dialog("batch", t)
                .w(px(620.))
                .max_w(relative(0.95))
                .p_5()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(self.lang.batch_title(batch.items.len()))))
                        .child(modes),
                )
                .children(controls)
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(t.control)
                        .flex()
                        .flex_col()
                        .children(rows)
                        .when(more > 0, |d| d.child(div().pt_1().text_xs().text_color(t.faint).child(SharedString::from(format!("+{more}"))))),
                )
                .child(
                    div()
                        .pt_1()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("batch-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("batch-apply", s.rename, if ok { t.accent } else { t.control })
                                .when(!ok, |d| d.opacity(0.5))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_batch_rename(cx))),
                        ),
                ),
        )
    }
}
