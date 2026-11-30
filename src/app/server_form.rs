//! Formulario para añadir o editar un servidor SFTP/FTP. Lógica pura (sin GPUI): campos, foco,
//! teclado y validación. El render vive en `view/server.rs`.
//!
//! La contraseña no se guarda en el fichero: si se escribe, va al llavero del sistema.

use crate::{
    i18n::Strings,
    input::{InputResult, LineInput},
    remote::connection::{Auth, Connection, Protocol},
    s3::connection::expand_home,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Name,
    Host,
    Port,
    User,
    Password,
    KeyFile,
    Path,
    CaFile,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Text(Field),
    Protocol,
    Auth,
    PlainFtp,
    /// Guardar la contraseña en el llavero.
    Remember,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuthChoice {
    /// SFTP: ssh-agent y claves de ~/.ssh.
    Auto,
    Key,
    Password,
    Anonymous,
}

pub enum Outcome {
    Continue,
    Save,
    Cancel,
}

pub struct ServerForm {
    pub original: Option<String>,
    pub protocol: Protocol,
    pub auth: AuthChoice,
    pub plain_ftp: bool,
    /// Guardar la contraseña en el llavero. Desmarcado: se olvida la que hubiera.
    pub remember: bool,
    /// Viene de ~/.ssh/config: al guardar pasa a ser una conexión de fex con el mismo nombre.
    pub from_ssh_config: bool,
    inputs: Vec<(Field, LineInput)>,
    pub focus: usize,
    pub error: Option<String>,
}

const FIELDS: [Field; 8] =
    [Field::Name, Field::Host, Field::Port, Field::User, Field::Password, Field::KeyFile, Field::Path, Field::CaFile];

impl ServerForm {
    pub fn new(existing: Option<&Connection>, suggested_name: String) -> Self {
        let value = |field: Field| -> String {
            let Some(c) = existing else {
                return if field == Field::Name { suggested_name.clone() } else { String::new() };
            };
            match field {
                Field::Name => c.name.clone(),
                Field::Host => c.host.clone(),
                Field::Port => c.port.map(|p| p.to_string()).unwrap_or_default(),
                Field::User => c.user.clone().unwrap_or_default(),
                Field::KeyFile => match &c.auth {
                    Auth::Key(path) => path.to_string_lossy().into_owned(),
                    _ => String::new(),
                },
                Field::Path => c.path.clone().unwrap_or_default(),
                Field::CaFile => c.ca_file.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                Field::Password => String::new(),
            }
        };
        let mut inputs: Vec<_> = FIELDS.iter().map(|&f| (f, LineInput::new(value(f), 0))).collect();
        inputs[0].1.select_all();
        let protocol = existing.map_or(Protocol::Sftp, |c| c.protocol);
        let auth = match existing.map(|c| &c.auth) {
            Some(Auth::Key(_)) => AuthChoice::Key,
            Some(Auth::Password) => AuthChoice::Password,
            Some(Auth::Anonymous) => AuthChoice::Anonymous,
            Some(Auth::Auto) | None if protocol == Protocol::Ftp => AuthChoice::Password,
            Some(Auth::Auto) | None => AuthChoice::Auto,
        };
        Self {
            original: existing.filter(|c| !c.from_ssh_config).map(|c| c.name.clone()),
            protocol,
            auth,
            plain_ftp: existing.is_some_and(|c| c.plain_ftp),
            remember: true,
            from_ssh_config: existing.is_some_and(|c| c.from_ssh_config),
            inputs,
            focus: 0,
            error: None,
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Text(Field::Name), Row::Protocol, Row::Text(Field::Host), Row::Text(Field::Port), Row::Text(Field::User), Row::Auth];
        match self.auth {
            AuthChoice::Key => rows.extend([Row::Text(Field::KeyFile), Row::Text(Field::Password), Row::Remember]),
            AuthChoice::Password => rows.extend([Row::Text(Field::Password), Row::Remember]),
            AuthChoice::Auto | AuthChoice::Anonymous => {}
        }
        rows.push(Row::Text(Field::Path));
        if self.protocol == Protocol::Ftp {
            rows.extend([Row::PlainFtp, Row::Text(Field::CaFile)]);
        }
        rows
    }

    pub fn focused(&self) -> Row {
        let rows = self.rows();
        rows[self.focus.min(rows.len() - 1)]
    }

    pub fn input(&self, field: Field) -> &LineInput {
        &self.inputs.iter().find(|(f, _)| *f == field).expect("todos los campos existen").1
    }

    fn input_mut(&mut self, field: Field) -> &mut LineInput {
        &mut self.inputs.iter_mut().find(|(f, _)| *f == field).expect("todos los campos existen").1
    }

    fn value(&self, field: Field) -> Option<String> {
        Some(self.input(field).text.trim().to_owned()).filter(|v| !v.is_empty())
    }

    pub fn move_focus(&mut self, delta: isize) {
        let count = self.rows().len() as isize;
        self.focus = (self.focus as isize + delta).rem_euclid(count) as usize;
        if let Row::Text(field) = self.focused() {
            self.input_mut(field).select_all();
        }
    }

    pub fn focus_row(&mut self, row: Row) {
        if let Some(index) = self.rows().iter().position(|r| *r == row) {
            self.focus = index;
        }
    }

    /// Las opciones de autenticación según el protocolo.
    fn auth_choices(&self) -> &'static [AuthChoice] {
        match self.protocol {
            Protocol::Sftp => &[AuthChoice::Auto, AuthChoice::Key, AuthChoice::Password],
            Protocol::Ftp => &[AuthChoice::Password, AuthChoice::Anonymous],
        }
    }

    /// Protocolo y autenticación cambian con un clic o Espacio; FTP plano es un interruptor.
    pub fn toggle(&mut self, row: Row) {
        match row {
            Row::Protocol => {
                self.protocol = if self.protocol == Protocol::Sftp { Protocol::Ftp } else { Protocol::Sftp };
                if !self.auth_choices().contains(&self.auth) {
                    self.auth = self.auth_choices()[0];
                }
            }
            Row::Auth => {
                let choices = self.auth_choices();
                let index = choices.iter().position(|c| *c == self.auth).unwrap_or(0);
                self.auth = choices[(index + 1) % choices.len()];
            }
            Row::PlainFtp => self.plain_ftp = !self.plain_ftp,
            Row::Remember => self.remember = !self.remember,
            Row::Text(_) => {}
        }
        self.focus_row(row);
    }

    pub fn insert(&mut self, text: &str) {
        if let Row::Text(field) = self.focused() {
            self.input_mut(field).insert(text.lines().next().unwrap_or(""));
        }
    }

    pub fn select_all(&mut self) {
        if let Row::Text(field) = self.focused() {
            self.input_mut(field).select_all();
        }
    }

    pub fn key(&mut self, key: &str, shift: bool, ch: Option<&str>, ctrl: bool) -> Outcome {
        let row = self.focused();
        match key {
            "tab" => self.move_focus(if shift { -1 } else { 1 }),
            "down" => self.move_focus(1),
            "up" => self.move_focus(-1),
            "enter" => return Outcome::Save,
            "escape" => return Outcome::Cancel,
            "space" if !matches!(row, Row::Text(_)) => self.toggle(row),
            _ => {
                if let Row::Text(field) = row
                    && let InputResult::Cancel = self.input_mut(field).key(key, ch, ctrl)
                {
                    return Outcome::Cancel;
                }
            }
        }
        self.error = None;
        Outcome::Continue
    }

    /// Valida y construye la conexión, y la contraseña escrita (si hay) para el llavero.
    pub fn build(&self, others: &[&str], s: &Strings) -> Result<(Connection, Option<String>), String> {
        let name = self.value(Field::Name).ok_or_else(|| s.s3_name_required.to_owned())?;
        if name.contains(['[', ']']) {
            return Err(s.s3_name_required.to_owned());
        }
        if others.contains(&name.as_str()) {
            return Err(format!("{}: {name}", s.s3_name_taken));
        }
        let host = self.value(Field::Host).ok_or_else(|| s.server_host_required.to_owned())?;
        let port = match self.value(Field::Port) {
            None => None,
            Some(port) => Some(port.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| s.server_port_invalid.to_owned())?),
        };
        let auth = match self.auth {
            AuthChoice::Auto => Auth::Auto,
            AuthChoice::Password => Auth::Password,
            AuthChoice::Anonymous => Auth::Anonymous,
            AuthChoice::Key => Auth::Key(expand_home(&self.value(Field::KeyFile).ok_or_else(|| s.server_key_required.to_owned())?)),
        };
        let ftp = self.protocol == Protocol::Ftp;
        let connection = Connection {
            name,
            protocol: self.protocol,
            host,
            port,
            user: self.value(Field::User),
            auth,
            path: self.value(Field::Path),
            plain_ftp: ftp && self.plain_ftp,
            ca_file: self.value(Field::CaFile).filter(|_| ftp).map(|p| expand_home(&p)),
            from_ssh_config: false,
        };
        let password = matches!(self.auth, AuthChoice::Password | AuthChoice::Key).then(|| self.input(Field::Password).text.clone());
        Ok((connection, password.filter(|p| !p.is_empty())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    fn type_text(form: &mut ServerForm, text: &str) {
        form.select_all();
        form.insert(text);
    }

    #[test]
    fn builds_sftp_and_ftp_connections() {
        let s = Lang::En.t();
        let mut form = ServerForm::new(None, "Servidor".into());
        type_text(&mut form, "nas");
        assert!(form.build(&[], s).unwrap_err().contains(s.server_host_required));
        form.focus_row(Row::Text(Field::Host));
        type_text(&mut form, "nas.local");
        form.focus_row(Row::Text(Field::Port));
        type_text(&mut form, "0");
        assert_eq!(form.build(&[], s).unwrap_err(), s.server_port_invalid);
        type_text(&mut form, "2222");
        // Auto → clave: pide la ruta.
        form.toggle(Row::Auth);
        assert_eq!(form.auth, AuthChoice::Key);
        assert_eq!(form.build(&[], s).unwrap_err(), s.server_key_required);
        form.focus_row(Row::Text(Field::KeyFile));
        type_text(&mut form, "/k/id");
        let (c, password) = form.build(&["otro"], s).unwrap();
        assert_eq!((c.name.as_str(), c.host.as_str(), c.port(), c.auth.clone()), ("nas", "nas.local", 2222, Auth::Key("/k/id".into())));
        assert_eq!(password, None);

        // A FTP: la autenticación pasa a contraseña y aparecen FTP plano y CA.
        form.toggle(Row::Protocol);
        assert_eq!(form.auth, AuthChoice::Password);
        assert!(form.rows().contains(&Row::PlainFtp));
        form.focus_row(Row::Text(Field::Password));
        type_text(&mut form, "s3cr3t");
        form.toggle(Row::PlainFtp);
        let (c, password) = form.build(&[], s).unwrap();
        assert_eq!((c.protocol, c.auth.clone(), c.plain_ftp), (Protocol::Ftp, Auth::Password, true));
        assert_eq!(password.as_deref(), Some("s3cr3t"));
        assert!(form.remember, "recordar viene marcado");
        form.toggle(Row::Remember);
        assert!(!form.remember && form.rows().contains(&Row::Remember));
        assert_eq!(form.build(&["nas"], s).unwrap_err(), format!("{}: nas", s.s3_name_taken));
    }

    #[test]
    fn editing_keeps_values_and_never_shows_the_password() {
        let mut existing = Connection::new("web", Protocol::Ftp);
        existing.host = "ftp.example.com".into();
        existing.user = Some("ana".into());
        existing.path = Some("/www".into());
        let form = ServerForm::new(Some(&existing), String::new());
        assert!(form.input(Field::Password).text.is_empty());
        let (built, password) = form.build(&[], Lang::Es.t()).unwrap();
        assert_eq!(built, existing);
        assert_eq!(password, None);
    }
}
