//! Capas por encima de la vista: menú contextual, confirmación, informe de errores y paleta.


use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseDownEvent, SharedString, Stateful, anchored, deferred, div, prelude::*,
    px, relative, white,
};

use super::{Explorer, WINDOW_RADIUS, human_size};
use crate::{
    app::{Conflict, Menu, Modal, Properties, TrashView, commands},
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
        .role(gpui::Role::Dialog)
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
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .child(label)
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

    pub(super) fn render_conflict(&self, conflict: &Conflict, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let names: Vec<String> = conflict.taken.iter().map(|(_, target)| crate::ops::file_name(target)).collect();
        let preview = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ") + if names.len() > 3 { ", …" } else { "" };
        let choose = |resolution| {
            cx.listener(move |this: &mut Explorer, _: &ClickEvent, _, cx| {
                this.resolve_conflict(resolution, cx);
                cx.notify();
            })
        };
        scrim("conflict-scrim", self.framed, t, cx).child(
            dialog("conflict", t)
                .w(px(460.))
                .p_5()
                .gap_2()
                .child(
                    div().flex().items_center().gap_2().child(Icon::Alert.el(18.).text_color(t.accent)).child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(self.lang.conflict_title(&names))),
                    ),
                )
                .when(names.len() > 1, |d| d.child(div().text_color(t.muted).truncate().child(SharedString::from(preview))))
                .child(div().text_color(t.muted).child(s.conflict_body))
                .when(conflict.folders, |d| d.child(div().text_color(t.muted).child(s.merge_body)))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("conflict-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(button("conflict-skip", s.skip, t).on_click(choose(crate::ops::Resolution::Skip)))
                        .child(button("conflict-replace", s.replace, t).on_click(choose(crate::ops::Resolution::Replace)))
                        .when(conflict.folders, |d| {
                            d.child(button("conflict-merge", s.merge, t).on_click(choose(crate::ops::Resolution::Merge)))
                        })
                        .child(
                            filled_button("conflict-keep", s.keep_both, t.accent)
                                .on_click(choose(crate::ops::Resolution::KeepBoth)),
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
        // Permisos editables: uno solo, local y que no sea un enlace (chmod seguiría el enlace).
        let editable = single.filter(|single| single.kind != ItemKind::Symlink && props.paths.len() == 1).map(|single| single.mode);
        let permission_grid = match editable {
            None => None,
            Some(mode) => {
                let who = [(s.perm_owner, 6), (s.perm_group, 3), (s.perm_others, 0)];
                let what = [(s.perm_read, 4), (s.perm_write, 2), (s.perm_exec, 1)];
                let mut rows = vec![
                    div()
                        .flex()
                        .child(div().w(px(120.)))
                        .children(what.iter().map(|(label, _)| div().w(px(70.)).text_center().text_color(t.muted).child(*label))),
                ];
                for (label, shift) in who {
                    let mut row = div().flex().items_center().child(div().w(px(120.)).text_color(t.muted).child(label));
                    for (_, value) in what {
                        let bit = value << shift;
                        let on = mode & bit != 0;
                        row = row.child(
                            div().w(px(70.)).flex().justify_center().child(
                                div()
                                    .id(SharedString::from(format!("perm-{bit:o}")))
                                    .role(gpui::Role::CheckBox)
                                    .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                                    .size(px(18.))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(if on { t.accent } else { t.border })
                                    .when(on, |d| d.bg(t.accent))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(on, |d| d.child(Icon::Check.el(12.).text_color(gpui::white())))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_permission(bit, cx))),
                            ),
                        );
                    }
                    rows.push(row);
                }
                Some(div().flex().flex_col().gap_1().text_xs().children(rows))
            }
        };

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
                .children(permission_grid)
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
        let matches = self.palette_matches(&palette.input.text);
        let selected = palette.selected;

        let text = super::text_field::TextField::new(cx.entity(), &palette.input, t.text_selection, t.accent)
            .placeholder(s.palette_placeholder, t.faint);
        let field = super::text_field::field_box(s.palette_placeholder, Some(&palette.input.text), cx)
            .h(px(40.))
            .px_3()
            .flex()
            .items_center()
            .overflow_hidden()
            .cursor_text()
            .border_b_1()
            .border_color(t.border)
            .child(text);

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

    pub(super) fn render_trash(&self, view: &TrashView, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let rows_shown = crate::app::SEARCH_ROWS;
        let body = match &view.entries {
            None => div().px_3().py_2().text_color(t.faint).child(s.loading).into_any_element(),
            Some(Err(error)) => div().px_3().py_2().text_color(t.error).child(SharedString::from(error.clone())).into_any_element(),
            Some(Ok(entries)) if entries.is_empty() => {
                div().px_3().py_2().text_color(t.faint).child(s.trash_empty).into_any_element()
            }
            Some(Ok(entries)) => {
                let first = view.selected.saturating_sub(rows_shown - 1).min(entries.len().saturating_sub(rows_shown));
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                div()
                    .flex()
                    .flex_col()
                    .children(entries.iter().enumerate().skip(first).take(rows_shown).map(|(i, entry)| {
                        let active = i == view.selected;
                        let folder = entry.original.parent().map(|p| p.display().to_string()).unwrap_or_default();
                        div()
                            .id(SharedString::from(format!("trash-{i}")))
                            .h(px(32.))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .rounded_md()
                            .cursor_pointer()
                            .when(active, |d| d.bg(t.selection))
                            .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                this.select_trash_entry(i, cx);
                                if ev.click_count() >= 2 {
                                    this.restore_from_trash(cx);
                                }
                            }))
                            .child(Icon::File.el(15.).text_color(t.muted))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.45))
                                    .truncate()
                                    .child(SharedString::from(entry.name.to_string_lossy().into_owned())),
                            )
                            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(t.faint).child(SharedString::from(folder)))
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(t.faint)
                                    .child(SharedString::from(self.lang.age((now - entry.deleted).max(0) as u64))),
                            )
                    }))
                    .into_any_element()
            }
        };
        let has_items = matches!(&view.entries, Some(Ok(entries)) if !entries.is_empty());
        scrim("trash-scrim", self.framed, t, cx).items_start().pt(px(72.)).child(
            dialog("trash", t)
                .w(px(640.))
                .max_w(relative(0.9))
                .overflow_hidden()
                .child(
                    div()
                        .h(px(40.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(t.border)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Icon::Trash.el(14.).text_color(t.muted))
                        .child(s.show_trash),
                )
                .child(div().p_1().child(body))
                .child(
                    div()
                        .p_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .border_t_1()
                        .border_color(t.border)
                        .child(button("trash-close", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .when(has_items, |d| {
                            d.child(
                                filled_button(
                                    "trash-empty",
                                    if view.confirm_empty { s.confirm_empty_trash } else { s.empty_trash },
                                    t.danger_bg,
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.empty_trash(cx))),
                            )
                            .child(
                                filled_button("trash-restore", s.restore, t.accent)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restore_from_trash(cx))),
                            )
                        }),
                ),
        )
    }

    pub(super) fn render_search(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.lang.t();
        let Modal::Search(search) = &self.modal else { unreachable!("solo se pinta con la búsqueda abierta") };
        let text = super::text_field::TextField::new(cx.entity(), &search.input, t.text_selection, t.accent)
            .placeholder(s.search_placeholder, t.faint);
        let field = super::text_field::field_box(s.search_placeholder, Some(&search.input.text), cx)
            .h(px(40.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_b_1()
            .border_color(t.border)
            .cursor_text()
            .child(Icon::Search.el(14.).text_color(t.muted))
            .child(div().flex_1().min_w_0().child(text));

        // Ventana de filas alrededor de la seleccionada.
        let rows_shown = crate::app::SEARCH_ROWS;
        let first = search.selected.saturating_sub(rows_shown - 1).min(search.hits.len().saturating_sub(rows_shown));
        let root = search.root.clone();
        let rows = search.hits.iter().enumerate().skip(first).take(rows_shown).map(|(i, hit)| {
            let active = i == search.selected;
            let name = crate::ops::file_name(&hit.path);
            let folder = hit
                .path
                .parent()
                .map(|parent| parent.strip_prefix(&root).unwrap_or(parent).display().to_string())
                .filter(|folder| !folder.is_empty())
                .unwrap_or_else(|| ".".into());
            div()
                .id(SharedString::from(format!("search-{i}")))
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded_md()
                .cursor_pointer()
                .when(active, |d| d.bg(t.selection))
                .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_search_hit(Some(i), cx)))
                .child(
                    (if hit.is_dir { Icon::Folder } else { Icon::File })
                        .el(15.)
                        .text_color(if hit.is_dir { t.accent } else { t.muted }),
                )
                .child(div().flex_none().max_w(relative(0.5)).truncate().child(SharedString::from(name)))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(t.faint).child(SharedString::from(folder)))
        });

        let footer = match (search.running, search.hits.len(), search.truncated) {
            (true, n, _) => Some(format!("{} {n}", s.searching)),
            (false, 0, _) if !search.input.text.trim().is_empty() => Some(s.no_results.to_string()),
            (false, n, true) => Some(format!("{n} · {}", s.more_results)),
            (false, n, false) if n > 0 => Some(format!("{n} {}", self.lang.items(n))),
            _ => None,
        };

        scrim("search-scrim", self.framed, t, cx).items_start().pt(px(72.)).child(
            dialog("search", t)
                .w(px(640.))
                .max_w(relative(0.9))
                .overflow_hidden()
                .child(field)
                .child(div().p_1().flex().flex_col().children(rows))
                .children(footer.map(|text| {
                    div()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(t.border)
                        .text_xs()
                        .text_color(t.faint)
                        .child(SharedString::from(text))
                })),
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
