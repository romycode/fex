//! Capas por encima de la vista: menú contextual, confirmación, informe de errores y paleta.


use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseDownEvent, SharedString, Stateful, anchored, deferred, div, prelude::*,
    px, relative, white,
};

use super::{Explorer, WINDOW_RADIUS, human_size};
use crate::{
    app::{Menu, Modal, Properties, commands},
    properties::{self, ItemKind},
    backend::Item,
    icons::Icon,
    theme::{Theme, alpha},
};

/// Fondo oscurecido a pantalla completa. Un clic fuera del contenido cierra el modal.
pub(super) fn scrim(id: &'static str, framed: bool, t: &Theme, cx: &Context<Explorer>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .when(framed, |d| d.inset(px(1.)).rounded(px(WINDOW_RADIUS - 1.)))
        .occlude()
        .bg(t.scrim)
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.modal = Modal::None;
            cx.notify();
        }))
}

pub(super) fn dialog(id: &'static str, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .rounded_xl()
        .bg(t.popover)
        .border_1()
        .border_color(t.border)
        .shadow_lg()
        .on_click(|_, _, cx| cx.stop_propagation())
}

/// Botón secundario (fondo neutro).
pub(super) fn button(id: &'static str, label: &'static str, t: &Theme) -> Stateful<Div> {
    let hover = t.hover;
    button_base(id, label).bg(t.control).hover(move |d| d.bg(hover))
}

/// Botón principal o destructivo: fondo de color, texto blanco.
/// GPUI solo admite un `hover` por elemento, por eso no se construye sobre [`button`].
pub(super) fn filled_button(id: &'static str, label: &'static str, color: gpui::Rgba) -> Stateful<Div> {
    button_base(id, label).bg(color).text_color(white()).font_weight(FontWeight::SEMIBOLD).hover(|d| d.opacity(0.9))
}

fn button_base(id: &'static str, label: &'static str) -> Stateful<Div> {
    div().id(id).h(px(32.)).px_3().flex().items_center().rounded_md().cursor_pointer().child(label)
}

impl Explorer {
    pub(super) fn render_menu(&self, menu: &Menu, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let spec = if menu.on_item { commands::ITEM_MENU } else { commands::BACKGROUND_MENU };
        let rows = commands::resolve_menu(spec, self).into_iter().enumerate().map(|(i, item)| match item {
            None => div().my_1().mx_1().h(px(1.)).bg(t.border).into_any_element(),
            Some(command) => {
                let danger = command.danger;
                let fg = if danger { t.error } else { t.text };
                div()
                    .id(SharedString::from(format!("menu-{i}")))
                    .h(px(30.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(fg)
                    .hover(|d| d.bg(if danger { alpha(t.error, 0.12) } else { t.hover }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, command, cx)))
                    .children(command.icon.map(|icon| icon.el(15.).text_color(if danger { t.error } else { t.muted })))
                    .child(div().flex_1().whitespace_nowrap().child((command.label)(s)))
                    .child(
                        div()
                            .pl_6()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(t.faint)
                            .child(SharedString::from(self.shortcut(command))),
                    )
                    .into_any_element()
            }
        });

        deferred(
            anchored().position(menu.pos).snap_to_window_with_margin(px(8.)).child(
                div()
                    .id("context-menu")
                    .occlude()
                    .min_w(px(250.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .text_sm()
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .children(rows),
            ),
        )
        .with_priority(1)
    }

    pub(super) fn render_confirm(&self, paths: &[Item], t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let preview = paths
            .iter()
            .take(3)
            .map(Item::name)
            .collect::<Vec<_>>()
            .join(", ")
            + if paths.len() > 3 { ", …" } else { "" };

        scrim("scrim", self.framed, t, cx).child(
            dialog("confirm", t)
                .w(px(400.))
                .p_5()
                .gap_2()
                .child(
                    div().flex().items_center().gap_2().child(Icon::Alert.el(18.).text_color(t.error)).child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(self.lang.confirm_delete(paths.len()))),
                    ),
                )
                .child(div().text_color(t.muted).truncate().child(SharedString::from(preview)))
                .child(div().text_color(t.muted).child(s.confirm_body))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("do-delete", s.delete, t.danger_bg)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.confirm_delete(cx);
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    pub(super) fn render_errors(&self, errors: &[String], t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        scrim("errors-scrim", self.framed, t, cx).child(
            dialog("errors", t)
                .w(px(560.))
                .max_w(relative(0.9))
                .max_h(relative(0.8))
                .p_4()
                .gap_3()
                .child(
                    div().id("operation-errors").min_h_0().overflow_y_scroll().children(
                        errors
                            .iter()
                            .map(|error| div().py_1().text_color(t.error).child(SharedString::from(error.clone()))),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .when(self.jobs.retry_paste.is_some(), |d| {
                            d.child(
                                button_base("retry-paste", s.retry)
                                    .bg(t.selection)
                                    .hover(|d| d.opacity(0.9))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.retry_failed_paste(cx))),
                            )
                        })
                        .child(button("dismiss-errors", "OK", t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        }))),
                ),
        )
    }

