//! Diálogos de servidores SFTP/FTP: añadir o editar, contraseña, huella de un servidor nuevo y
//! permiso para FTP sin cifrar.

use gpui::{ClickEvent, Context, Div, FontFeatures, FontWeight, SharedString, Stateful, div, prelude::*, px, relative};

use super::{
    Explorer,
    connection::{switch, text_box},
    overlays::{button, dialog, filled_button, scrim},
    text_field::TextField,
};
use crate::{
    app::{
        Modal,
        server_form::{AuthChoice, Field, Row, ServerForm},
        servers::{HostKeyPrompt, PasswordPrompt},
    },
    i18n::Strings,
    icons::Icon,
    remote::Protocol,
    theme::Theme,
};

const LABEL_W: f32 = 150.;

fn label(field: Field, protocol: Protocol, s: &Strings) -> (&'static str, Option<&'static str>) {
    match field {
        Field::Name => (s.server_name, None),
        Field::Host => (s.server_host, Some("nas.local")),
        Field::Port => (s.server_port, Some(if protocol == Protocol::Sftp { "22" } else { "21" })),
        Field::User => (s.server_user, Some(s.s3_optional)),
        Field::Password => (s.server_password, Some(s.s3_optional)),
        Field::KeyFile => (s.server_key_file, Some("~/.ssh/id_ed25519")),
        Field::Path => (s.server_path, Some(s.server_path_hint)),
        Field::CaFile => (s.server_ca_file, Some(s.s3_optional)),
    }
}

fn auth_label(auth: AuthChoice, s: &Strings) -> &'static str {
    match auth {
        AuthChoice::Auto => s.auth_auto,
        AuthChoice::Key => s.auth_key,
        AuthChoice::Password => s.auth_password,
        AuthChoice::Anonymous => s.auth_anonymous,
    }
}

