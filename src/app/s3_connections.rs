//! Conexiones S3: cargarlas, explorarlas, añadirlas, editarlas y borrarlas.

use gpui::{AppContext, Context};

use super::{Explorer, Modal, connection_form::ConnectionForm, jobs::Notice};
use crate::{
    backend::Location,
    s3::{
        self,
        connection::{self, Credentials},
    },
};

impl Explorer {
    /// Lee el fichero de conexiones en background. Sin fichero: la conexión del sistema.
    pub(crate) fn load_s3_connections(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async { connection::load() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((connections, errors)) => {
                        this.set_connections(connections);
                        this.unlock_s3_secrets(cx);
                        if let Some(first) = errors.first() {
                            let message = format!("{} {first}", this.lang.t().s3_connections_error);
                            this.set_notice(Notice::Error(message), cx);
                        }
                    }
                    Err(error) => {
                        let message = format!("{} {error}", this.lang.t().s3_connections_error);
                        this.set_notice(Notice::Error(message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Rellena desde el llavero las claves secretas que no están en el fichero, y mete en el
    /// llavero las que sí lo están (ficheros de versiones anteriores), quitándolas del fichero.
    fn unlock_s3_secrets(&mut self, cx: &mut Context<Self>) {
        let pending: Vec<String> = self
            .s3_connections
            .iter()
            .filter(|c| matches!(&c.credentials, Credentials::Keys { secret_key, .. } if secret_key.is_empty()))
            .map(|c| c.name.clone())
            .collect();
        let migrate = self
            .s3_connections
            .iter()
            .any(|c| matches!(&c.credentials, Credentials::Keys { secret_key, .. } if !secret_key.is_empty()));
        if pending.is_empty() && !migrate {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for name in pending {
                match cx.update(|cx| cx.read_credentials(&connection::keychain_url(&name))).await {
                    Ok(Some((_, bytes))) => match connection::parse_keychain_secret(&bytes) {
                        Some(secret) => found.push((name, secret)),
                        None => missing.push(name),
                    },
                    Ok(None) | Err(_) => missing.push(name),
                }
            }
            this.update(cx, |this, cx| {
                let mut connections = this.s3_connections.clone();
                for (name, (secret, token)) in found {
                    if let Some(Credentials::Keys { secret_key, session_token, .. }) =
                        connections.iter_mut().find(|c| c.name == name).map(|c| &mut c.credentials)
                    {
                        *secret_key = secret;
                        *session_token = token;
                    }
                }
                if migrate {
                    this.persist_connections(connections, cx);
                } else {
                    this.set_connections(connections);
                }
                if let Some(first) = missing.first() {
                    this.set_notice(Notice::Error(format!("{} {first}", this.lang.t().s3_secret_missing)), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_connections(&mut self, connections: Vec<connection::Connection>) {
        s3::set_connections(connections.clone());
        self.s3_connections = connections;
    }

    pub fn open_connection(&mut self, name: String, cx: &mut Context<Self>) {
        self.navigate_to(Location::S3(s3::Location::Buckets { connection: name }), None, cx);
    }

    /// "Explorar Amazon S3": la primera conexión, o el formulario si no hay ninguna.
    pub fn browse_s3(&mut self, cx: &mut Context<Self>) {
        match self.s3_connections.first() {
            Some(first) => self.open_connection(first.name.clone(), cx),
            None => self.add_connection(cx),
        }
    }

    pub fn add_connection(&mut self, cx: &mut Context<Self>) {
        let taken = |name: &str| self.s3_connections.iter().any(|c| c.name == name);
        let name = crate::ops::unique_name_by("S3", true, None, taken);
        self.modal = Modal::Connection(ConnectionForm::new(None, name));
        self.menu = None;
        cx.notify();
    }

    pub fn edit_connection(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(existing) = self.s3_connections.iter().find(|c| c.name == name) else { return };
        self.modal = Modal::Connection(ConnectionForm::new(Some(existing), String::new()));
        self.menu = None;
        cx.notify();
    }

    pub fn edit_current_connection(&mut self, cx: &mut Context<Self>) {
        if let Location::S3(location) = &self.source {
            let name = location.connection().to_owned();
            self.edit_connection(&name, cx);
        }
    }

    pub fn save_connection(&mut self, cx: &mut Context<Self>) {
        let Modal::Connection(form) = &mut self.modal else { return };
        let others: Vec<&str> = self
            .s3_connections
            .iter()
            .map(|c| c.name.as_str())
            .filter(|name| Some(*name) != form.original.as_deref())
            .collect();
        let connection = match form.build(&others, self.lang.t()) {
            Ok(connection) => connection,
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        let original = form.original.clone();
        let mut connections = self.s3_connections.clone();
        match original.as_ref().and_then(|name| connections.iter().position(|c| &c.name == name)) {
            Some(index) => connections[index] = connection.clone(),
            None => connections.push(connection.clone()),
        }
        self.modal = Modal::None;
        self.persist_connections(connections, cx);
        // Si se estaba explorando esta conexión, seguir en ella (quizá con otro nombre o claves).
        let browsing = matches!(&self.source, Location::S3(l) if Some(l.connection()) == original.as_deref());
        if browsing || original.is_none() {
            self.open_connection(connection.name, cx);
        }
    }

    pub fn delete_connection(&mut self, cx: &mut Context<Self>) {
        let Modal::Connection(form) = &self.modal else { return };
        let Some(name) = form.original.clone() else {
            self.modal = Modal::None;
            cx.notify();
            return;
        };
        let connections = self.s3_connections.iter().filter(|c| c.name != name).cloned().collect();
        self.modal = Modal::None;
        self.persist_connections(connections, cx);
        if matches!(&self.source, Location::S3(l) if l.connection() == name) {
            self.navigate(self.cwd.clone(), None, cx);
        }
        cx.notify();
    }

    /// Aplica en memoria al momento; en background guarda los secretos en el llavero, borra las
    /// entradas que sobran y escribe el fichero (sin secretos, salvo los que el llavero no aceptó).
    fn persist_connections(&mut self, connections: Vec<connection::Connection>, cx: &mut Context<Self>) {
        let old = std::mem::take(&mut self.s3_connections);
        self.set_connections(connections.clone());
        cx.spawn(async move |this, cx| {
            let mut inline = Vec::new();
            for c in &connections {
                // Secreto vacío: no se pudo leer del llavero; lo que haya allí se deja como está.
                let Credentials::Keys { secret_key, session_token, .. } = &c.credentials else { continue };
                if secret_key.is_empty() {
                    continue;
                }
                let url = connection::keychain_url(&c.name);
                let secret = connection::keychain_secret(secret_key, session_token.as_deref());
                if cx.update(|cx| cx.write_credentials(&url, connection::KEYCHAIN_USER, secret.as_bytes())).await.is_err() {
                    inline.push(c.name.clone());
                }
            }
            for url in connection::stale_keychain_urls(&old, &connections) {
                let _ = cx.update(|cx| cx.delete_credentials(&url)).await;
            }
            let fallback = !inline.is_empty();
            let saved = cx.background_spawn(async move { connection::save(&connections, &inline) }).await;
            this.update(cx, |this, cx| {
                if let Err(error) = saved {
                    let message = format!("{} {error}", this.lang.t().s3_connections_error);
                    this.set_notice(Notice::Error(message), cx);
                } else if fallback {
                    this.set_notice(Notice::Error(this.lang.t().s3_secret_in_file.to_owned()), cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use crate::s3::connection;

    /// Las mismas llamadas que hace fex (vía la plataforma real de GPUI, no la de pruebas) contra
    /// el llavero del sistema: guardar, leer, sustituir (también con otra access key) y borrar.
    /// Necesita un Secret Service (GNOME Keyring o KWallet) desbloqueado en el bus de sesión:
    /// `cargo test --locked real_keychain -- --ignored`.
    #[test]
    #[ignore = "necesita un llavero real (Secret Service): ver README, Tests"]
    fn real_keychain_round_trip() {
        let platform = gpui_platform::current_platform(true);
        let name = format!("fex test {} ñ", std::process::id());
        let url = connection::keychain_url(&name);
        let read = || block_on(platform.read_credentials(&url)).expect("leer del llavero");
        let write = |secret: &str| {
            block_on(platform.write_credentials(&url, connection::KEYCHAIN_USER, secret.as_bytes())).expect("guardar en el llavero")
        };

        write(&connection::keychain_secret("s3cr#t/+= ñ€", Some("FwoGZXIvYXdz//token==")));
        let (_, bytes) = read().expect("lo guardado se encuentra");
        assert_eq!(
            connection::parse_keychain_secret(&bytes),
            Some(("s3cr#t/+= ñ€".into(), Some("FwoGZXIvYXdz//token==".into())))
        );

        // Cambiar las claves (p. ej. otra access key) sustituye la entrada: nunca quedan dos.
        for round in 0..5 {
            write(&format!("nueva-{round}"));
            let (_, bytes) = read().expect("sigue estando");
            assert_eq!(bytes, format!("nueva-{round}").into_bytes(), "se lee siempre la última");
        }

        // Un solo borrado basta: no queda ninguna entrada vieja.
        block_on(platform.delete_credentials(&url)).expect("borrar del llavero");
        assert!(read().is_none(), "borrada del todo");
    }
}