    pub(super) fn render_properties(&self, props: &Properties, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let mut rows: Vec<(&'static str, String)> = Vec::new();

        let title = match props.paths.as_slice() {
            [path] => crate::ops::file_name(path),
            paths => format!("{} {}", paths.len(), self.lang.items(paths.len())),
        };
        let location = props.paths.first().and_then(|path| path.parent()).map(|dir| dir.display().to_string());
        let all_in_one_dir = props.paths.iter().all(|path| path.parent() == props.paths[0].parent());

        let single = props.single.as_ref().and_then(|single| single.as_ref().ok());
        let kind = match single.map(|single| single.kind) {
            Some(ItemKind::Folder) => s.kind_folder,
            Some(ItemKind::File) => s.kind_file,
            Some(ItemKind::Symlink) => s.kind_link,
            Some(ItemKind::Other) => s.kind_other,
            None => s.kind_mixed,
        };
        rows.push((s.prop_kind, kind.to_owned()));
        if let Some(target) = single.and_then(|single| single.link_target.as_ref()) {
            rows.push((s.prop_link, target.display().to_string()));
        }
        if let Some(location) = location.filter(|_| all_in_one_dir) {
            rows.push((s.prop_location, location));
        }

        let walks = single.is_none_or(|single| single.kind == ItemKind::Folder);
        match &props.totals {
            None => rows.push((s.col_size, s.calculating.to_owned())),
            Some(totals) => {
                let unreadable =
                    if totals.unreadable > 0 { self.lang.unreadable(totals.unreadable) } else { String::new() };
                let size = if totals.bytes < 1024 {
                    human_size(totals.bytes).to_string()
                } else {
                    format!("{} ({} B)", human_size(totals.bytes), group(totals.bytes))
                };
                rows.push((s.col_size, format!("{size}{unreadable}")));
                if walks {
                    rows.push((s.prop_contents, self.lang.contents(totals.files, totals.folders)));
                }
            }
        }
        if let Some(single) = single {
            if let Some(modified) = single.modified {
                rows.push((s.col_modified, properties::local_time(modified)));
            }
            if let Some(accessed) = single.accessed {
                rows.push((s.prop_accessed, properties::local_time(accessed)));
            }
            rows.push((
                s.prop_permissions,
                format!("{} ({:04o})", properties::permissions(single.mode), single.mode & 0o7777),
            ));
            rows.push((
                s.prop_owner,
                format!(
                    "{}:{}",
                    properties::account_name("/etc/passwd", single.uid),
                    properties::account_name("/etc/group", single.gid)
                ),
            ));
        }
        let error = props.single.as_ref().and_then(|single| single.as_ref().err()).cloned();

        let grid = div().flex().flex_col().gap_1p5().children(rows.into_iter().map(|(label, value)| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(120.)).flex_none().text_color(t.muted).child(label))
                .child(div().flex_1().min_w_0().overflow_hidden().child(SharedString::from(value)))
        }));

        scrim("properties-scrim", self.framed, t, cx).child(
            dialog("properties", t)
                .w(px(460.))
                .max_w(relative(0.9))
                .p_5()
                .gap_3()
                .child(
                    div().flex().items_center().gap_2().child(Icon::Info.el(18.).text_color(t.accent)).child(
                        div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(SharedString::from(title)),
                    ),
                )
                .when_some(error, |d, error| d.child(div().text_color(t.error).child(SharedString::from(error))))
                .child(grid)
                .child(
                    div().pt_2().flex().justify_end().child(button("close-properties", s.close, t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        }),
                    )),
                ),
        )
    }

    pub(super) fn render_palette(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let Modal::Palette(palette) = &self.modal else { unreachable!("solo se pinta con la paleta abierta") };
        let (before, selected_text, after) = palette.input.parts();
        let matches = self.palette_matches(&palette.input.text);
        let selected = palette.selected;

        let field = div()
            .h(px(40.))
            .px_3()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_b_1()
            .border_color(t.border)
            .when(palette.input.text.is_empty(), |d| {
                d.child(div().w(px(1.5)).h(px(18.)).bg(t.accent)).child(div().ml_1().text_color(t.faint).child(s.palette_placeholder))
            })
            .when(!palette.input.text.is_empty(), |d| {
                d.child(SharedString::from(before.to_owned()))
                    .child(div().bg(t.text_selection).child(SharedString::from(selected_text.to_owned())))
                    .child(div().w(px(1.5)).h(px(18.)).bg(t.accent))
                    .child(SharedString::from(after.to_owned()))
            });

        let rows = matches.iter().take(crate::app::PALETTE_ROWS).enumerate().map(|(i, command)| {
            let command = *command;
            let active = i == selected;
            div()
                .id(SharedString::from(format!("palette-{}", command.id)))
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded_md()
                .cursor_pointer()
                .when(active, |d| d.bg(t.selection))
                .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                .text_color(if command.danger { t.error } else { t.text })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.modal = Modal::None;
                    commands::run(this, command, cx);
                }))
                .child(
                    div()
                        .size(px(15.))
                        .flex_none()
                        .children(command.icon.map(|icon| icon.el(15.).text_color(if active { t.accent } else { t.muted }))),
                )
                .child(div().flex_1().truncate().child((command.label)(s)))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.faint)
                        .whitespace_nowrap()
                        .child(SharedString::from(self.shortcut(command))),
                )
        });

        // Arriba y centrada, como en los editores.
        scrim("palette-scrim", self.framed, t, cx).items_start().pt(px(72.)).child(
            dialog("palette", t)
                .w(px(520.))
                .max_w(relative(0.9))
                .overflow_hidden()
                .child(field)
                .child(
                    div()
                        .p_1()
                        .flex()
                        .flex_col()
                        .when(matches.is_empty(), |d| {
                            d.child(div().px_3().py_2().text_color(t.faint).child(s.no_commands))
                        })
                        .children(rows),
                ),
        )
    }
}

/// `1234567` → `1 234 567` (espacio fino, como recomienda el SI): los bytes exactos se leen
/// mejor agrupados, y así no se confunde con el punto decimal de `1.5 KB` en ningún idioma.
fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202F}');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_thousands() {
        assert_eq!(super::group(0), "0");
        assert_eq!(super::group(999), "999");
        assert_eq!(super::group(1000), "1\u{202F}000");
        assert_eq!(super::group(1234567), "1\u{202F}234\u{202F}567");
    }
}