/// Botones segmentados para elegir una opción.
fn segments(options: &[(&'static str, bool)], focused: bool, t: &Theme) -> Div {
    div()
        .flex()
        .gap_1()
        .p(px(2.))
        .rounded_md()
        .border_1()
        .border_color(if focused { t.accent } else { gpui::transparent_black().into() })
        .bg(t.control)
        .children(options.iter().map(|(text, on)| {
            div()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .when(*on, |d| d.bg(t.bg).text_color(t.text).font_weight(FontWeight::MEDIUM))
                .when(!*on, |d| d.text_color(t.muted))
                .child(*text)
        }))
}

impl Explorer {
    pub(super) fn render_server_form(&self, form: &ServerForm, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let focused = form.focused();
        let rows = form.rows().into_iter().map(|row| {
            let is_focused = row == focused;
            let (title, control): (&'static str, gpui::AnyElement) = match row {
                Row::Text(field) => {
                    let (title, placeholder) = label(field, form.protocol, s);
                    let secret = field == Field::Password;
                    (title, text_box(form.input(field), is_focused, secret, placeholder, t).into_any_element())
                }
                Row::Protocol => (
                    s.server_protocol,
                    segments(&[("SFTP", form.protocol == Protocol::Sftp), ("FTP / FTPS", form.protocol == Protocol::Ftp)], is_focused, t)
                        .into_any_element(),
                ),
                Row::Auth => {
                    let choices: &[AuthChoice] = match form.protocol {
                        Protocol::Sftp => &[AuthChoice::Auto, AuthChoice::Key, AuthChoice::Password],
                        Protocol::Ftp => &[AuthChoice::Password, AuthChoice::Anonymous],
                    };
                    let options: Vec<_> = choices.iter().map(|c| (auth_label(*c, s), *c == form.auth)).collect();
                    (s.server_auth, segments(&options, is_focused, t).into_any_element())
                }
                Row::PlainFtp => (
                    s.server_plain_ftp,
                    switch(form.plain_ftp, is_focused, s.server_plain_ftp_on, t).into_any_element(),
                ),
                Row::Remember => ("", switch(form.remember, is_focused, s.remember_password, t).into_any_element()),
            };
            div()
                .id(SharedString::from(format!("server-form-{row:?}")))
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Modal::Server(form) = &mut this.modal {
                        match row {
                            Row::Text(_) => form.focus_row(row),
                            _ => form.toggle(row),
                        }
                        cx.notify();
                    }
                }))
                .child(div().w(px(LABEL_W)).flex_none().text_color(t.muted).child(title))
                .child(control)
        });
        let title = if form.original.is_some() { s.server_edit } else { s.server_add };
        scrim("server-scrim", self.framed, t, cx).child(
            dialog("server-form", t)
                .w(px(580.))
                .max_w(relative(0.95))
                .p_5()
                .gap_2p5()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(rows)
                .when_some(form.error.clone(), |d, error| d.child(div().pt_1().text_color(t.error).child(error)))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(form.original.is_some(), |d| {
                            d.child(
                                button("server-delete", s.s3_delete, t)
                                    .text_color(t.error)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delete_server(cx))),
                            )
                        })
                        .child(div().flex_1())
                        .child(button("server-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("server-save", s.s3_save, t.accent)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_server(cx))),
                        ),
                ),
        )
    }

    pub(super) fn render_password_prompt(&self, prompt: &PasswordPrompt, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let server = self.servers.iter().find(|server| server.name == prompt.connection);
        let who = server.map(|server| server.summary()).unwrap_or_else(|| prompt.connection.clone());
        let field = TextField::new(cx.entity(), &prompt.input, t.text_selection, t.accent).masked();
        scrim("password-scrim", self.framed, t, cx).child(
            dialog("password", t)
                .w(px(420.))
                .max_w(relative(0.95))
                .p_5()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::Globe.el(16.).text_color(t.accent))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(s.password_title)),
                )
                .child(div().text_color(t.muted).truncate().child(SharedString::from(who)))
                .child(
                    super::text_field::field_box(s.password_title, None, cx)
                        .h(px(32.))
                        .px_2()
                        .flex()
                        .items_center()
                        .cursor_text()
                        .rounded_md()
                        .border_1()
                        .border_color(if prompt.wrong { t.error } else { t.accent })
                        .bg(t.path_bg)
                        .child(field),
                )
                .when(prompt.wrong, |d| d.child(div().text_xs().text_color(t.error).child(s.password_wrong)))
                .child(
                    div()
                        .id("password-remember")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Modal::ServerPassword(prompt) = &mut this.modal {
                                prompt.remember = !prompt.remember;
                                cx.notify();
                            }
                        }))
                        .child(switch(prompt.remember, false, s.remember_password, t)),
                )
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("password-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("password-ok", s.connect, t.accent)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit_server_password(cx))),
                        ),
                ),
        )
    }

    pub(super) fn render_host_key(&self, prompt: &HostKeyPrompt, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let host = if prompt.port == 22 { prompt.host.clone() } else { format!("{}:{}", prompt.host, prompt.port) };
        let mono = FontFeatures::default();
        scrim("hostkey-scrim", self.framed, t, cx).child(
            dialog("hostkey", t)
                .w(px(520.))
                .max_w(relative(0.95))
                .p_5()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::Alert.el(18.).text_color(t.accent))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(s.host_key_title)),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(SharedString::from(host)))
                .child(div().text_color(t.muted).child(s.host_key_body))
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(t.control)
                        .font_family("monospace")
                        .font_features(mono)
                        .text_sm()
                        .child(SharedString::from(prompt.fingerprint.clone())),
                )
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("hostkey-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("hostkey-trust", s.trust_host, t.accent)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.accept_host_key(cx))),
                        ),
                ),
        )
    }

    pub(super) fn render_plain_ftp(&self, connection: &str, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        scrim("plainftp-scrim", self.framed, t, cx).child(
            dialog("plainftp", t)
                .w(px(460.))
                .max_w(relative(0.95))
                .p_5()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::Alert.el(18.).text_color(t.error))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(s.plain_ftp_title)),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(SharedString::from(connection.to_owned())))
                .child(div().text_color(t.muted).child(s.plain_ftp_body))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("plainftp-cancel", s.cancel, t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.modal = Modal::None;
                            cx.notify();
                        })))
                        .child(
                            filled_button("plainftp-allow", s.allow_plain_ftp, t.danger_bg)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.allow_plain_ftp(cx))),
                        ),
                ),
        )
    }
}
