//! Servidores SFTP y FTP: cargarlos, conectar, y resolver lo que haya que preguntar al
//! usuario (contraseña, huella de un servidor nuevo, FTP sin cifrar).
//!
//! Las contraseñas van al llavero del sistema (Secret Service en Linux, Llavero en macOS) con
//! la API de credenciales de GPUI, y a memoria mientras la app está abierta.

use std::io;

use gpui::{AppContext, Context};

use super::{Explorer, Modal, jobs::Notice, server_form::ServerForm};
use crate::{
    backend::Location,
    input::LineInput,
    remote::{
        self, Prompt, RemotePath,
        connection::{self, KeychainAction},
    },
};

/// Qué repetir cuando el usuario responde.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    /// Abrir la conexión desde la barra lateral.
    Open(String),
    /// Volver a listar donde se está.
    Reload,
    /// Montar una dirección de red (smb://…) con el sistema.
    Network(String),
}

pub struct PasswordPrompt {
    pub connection: String,
    pub input: LineInput,
    /// La anterior no valió.
    pub wrong: bool,
    /// Guardarla en el llavero (si no, se usa en esta sesión y se olvida la que hubiera).
    pub remember: bool,
    pub retry: Retry,
}

pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub key: String,
    pub retry: Retry,
}

impl Explorer {
    pub(super) fn load_servers(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async { connection::load() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((servers, errors)) => {
                        remote::set_connections(servers.clone());
                        this.servers = servers;
                        if let Some(first) = errors.first() {
                            this.set_notice(Notice::Error(format!("{} {first}", this.lang.t().servers_error)), cx);
                        }
                    }
                    Err(error) => this.set_notice(Notice::Error(format!("{} {error}", this.lang.t().servers_error)), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Abrir un servidor de la barra lateral. Si hace falta contraseña, primero el llavero.
    pub fn open_server(&mut self, name: String, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(server) = self.servers.iter().find(|s| s.name == name).cloned() else { return };
        if server.needs_password() && !remote::has_secret(&name) {
            self.from_keychain(server, Retry::Open(name), cx);
        } else {
            self.connect_server(name, cx);
        }
    }

    /// Conecta en background y entra en la carpeta inicial.
    fn connect_server(&mut self, name: String, cx: &mut Context<Self>) {
        self.connecting = Some(name.clone());
        self.set_notice(Notice::Info(self.lang.t().connecting), cx);
        let task = cx.background_spawn({
            let name = name.clone();
            async move { remote::start_path(&name) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.connecting = None;
                this.jobs.notice = None;
                match result {
                    Ok(path) => this.navigate_to(Location::Remote(RemotePath::new(&name, path)), None, cx),
                    Err(error) => this.remote_error(&error, Retry::Open(name), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lee la contraseña del llavero; si no está, la pide.
    fn from_keychain(&mut self, server: connection::Connection, retry: Retry, cx: &mut Context<Self>) {
        self.keychain_tried.insert(server.name.clone());
        let read = cx.read_credentials(&server.keychain_url());
        cx.spawn(async move |this, cx| {
            let found = read.await.ok().flatten().and_then(|(_, secret)| String::from_utf8(secret).ok());
            this.update(cx, |this, cx| match found {
                Some(secret) => {
                    remote::set_secret(&server.name, Some(secret));
                    this.retry(retry, cx);
                }
                None => this.ask_password(server.name, false, retry, cx),
            })
            .ok();
        })
        .detach();
    }

    fn ask_password(&mut self, connection: String, wrong: bool, retry: Retry, cx: &mut Context<Self>) {
        self.modal = Modal::ServerPassword(PasswordPrompt {
            connection,
            input: LineInput::new(String::new(), 0),
            wrong,
            remember: true,
            retry,
        });
        cx.notify();
    }

    /// Un error de un servidor: si es algo que el usuario puede resolver, se le pregunta.
    pub(crate) fn remote_error(&mut self, error: &io::Error, retry: Retry, cx: &mut Context<Self>) {
        match remote::as_prompt(error).cloned() {
            Some(Prompt::Password { connection, retry: wrong }) => {
                let server = self.servers.iter().find(|s| s.name == connection).cloned();
                match server {
                    Some(server) if !wrong && !self.keychain_tried.contains(&connection) => self.from_keychain(server, retry, cx),
                    _ => self.ask_password(connection, wrong, retry, cx),
                }
            }
            Some(Prompt::UnknownHost { host, port, fingerprint, key, .. }) => {
                self.modal = Modal::HostKey(HostKeyPrompt { host, port, fingerprint, key, retry });
                cx.notify();
            }
            Some(Prompt::PlainFtp { connection }) => {
                self.modal = Modal::PlainFtp(connection, retry);
                cx.notify();
            }
            None => {
                let message = format!("{}: {error}", self.lang.t().server_failed);
                self.set_notice(Notice::Error(message), cx);
            }
        }
    }

    fn retry(&mut self, retry: Retry, cx: &mut Context<Self>) {
        match retry {
            Retry::Open(name) => self.connect_server(name, cx),
            Retry::Reload => self.reload(Vec::new(), cx),
            Retry::Network(uri) => self.connect_network(uri, None, cx),
        }
    }

    /// `Enter` en el diálogo de contraseña: se usa ya y se guarda en el llavero.
    pub fn submit_server_password(&mut self, cx: &mut Context<Self>) {
        let Modal::ServerPassword(prompt) = std::mem::take(&mut self.modal) else { return };
        let secret = prompt.input.text.clone();
        if secret.is_empty() {
            self.modal = Modal::ServerPassword(prompt);
            return;
        }
        // Red montada por el sistema: el usuario va en la dirección (smb://ana@nas/…) o es el local.
        if let Retry::Network(uri) = &prompt.retry {
            let user = uri
                .split_once("://")
                .and_then(|(_, rest)| rest.split_once('@'))
                .map(|(user, _)| user.to_owned())
                .unwrap_or_else(|| std::env::var("USER").unwrap_or_default());
            let credentials = crate::network::Credentials { user, domain: None, password: secret };
            self.connect_network(uri.clone(), Some(credentials), cx);
            return;
        }
        remote::set_secret(&prompt.connection, Some(secret.clone()));
        if let Some(server) = self.servers.iter().find(|s| s.name == prompt.connection) {
            let url = server.keychain_url();
            let action = if prompt.remember {
                KeychainAction::Write { url, user: server.user(), secret }
            } else {
                KeychainAction::Delete { url }
            };
            self.run_keychain(vec![action], cx);
        }
        self.retry(prompt.retry, cx);
    }

    /// Aceptar la huella de un servidor nuevo: se apunta en `~/.ssh/known_hosts`.
    pub fn accept_host_key(&mut self, cx: &mut Context<Self>) {
        let Modal::HostKey(prompt) = std::mem::take(&mut self.modal) else { return };
        match remote::trust_host(&prompt.host, prompt.port, &prompt.key) {
            Ok(()) => self.retry(prompt.retry, cx),
            Err(error) => self.set_notice(Notice::Error(format!("known_hosts: {error}")), cx),
        }
    }

    /// Permitir FTP sin cifrar en esta conexión (queda guardado).
    pub fn allow_plain_ftp(&mut self, cx: &mut Context<Self>) {
        let Modal::PlainFtp(name, retry) = std::mem::take(&mut self.modal) else { return };
        if let Some(server) = self.servers.iter_mut().find(|s| s.name == name) {
            server.plain_ftp = true;
        }
        self.store_servers(cx);
        self.retry(retry, cx);
    }

    // ------------------------------------------------------------------ red ----

    /// Monta una dirección de red con el sistema y entra en ella. Si pide contraseña, la pide.
    pub fn connect_network(&mut self, uri: String, credentials: Option<crate::network::Credentials>, cx: &mut Context<Self>) {
        self.set_notice(Notice::Info(self.lang.t().connecting), cx);
        let task = cx.background_spawn({
            let uri = uri.clone();
            async move { crate::network::mount(&uri, credentials.as_ref()) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.jobs.notice = None;
                match result {
                    Ok(path) => this.navigate(path, None, cx),
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                        let wrong = this.keychain_tried.contains(&uri);
                        this.keychain_tried.insert(uri.clone());
                        this.ask_password(uri.clone(), wrong, Retry::Network(uri), cx);
                    }
                    Err(error) => {
                        let message = format!("{}: {error}", this.lang.t().server_failed);
                        this.set_notice(Notice::Error(message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Un sitio de "Red y dispositivos": si ya está montado se abre; si no, se monta.
    pub fn open_network_place(&mut self, place: crate::network::Place, cx: &mut Context<Self>) {
        match (place.path, place.uri) {
            (Some(path), _) => self.navigate(path, None, cx),
            (None, Some(uri)) => self.connect_network(uri, None, cx),
            (None, None) => {}
        }
    }

    // ------------------------------------------------------------ formulario ----

    pub fn add_server(&mut self, cx: &mut Context<Self>) {
        let taken = |name: &str| self.servers.iter().any(|s| s.name == name);
        let name = crate::ops::unique_name_by(self.lang.t().server_default_name, true, None, taken);
        self.modal = Modal::Server(ServerForm::new(None, name));
        self.menu = None;
        cx.notify();
    }

    pub fn edit_server(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(existing) = self.servers.iter().find(|s| s.name == name) else { return };
        self.modal = Modal::Server(ServerForm::new(Some(existing), String::new()));
        self.menu = None;
        cx.notify();
    }

    pub fn save_server(&mut self, cx: &mut Context<Self>) {
        let Modal::Server(form) = &mut self.modal else { return };
        // Un host de ~/.ssh/config con el mismo nombre se sustituye por la versión de fex.
        let replaces = form.original.clone().or_else(|| {
            form.from_ssh_config.then(|| form.input(super::server_form::Field::Name).text.trim().to_owned())
        });
        let others: Vec<&str> =
            self.servers.iter().map(|s| s.name.as_str()).filter(|name| Some(*name) != replaces.as_deref()).collect();
        let (server, password) = match form.build(&others, self.lang.t()) {
            Ok(built) => built,
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        let remember = form.remember;
        let old = self.servers.iter().find(|s| Some(&s.name) == replaces.as_ref()).cloned();
        let actions = connection::keychain_plan(old.as_ref(), &server, password.clone(), remember);
        // En memoria la contraseña sigue a la conexión aunque cambie de nombre.
        if let Some(old) = &old {
            remote::rename_secret(&old.name, &server.name);
        }
        if let Some(password) = password {
            remote::set_secret(&server.name, Some(password));
        }
        match self.servers.iter_mut().find(|s| Some(&s.name) == replaces.as_ref()) {
            Some(existing) => *existing = server.clone(),
            None => self.servers.push(server.clone()),
        }
        self.modal = Modal::None;
        self.store_servers(cx);
        self.run_keychain(actions, cx);
        cx.notify();
    }

    pub fn delete_server(&mut self, cx: &mut Context<Self>) {
        let Modal::Server(form) = &self.modal else { return };
        let Some(name) = form.original.clone() else { return };
        self.modal = Modal::None;
        if let Some(server) = self.servers.iter().find(|s| s.name == name) {
            let delete = cx.delete_credentials(&server.keychain_url());
            cx.background_spawn(async move { delete.await.ok() }).detach();
        }
        self.servers.retain(|s| s.name != name);
        remote::set_secret(&name, None);
        self.store_servers(cx);
        if matches!(&self.source, Location::Remote(location) if location.connection == name) {
            let home = self.home.clone().unwrap_or_else(|| "/".into());
            self.navigate(home, None, cx);
        }
        cx.notify();
    }

    /// Ejecuta en orden lo que hay que hacer en el llavero. Un fallo se avisa y no corta lo demás.
    fn run_keychain(&mut self, actions: Vec<KeychainAction>, cx: &mut Context<Self>) {
        if actions.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut failure = None;
            for action in actions {
                let result: gpui::Result<()> = match action {
                    KeychainAction::Write { url, user, secret } => {
                        cx.update(|cx| cx.write_credentials(&url, &user, secret.as_bytes())).await
                    }
                    KeychainAction::Delete { url } => cx.update(|cx| cx.delete_credentials(&url)).await,
                    KeychainAction::Move { from, to, user } => match cx.update(|cx| cx.read_credentials(&from)).await {
                        Ok(Some((_, secret))) => match cx.update(|cx| cx.write_credentials(&to, &user, &secret)).await {
                            // La vieja solo se borra si la nueva quedó guardada.
                            Ok(()) => cx.update(|cx| cx.delete_credentials(&from)).await,
                            Err(error) => Err(error),
                        },
                        Ok(None) => Ok(()),
                        Err(error) => Err(error),
                    },
                };
                if let Err(error) = result {
                    failure.get_or_insert(error);
                }
            }
            if let Some(error) = failure {
                this.update(cx, |this, cx| {
                    let message = format!("{}: {error}", this.lang.t().keychain_failed);
                    this.set_notice(Notice::Error(message), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Guarda en disco (en background) y avisa a la capa remota.
    fn store_servers(&mut self, cx: &mut Context<Self>) {
        remote::set_connections(self.servers.clone());
        let servers = self.servers.clone();
        let task = cx.background_spawn(async move { connection::save(&servers) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                this.update(cx, |this, cx| {
                    this.set_notice(Notice::Error(format!("{} {error}", this.lang.t().servers_error)), cx);
                })
                .ok();
            }
        })
        .detach();
    }
}
