//! i18n mínimo: tablas estáticas, sin dependencias ni carga de ficheros (coste de arranque cero).
//! Para muchos idiomas o plurales complejos, migrar a Fluent (`fluent-bundle`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Es,
    Ca,
    En,
}

impl Lang {
    /// Orden de precedencia POSIX: LC_ALL > LC_MESSAGES > LANG; luego LANGUAGE (lista ":").
    pub fn detect() -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .flat_map(|v| v.split(':').map(str::to_owned).collect::<Vec<_>>())
            .find_map(|v| Self::parse(&v))
            .unwrap_or(Lang::En)
    }

    pub fn parse(s: &str) -> Option<Self> {
        let code = s.split(['_', '.', '@', '-']).next()?.to_ascii_lowercase();
        match code.as_str() {
            "es" => Some(Lang::Es),
            "ca" => Some(Lang::Ca),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Lang::Es => Lang::Ca,
            Lang::Ca => Lang::En,
            Lang::En => Lang::Es,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "ES",
            Lang::Ca => "CA",
            Lang::En => "EN",
        }
    }

    pub fn t(self) -> &'static Strings {
        match self {
            Lang::Es => &ES,
            Lang::Ca => &CA,
            Lang::En => &EN,
        }
    }

    /// Fecha relativa con plurales correctos por idioma.
    /// Espacio libre del disco: "120.5 GB libres".
    pub fn free(self, size: &str) -> String {
        match self {
            Lang::Es => format!("{size} libres"),
            Lang::Ca => format!("{size} lliures"),
            Lang::En => format!("{size} free"),
        }
    }

    /// "3 operaciones en curso"
    pub fn running_jobs(self, n: usize) -> String {
        match self {
            Lang::Es => format!("{n} operaciones en curso"),
            Lang::Ca => format!("{n} operacions en curs"),
            Lang::En => format!("{n} operations running"),
        }
    }

    /// Tiempo restante de un trabajo: "quedan 2 min".
    pub fn remaining(self, secs: u64) -> String {
        let span = match secs {
            0..60 => format!("{} s", secs.max(1)),
            60..3600 => format!("{} min", secs.div_ceil(60)),
            _ => format!("{} h {} min", secs / 3600, (secs % 3600) / 60),
        };
        match self {
            Lang::Es => format!("quedan {span}"),
            Lang::Ca => format!("en queden {span}"),
            Lang::En => format!("{span} left"),
        }
    }

    pub fn age(self, secs: u64) -> String {
        let (n, unit) = match secs {
            0..60 => return self.t().now.into(),
            60..3600 => (secs / 60, Unit::Min),
            3600..86400 => (secs / 3600, Unit::Hour),
            86400..172_800 => return self.t().yesterday.into(),
            172_800..2_592_000 => (secs / 86400, Unit::Day),
            2_592_000..31_536_000 => (secs / 2_592_000, Unit::Month),
            _ => (secs / 31_536_000, Unit::Year),
        };
        let one = n == 1;
        match self {
            Lang::Es => {
                let u = match unit {
                    Unit::Min => "min",
                    Unit::Hour => "h",
                    Unit::Day => if one { "día" } else { "días" },
                    Unit::Month => if one { "mes" } else { "meses" },
                    Unit::Year => if one { "año" } else { "años" },
                };
                format!("Hace {n} {u}")
            }
            Lang::Ca => {
                let u = match unit {
                    Unit::Min => "min",
                    Unit::Hour => "h",
                    Unit::Day => if one { "dia" } else { "dies" },
                    Unit::Month => if one { "mes" } else { "mesos" },
                    Unit::Year => if one { "any" } else { "anys" },
                };
                format!("Fa {n} {u}")
            }
            Lang::En => {
                let u = match unit {
                    Unit::Min => "min",
                    Unit::Hour => "h",
                    Unit::Day => if one { "day" } else { "days" },
                    Unit::Month => if one { "month" } else { "months" },
                    Unit::Year => if one { "year" } else { "years" },
                };
                format!("{n} {u} ago")
            }
        }
    }
}

impl Lang {
    /// "Copiando 3 elementos…"
    pub fn busy(self, op: crate::ops::Op, n: usize) -> String {
        use crate::ops::Op::*;
        let items = self.items(n);
        match self {
            Lang::Es => format!("{} {n} {items}…", match op { Copy => "Copiando", Move => "Moviendo", Trash => "Enviando a la papelera", Delete => "Eliminando" }),
            Lang::Ca => format!("{} {n} {items}…", match op { Copy => "S'estan copiant", Move => "S'estan movent", Trash => "S'estan enviant a la paperera", Delete => "S'estan eliminant" }),
            Lang::En => format!("{} {n} {items}…", match op { Copy => "Copying", Move => "Moving", Trash => "Moving to Trash", Delete => "Deleting" }),
        }
    }

    /// "3 elementos copiados"
    pub fn done(self, op: crate::ops::Op, n: usize) -> String {
        use crate::ops::Op::*;
        let one = n == 1;
        let items = self.items(n);
        match self {
            Lang::Es => {
                let v = match op { Copy => "copiado", Move => "movido", Trash => "enviado a la papelera", Delete => "eliminado" };
                let v = if one { v.to_string() } else { v.replacen("do", "dos", 1) };
                format!("{n} {items} {v}")
            }
            Lang::Ca => {
                let v = match (op, one) {
                    (Copy, true) => "copiat", (Copy, false) => "copiats",
                    (Move, true) => "mogut", (Move, false) => "moguts",
                    (Trash, true) => "enviat a la paperera", (Trash, false) => "enviats a la paperera",
                    (Delete, true) => "eliminat", (Delete, false) => "eliminats",
                };
                format!("{n} {items} {v}")
            }
            Lang::En => {
                let v = match op { Copy => "Copied", Move => "Moved", Trash => "Moved to Trash:", Delete => "Deleted" };
                format!("{v} {n} {items}")
            }
        }
    }

    pub fn items(self, n: usize) -> &'static str {
        match (self, n == 1) {
            (Lang::Es, true) => "elemento",
            (Lang::Es, false) => "elementos",
            (Lang::Ca, true) => "element",
            (Lang::Ca, false) => "elements",
            (Lang::En, true) => "item",
            (Lang::En, false) => "items",
        }
    }

    pub fn confirm_delete(self, n: usize) -> String {
        let items = self.items(n);
        match self {
            Lang::Es => format!("¿Eliminar permanentemente {n} {items}?"),
            Lang::Ca => format!("Vols eliminar permanentment {n} {items}?"),
            Lang::En => format!("Permanently delete {n} {items}?"),
        }
    }

    /// Título del diálogo de conflictos: uno con nombre, varios con número.
    pub fn conflict_title(self, names: &[String]) -> String {
        match (self, names) {
            (Lang::Es, [name]) => format!("Ya existe «{name}» en el destino"),
            (Lang::Ca, [name]) => format!("Ja existeix «{name}» a la destinació"),
            (Lang::En, [name]) => format!("“{name}” already exists here"),
            (Lang::Es, _) => format!("{} elementos ya existen en el destino", names.len()),
            (Lang::Ca, _) => format!("{} elements ja existeixen a la destinació", names.len()),
            (Lang::En, _) => format!("{} items already exist here", names.len()),
        }
    }

    pub fn exists(self, name: &str) -> String {
        match self {
            Lang::Es => format!("Ya existe «{name}»"),
            Lang::Ca => format!("Ja existeix «{name}»"),
            Lang::En => format!("“{name}” already exists"),
        }
    }

    pub fn undo_label(self, k: crate::undo::UndoKind) -> &'static str {
        use crate::undo::UndoKind::*;
        match (self, k) {
            (Lang::Es, Copy) => "copiar",
            (Lang::Es, Move) => "mover",
            (Lang::Es, Rename) => "cambiar nombre",
            (Lang::Es, NewFolder) => "nueva carpeta",
            (Lang::Es, NewFile) => "nuevo archivo",
            (Lang::Es, Trash) => "mover a la papelera",
            (Lang::Es, Compress) => "comprimir",
            (Lang::Es, Extract) => "extraer",
            (Lang::Ca, Copy) => "copiar",
            (Lang::Ca, Move) => "moure",
            (Lang::Ca, Rename) => "canviar el nom",
            (Lang::Ca, NewFolder) => "carpeta nova",
            (Lang::Ca, NewFile) => "fitxer nou",
            (Lang::Ca, Trash) => "moure a la paperera",
            (Lang::Ca, Compress) => "comprimir",
            (Lang::Ca, Extract) => "extreure",
            (Lang::En, Copy) => "copy",
            (Lang::En, Move) => "move",
            (Lang::En, Rename) => "rename",
            (Lang::En, NewFolder) => "new folder",
            (Lang::En, NewFile) => "new file",
            (Lang::En, Trash) => "move to Trash",
            (Lang::En, Compress) => "compress",
            (Lang::En, Extract) => "extract",
        }
    }

    /// "Deshecho: mover a la papelera"
    pub fn undone(self, k: crate::undo::UndoKind) -> String {
        let l = self.undo_label(k);
        match self {
            Lang::Es => format!("Deshecho: {l}"),
            Lang::Ca => format!("Desfet: {l}"),
            Lang::En => format!("Undid {l}"),
        }
    }

    pub fn redone(self, k: crate::undo::UndoKind) -> String {
        let l = self.undo_label(k);
        match self {
            Lang::Es => format!("Rehecho: {l}"),
            Lang::Ca => format!("Refet: {l}"),
            Lang::En => format!("Redid {l}"),
        }
    }

    /// "3 archivos, 2 carpetas" (contenido de una carpeta en Propiedades).
    pub fn contents(self, files: u64, folders: u64) -> String {
        let (file, files_word, folder, folders_word) = match self {
            Lang::Es => ("archivo", "archivos", "carpeta", "carpetas"),
            Lang::Ca => ("fitxer", "fitxers", "carpeta", "carpetes"),
            Lang::En => ("file", "files", "folder", "folders"),
        };
        let f = if files == 1 { file } else { files_word };
        let d = if folders == 1 { folder } else { folders_word };
        format!("{files} {f}, {folders} {d}")
    }

    /// "(2 sin acceso)": entradas que no se pudieron leer al sumar tamaños.
    pub fn unreadable(self, n: u64) -> String {
        match self {
            Lang::Es => format!(" ({n} sin acceso)"),
            Lang::Ca => format!(" ({n} sense accés)"),
            Lang::En => format!(" ({n} unreadable)"),
        }
    }

    /// "3: comando desconocido «x»", en el idioma de la interfaz.
    pub fn keymap_line_error(self, error: &crate::app::bindings::LineError) -> String {
        use crate::app::bindings::LineError::*;
        match (self, error) {
            (Lang::Es, MissingEquals { line, text }) => format!("{line}: falta «=» en «{text}»"),
            (Lang::Ca, MissingEquals { line, text }) => format!("{line}: falta «=» a «{text}»"),
            (Lang::En, MissingEquals { line, text }) => format!("{line}: missing “=” in “{text}”"),
            (Lang::Es, UnknownCommand { line, id }) => format!("{line}: comando desconocido «{id}»"),
            (Lang::Ca, UnknownCommand { line, id }) => format!("{line}: ordre desconeguda «{id}»"),
            (Lang::En, UnknownCommand { line, id }) => format!("{line}: unknown command “{id}”"),
            (Lang::Es, InvalidShortcut { line, keys }) => format!("{line}: atajo no válido «{}»", keys.join(", ")),
            (Lang::Ca, InvalidShortcut { line, keys }) => format!("{line}: drecera no vàlida «{}»", keys.join(", ")),
            (Lang::En, InvalidShortcut { line, keys }) => format!("{line}: invalid shortcut “{}”", keys.join(", ")),
        }
    }

    pub fn more_errors(self, n: usize) -> String {
        match self {
            Lang::Es => format!(" (y {n} errores más)"),
            Lang::Ca => format!(" (i {n} errors més)"),
            Lang::En => format!(" (and {n} more errors)"),
        }
    }
}

enum Unit {
    Min,
    Hour,
    Day,
    Month,
    Year,
}

pub struct Strings {
    pub aws_profile: &'static str,
    pub download: &'static str,
    pub download_destination: &'static str,
    pub downloading: &'static str,
    pub downloaded: &'static str,
    pub retry: &'static str,
    pub places: &'static str,
    pub pins: &'static str,
    pub pin_folder: &'static str,
    pub unpin_folder: &'static str,
    pub no_pins: &'static str,
    pub pin_error: &'static str,
    pub disks: &'static str,
    pub no_disks: &'static str,
    pub servers: &'static str,
    pub no_servers: &'static str,
    pub server_add: &'static str,
    pub server_edit: &'static str,
    pub server_default_name: &'static str,
    pub server_name: &'static str,
    pub server_protocol: &'static str,
    pub server_host: &'static str,
    pub server_port: &'static str,
    pub server_user: &'static str,
    pub server_auth: &'static str,
    pub auth_auto: &'static str,
    pub auth_key: &'static str,
    pub auth_password: &'static str,
    pub auth_anonymous: &'static str,
    pub server_key_file: &'static str,
    pub server_password: &'static str,
    pub server_path: &'static str,
    pub server_path_hint: &'static str,
    pub server_plain_ftp: &'static str,
    pub server_plain_ftp_on: &'static str,
    pub server_ca_file: &'static str,
    pub server_host_required: &'static str,
    pub server_port_invalid: &'static str,
    pub server_key_required: &'static str,
    pub servers_error: &'static str,
    pub connecting: &'static str,
    pub server_failed: &'static str,
    pub keychain_failed: &'static str,
    pub password_title: &'static str,
    pub password_wrong: &'static str,
    pub host_key_title: &'static str,
    pub host_key_body: &'static str,
    pub trust_host: &'static str,
    pub plain_ftp_title: &'static str,
    pub plain_ftp_body: &'static str,
    pub allow_plain_ftp: &'static str,
    pub connect: &'static str,
    pub remember_password: &'static str,
    pub opening_copy: &'static str,
    pub new_tab: &'static str,
    pub open_in_new_tab: &'static str,
    pub close_tab: &'static str,
    pub next_tab: &'static str,
    pub previous_tab: &'static str,
    pub split_view: &'static str,
    pub other_pane: &'static str,
    pub copy_to_other_pane: &'static str,
    pub move_to_other_pane: &'static str,
    pub new_window: &'static str,
    pub eject_disk: &'static str,
    pub ejecting: &'static str,
    pub ejected: &'static str,
    pub eject_error: &'static str,
    pub eject_busy: &'static str,
    pub home: &'static str,
    pub desktop: &'static str,
    pub documents: &'static str,
    pub downloads: &'static str,
    pub pictures: &'static str,
    pub music: &'static str,
    pub videos: &'static str,
    pub system: &'static str,
    pub go_up: &'static str,
    pub hidden: &'static str,
    pub theme_auto: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub col_name: &'static str,
    pub col_size: &'static str,
    pub col_modified: &'static str,
    pub loading: &'static str,
    pub empty: &'static str,
    pub cannot_open: &'static str,
    pub items: &'static str,
    pub hints: &'static str,
    pub now: &'static str,
    pub yesterday: &'static str,
    pub open: &'static str,
    pub cut: &'static str,
    pub copy: &'static str,
    pub paste: &'static str,
    pub rename: &'static str,
    pub trash: &'static str,
    pub delete: &'static str,
    pub new_folder: &'static str,
    pub refresh: &'static str,
    pub select_all: &'static str,
    pub copy_suffix: &'static str,
    pub cancel: &'static str,
    pub confirm_body: &'static str,
    pub conflict_body: &'static str,
    pub replace: &'static str,
    pub skip: &'static str,
    pub keep_both: &'static str,
    pub merge: &'static str,
    pub merge_body: &'static str,
    pub nothing_to_paste: &'static str,
    pub invalid_name: &'static str,
    pub into_itself: &'static str,
    pub selected: &'static str,
    pub undo: &'static str,
    pub nothing_to_undo: &'static str,
    pub redo: &'static str,
    pub show_trash: &'static str,
    pub trash_label: &'static str,
    pub trash_empty: &'static str,
    pub restore: &'static str,
    pub empty_trash: &'static str,
    pub confirm_empty_trash: &'static str,
    pub nothing_to_redo: &'static str,
    pub redoing: &'static str,
    pub undoing: &'static str,
    pub go_to: &'static str,
    pub s3_browse: &'static str,
    pub palette: &'static str,
    pub palette_placeholder: &'static str,
    pub no_commands: &'static str,
    pub cycle_theme: &'static str,
    pub cycle_lang: &'static str,
    pub quit: &'static str,
    pub sort_name: &'static str,
    pub sort_size: &'static str,
    pub sort_date: &'static str,
    pub cancel_job: &'static str,
    pub cancelling: &'static str,
    pub edit_keymap: &'static str,
    pub reload_keymap: &'static str,
    pub keymap_error: &'static str,
    pub keymap_reloaded: &'static str,
    pub keymap_hint: &'static str,
    pub s3_add: &'static str,
    pub s3_edit: &'static str,
    pub s3_name: &'static str,
    pub s3_credentials: &'static str,
    pub s3_system: &'static str,
    pub s3_keys: &'static str,
    pub s3_access_key: &'static str,
    pub s3_secret_key: &'static str,
    pub s3_session_token: &'static str,
    pub s3_endpoint: &'static str,
    pub s3_region: &'static str,
    pub s3_path_style: &'static str,
    pub s3_ca_file: &'static str,
    pub s3_optional: &'static str,
    pub s3_default_hint: &'static str,
    pub s3_save: &'static str,
    pub s3_delete: &'static str,
    pub s3_no_connections: &'static str,
    pub s3_name_required: &'static str,
    pub s3_name_taken: &'static str,
    pub s3_keys_required: &'static str,
    pub s3_endpoint_invalid: &'static str,
    pub s3_connections_error: &'static str,
    pub go_back: &'static str,
    pub go_forward: &'static str,
    pub new_file: &'static str,
    pub duplicate: &'static str,
    pub compress: &'static str,
    pub extract: &'static str,
    pub compressing: &'static str,
    pub extracting: &'static str,
    pub compressed: &'static str,
    pub extracted: &'static str,
    pub archive_name: &'static str,
    pub copy_path: &'static str,
    pub path_copied: &'static str,
    pub open_terminal: &'static str,
    pub no_terminal: &'static str,
    pub open_with: &'static str,
    pub open_failed: &'static str,
    pub properties: &'static str,
    pub find: &'static str,
    pub search: &'static str,
    pub search_placeholder: &'static str,
    pub searching: &'static str,
    pub no_results: &'static str,
    pub more_results: &'static str,
    pub find_prompt: &'static str,
    pub no_match: &'static str,
    pub find_hint: &'static str,
    pub prop_kind: &'static str,
    pub prop_contents: &'static str,
    pub prop_location: &'static str,
    pub prop_accessed: &'static str,
    pub prop_permissions: &'static str,
    pub prop_owner: &'static str,
    pub prop_link: &'static str,
    pub calculating: &'static str,
    pub kind_folder: &'static str,
    pub kind_file: &'static str,
    pub kind_link: &'static str,
    pub kind_other: &'static str,
    pub kind_mixed: &'static str,
    pub close: &'static str,
}

static ES: Strings = Strings {
    aws_profile: "Perfil de AWS (opcional)",
    download: "Descargar",
    download_destination: "Carpeta de destino",
    downloading: "Descargando…",
    downloaded: "descargas completadas",
    retry: "Reintentar pendientes",
    places: "Lugares",
    pins: "Carpetas fijadas",
    pin_folder: "Fijar carpeta actual",
    unpin_folder: "Desfijar carpeta",
    no_pins: "Sin carpetas fijadas",
    pin_error: "No se pudieron guardar las carpetas fijadas",
    disks: "Discos",
    no_disks: "Sin discos adicionales",
    servers: "Servidores",
    no_servers: "Sin servidores",
    server_add: "Añadir servidor",
    server_edit: "Editar servidor",
    server_default_name: "Servidor",
    server_name: "Nombre",
    server_protocol: "Protocolo",
    server_host: "Host",
    server_port: "Puerto",
    server_user: "Usuario",
    server_auth: "Acceso",
    auth_auto: "ssh-agent y claves de ~/.ssh",
    auth_key: "Clave",
    auth_password: "Contraseña",
    auth_anonymous: "Anónimo",
    server_key_file: "Fichero de clave",
    server_password: "Contraseña",
    server_path: "Carpeta inicial",
    server_path_hint: "La del usuario",
    server_plain_ftp: "FTP sin cifrar",
    server_plain_ftp_on: "Permitir si no hay FTPS (inseguro)",
    server_ca_file: "Certificado CA (FTPS)",
    server_host_required: "Falta el host",
    server_port_invalid: "Puerto no válido",
    server_key_required: "Falta el fichero de la clave",
    servers_error: "No se pudieron leer los servidores:",
    connecting: "Conectando…",
    server_failed: "No se pudo conectar",
    keychain_failed: "No se pudo guardar en el llavero",
    password_title: "Contraseña",
    password_wrong: "Contraseña incorrecta",
    host_key_title: "Servidor desconocido",
    host_key_body: "Es la primera vez que te conectas a este servidor. Comprueba que la huella coincide con la del servidor antes de fiarte.",
    trust_host: "Fiarse y conectar",
    plain_ftp_title: "Conexión sin cifrar",
    plain_ftp_body: "Este servidor no admite FTPS. Sin cifrar, el usuario, la contraseña y los ficheros viajan en claro por la red.",
    allow_plain_ftp: "Conectar sin cifrar",
    connect: "Conectar",
    remember_password: "Recordar en el llavero del sistema",
    opening_copy: "Abriendo una copia local (los cambios no vuelven al servidor)…",
    new_tab: "Nueva pestaña",
    open_in_new_tab: "Abrir en una pestaña nueva",
    close_tab: "Cerrar pestaña",
    next_tab: "Pestaña siguiente",
    previous_tab: "Pestaña anterior",
    split_view: "Dos paneles",
    other_pane: "Ir al otro panel",
    copy_to_other_pane: "Copiar al otro panel",
    move_to_other_pane: "Mover al otro panel",
    new_window: "Nueva ventana",
    eject_disk: "Expulsar",
    ejecting: "Expulsando…",
    ejected: "Disco expulsado: ya se puede retirar",
    eject_error: "No se pudo expulsar",
    eject_busy: "Espera a que termine la operación en curso para expulsar",
    home: "Inicio",
    desktop: "Escritorio",
    documents: "Documentos",
    downloads: "Descargas",
    pictures: "Imágenes",
    music: "Música",
    videos: "Vídeos",
    system: "Sistema",
    go_up: "Subir a la carpeta superior",
    hidden: "Archivos ocultos",
    theme_auto: "Tema automático",
    theme_light: "Tema claro",
    theme_dark: "Tema oscuro",
    col_name: "Nombre",
    col_size: "Tamaño",
    col_modified: "Modificado",
    loading: "Cargando…",
    empty: "Carpeta vacía",
    cannot_open: "No se puede abrir",
    items: "elementos",
    hints: if cfg!(target_os = "macos") {
        "⌘K comandos · ⏎ abrir · ⌘⌫ papelera · F2 renombrar"
    } else {
        "Ctrl+K comandos · ⏎ abrir · ⌫ subir · F2 renombrar · Supr papelera"
    },
    now: "Ahora",
    yesterday: "Ayer",
    open: "Abrir",
    cut: "Cortar",
    copy: "Copiar",
    paste: "Pegar",
    rename: "Cambiar nombre",
    trash: "Mover a la papelera",
    delete: "Eliminar permanentemente",
    new_folder: "Nueva carpeta",
    refresh: "Actualizar",
    select_all: "Seleccionar todo",
    copy_suffix: "copia",
    cancel: "Cancelar",
    confirm_body: "Esta acción no se puede deshacer.",
    conflict_body: "Reemplazar manda lo existente a la papelera. Mantener ambos pega con otro nombre.",
    replace: "Reemplazar",
    skip: "Omitir",
    keep_both: "Mantener ambos",
    merge: "Fusionar",
    merge_body: "Fusionar combina las carpetas; los archivos repetidos dentro se reemplazan y lo anterior va a la papelera.",
    nothing_to_paste: "No hay nada que pegar",
    invalid_name: "Nombre no válido",
    into_itself: "No se puede copiar una carpeta dentro de sí misma",
    selected: "seleccionados",
    undo: "Deshacer",
    nothing_to_undo: "Nada que deshacer",
    redo: "Rehacer",
    show_trash: "Ver la papelera",
    trash_label: "Papelera",
    trash_empty: "La papelera está vacía",
    restore: "Restaurar",
    empty_trash: "Vaciar papelera",
    confirm_empty_trash: "Sí, borrar todo para siempre",
    nothing_to_redo: "Nada que rehacer",
    redoing: "Rehaciendo…",
    undoing: "Deshaciendo…",
    go_to: "Ir a una ruta",
    s3_browse: "Explorar Amazon S3",
    palette: "Paleta de comandos",
    palette_placeholder: "Escribe un comando…",
    no_commands: "Ningún comando coincide",
    cycle_theme: "Cambiar tema",
    cycle_lang: "Cambiar idioma",
    quit: "Salir",
    sort_name: "Ordenar por nombre",
    sort_size: "Ordenar por tamaño",
    sort_date: "Ordenar por fecha",
    cancel_job: "Cancelar operación",
    cancelling: "Cancelando…",
    edit_keymap: "Editar atajos de teclado",
    reload_keymap: "Recargar atajos de teclado",
    keymap_error: "Atajos:",
    keymap_reloaded: "Atajos recargados",
    keymap_hint: "Guarda el fichero y usa «Recargar atajos»",
    s3_add: "Añadir conexión S3",
    s3_edit: "Editar conexión S3",
    s3_name: "Nombre",
    s3_credentials: "Credenciales",
    s3_system: "Del sistema",
    s3_keys: "Claves propias",
    s3_access_key: "Access key",
    s3_secret_key: "Secret key",
    s3_session_token: "Session token",
    s3_endpoint: "Host (endpoint)",
    s3_region: "Región",
    s3_path_style: "Rutas path-style",
    s3_ca_file: "Certificado CA",
    s3_optional: "opcional",
    s3_default_hint: "vacío = AWS",
    s3_save: "Guardar",
    s3_delete: "Eliminar conexión",
    s3_no_connections: "Sin conexiones",
    s3_name_required: "La conexión necesita un nombre (sin corchetes)",
    s3_name_taken: "Ya existe una conexión con ese nombre",
    s3_keys_required: "Escribe la access key y la secret key",
    s3_endpoint_invalid: "El host debe empezar por http:// o https://",
    s3_connections_error: "Conexiones S3:",
    go_back: "Atrás",
    go_forward: "Adelante",
    new_file: "Nuevo archivo",
    duplicate: "Duplicar",
    compress: "Comprimir",
    extract: "Extraer aquí",
    compressing: "Comprimiendo…",
    extracting: "Extrayendo…",
    compressed: "Comprimido",
    extracted: "Extraído",
    archive_name: "Archivo",
    copy_path: "Copiar ruta",
    path_copied: "Ruta copiada al portapapeles",
    open_terminal: "Abrir terminal aquí",
    no_terminal: "No se encontró ninguna terminal. Define $TERMINAL",
    open_with: "Abrir con…",
    open_failed: "No se pudo abrir",
    properties: "Propiedades",
    find: "Buscar en la carpeta",
    search: "Buscar en subcarpetas",
    search_placeholder: "Nombre a buscar en esta carpeta y sus subcarpetas",
    searching: "Buscando…",
    no_results: "Sin resultados",
    more_results: "Hay más resultados: afina la búsqueda",
    find_prompt: "Buscar",
    no_match: "Sin coincidencias",
    find_hint: "⏎ ir · ↑↓ anterior/siguiente · Esc cerrar",
    prop_kind: "Tipo",
    prop_contents: "Contenido",
    prop_location: "Ubicación",
    prop_accessed: "Último acceso",
    prop_permissions: "Permisos",
    prop_owner: "Propietario",
    prop_link: "Enlace a",
    calculating: "Calculando…",
    kind_folder: "Carpeta",
    kind_file: "Archivo",
    kind_link: "Enlace simbólico",
    kind_other: "Archivo especial",
    kind_mixed: "Varios",
    close: "Cerrar",
};

static CA: Strings = Strings {
    aws_profile: "Perfil d’AWS (opcional)",
    download: "Baixa",
    download_destination: "Carpeta de destinació",
    downloading: "Baixant…",
    downloaded: "baixades completades",
    retry: "Torna a provar els pendents",
    places: "Llocs",
    pins: "Carpetes fixades",
    pin_folder: "Fixa la carpeta actual",
    unpin_folder: "Desfixa la carpeta",
    no_pins: "Cap carpeta fixada",
    pin_error: "No s'han pogut desar les carpetes fixades",
    disks: "Discos",
    no_disks: "Cap disc addicional",
    servers: "Servidors",
    no_servers: "Cap servidor",
    server_add: "Afegeix un servidor",
    server_edit: "Edita el servidor",
    server_default_name: "Servidor",
    server_name: "Nom",
    server_protocol: "Protocol",
    server_host: "Host",
    server_port: "Port",
    server_user: "Usuari",
    server_auth: "Accés",
    auth_auto: "ssh-agent i claus de ~/.ssh",
    auth_key: "Clau",
    auth_password: "Contrasenya",
    auth_anonymous: "Anònim",
    server_key_file: "Fitxer de clau",
    server_password: "Contrasenya",
    server_path: "Carpeta inicial",
    server_path_hint: "La de l’usuari",
    server_plain_ftp: "FTP sense xifrar",
    server_plain_ftp_on: "Permet-ho si no hi ha FTPS (insegur)",
    server_ca_file: "Certificat CA (FTPS)",
    server_host_required: "Falta el host",
    server_port_invalid: "Port no vàlid",
    server_key_required: "Falta el fitxer de la clau",
    servers_error: "No s’han pogut llegir els servidors:",
    connecting: "S’està connectant…",
    server_failed: "No s’ha pogut connectar",
    keychain_failed: "No s’ha pogut desar al clauer",
    password_title: "Contrasenya",
    password_wrong: "Contrasenya incorrecta",
    host_key_title: "Servidor desconegut",
    host_key_body: "És la primera vegada que et connectes a aquest servidor. Comprova que l’empremta coincideix amb la del servidor abans de fiar-te’n.",
    trust_host: "Fia-te’n i connecta",
    plain_ftp_title: "Connexió sense xifrar",
    plain_ftp_body: "Aquest servidor no admet FTPS. Sense xifrar, l’usuari, la contrasenya i els fitxers viatgen en clar per la xarxa.",
    allow_plain_ftp: "Connecta sense xifrar",
    connect: "Connecta",
    remember_password: "Recorda-la al clauer del sistema",
    opening_copy: "S’està obrint una còpia local (els canvis no tornen al servidor)…",
    new_tab: "Pestanya nova",
    open_in_new_tab: "Obre en una pestanya nova",
    close_tab: "Tanca la pestanya",
    next_tab: "Pestanya següent",
    previous_tab: "Pestanya anterior",
    split_view: "Dos panells",
    other_pane: "Vés a l’altre panell",
    copy_to_other_pane: "Copia a l’altre panell",
    move_to_other_pane: "Mou a l’altre panell",
    new_window: "Finestra nova",
    eject_disk: "Expulsa",
    ejecting: "Expulsant…",
    ejected: "Disc expulsat: ja es pot retirar",
    eject_error: "No s'ha pogut expulsar",
    eject_busy: "Espera que acabi l’operació en curs per expulsar",
    home: "Inici",
    desktop: "Escriptori",
    documents: "Documents",
    downloads: "Baixades",
    pictures: "Imatges",
    music: "Música",
    videos: "Vídeos",
    system: "Sistema",
    go_up: "Puja a la carpeta superior",
    hidden: "Fitxers ocults",
    theme_auto: "Tema automàtic",
    theme_light: "Tema clar",
    theme_dark: "Tema fosc",
    col_name: "Nom",
    col_size: "Mida",
    col_modified: "Modificat",
    loading: "S'està carregant…",
    empty: "Carpeta buida",
    cannot_open: "No es pot obrir",
    items: "elements",
    hints: if cfg!(target_os = "macos") {
        "⌘K ordres · ⏎ obrir · ⌘⌫ paperera · F2 reanomena"
    } else {
        "Ctrl+K ordres · ⏎ obrir · ⌫ pujar · F2 reanomena · Supr paperera"
    },
    now: "Ara",
    yesterday: "Ahir",
    open: "Obre",
    cut: "Retalla",
    copy: "Copia",
    paste: "Enganxa",
    rename: "Canvia el nom",
    trash: "Mou a la paperera",
    delete: "Elimina permanentment",
    new_folder: "Carpeta nova",
    refresh: "Actualitza",
    select_all: "Selecciona-ho tot",
    copy_suffix: "còpia",
    cancel: "Cancel·la",
    confirm_body: "Aquesta acció no es pot desfer.",
    conflict_body: "Substituir envia l’existent a la paperera. Mantenir-los tots dos enganxa amb un altre nom.",
    replace: "Substitueix",
    skip: "Omet",
    keep_both: "Mantén-los tots dos",
    merge: "Fusiona",
    merge_body: "Fusionar combina les carpetes; els fitxers repetits a dins se substitueixen i l’anterior va a la paperera.",
    nothing_to_paste: "No hi ha res per enganxar",
    invalid_name: "Nom no vàlid",
    into_itself: "No es pot copiar una carpeta dins d'ella mateixa",
    selected: "seleccionats",
    undo: "Desfés",
    nothing_to_undo: "No hi ha res per desfer",
    redo: "Refés",
    show_trash: "Mostra la paperera",
    trash_label: "Paperera",
    trash_empty: "La paperera és buida",
    restore: "Restaura",
    empty_trash: "Buida la paperera",
    confirm_empty_trash: "Sí, esborra-ho tot per sempre",
    nothing_to_redo: "No hi ha res per refer",
    redoing: "S’està refent…",
    undoing: "S'està desfent…",
    go_to: "Ves a una ruta",
    s3_browse: "Explora Amazon S3",
    palette: "Paleta d’ordres",
    palette_placeholder: "Escriu una ordre…",
    no_commands: "Cap ordre coincideix",
    cycle_theme: "Canvia el tema",
    cycle_lang: "Canvia l’idioma",
    quit: "Surt",
    sort_name: "Ordena per nom",
    sort_size: "Ordena per mida",
    sort_date: "Ordena per data",
    cancel_job: "Cancel·la l’operació",
    cancelling: "S’està cancel·lant…",
    edit_keymap: "Edita les dreceres de teclat",
    reload_keymap: "Recarrega les dreceres de teclat",
    keymap_error: "Dreceres:",
    keymap_reloaded: "Dreceres recarregades",
    keymap_hint: "Desa el fitxer i fes servir «Recarrega les dreceres»",
    s3_add: "Afegeix una connexió S3",
    s3_edit: "Edita la connexió S3",
    s3_name: "Nom",
    s3_credentials: "Credencials",
    s3_system: "Del sistema",
    s3_keys: "Claus pròpies",
    s3_access_key: "Access key",
    s3_secret_key: "Secret key",
    s3_session_token: "Session token",
    s3_endpoint: "Host (endpoint)",
    s3_region: "Regió",
    s3_path_style: "Rutes path-style",
    s3_ca_file: "Certificat CA",
    s3_optional: "opcional",
    s3_default_hint: "buit = AWS",
    s3_save: "Desa",
    s3_delete: "Elimina la connexió",
    s3_no_connections: "Sense connexions",
    s3_name_required: "La connexió necessita un nom (sense claudàtors)",
    s3_name_taken: "Ja existeix una connexió amb aquest nom",
    s3_keys_required: "Escriu l’access key i la secret key",
    s3_endpoint_invalid: "El host ha de començar per http:// o https://",
    s3_connections_error: "Connexions S3:",
    go_back: "Enrere",
    go_forward: "Endavant",
    new_file: "Fitxer nou",
    duplicate: "Duplica",
    compress: "Comprimeix",
    extract: "Extreu aquí",
    compressing: "S’està comprimint…",
    extracting: "S’està extraient…",
    compressed: "Comprimit",
    extracted: "Extret",
    archive_name: "Arxiu",
    copy_path: "Copia el camí",
    path_copied: "Camí copiat al porta-retalls",
    open_terminal: "Obre un terminal aquí",
    no_terminal: "No s'ha trobat cap terminal. Defineix $TERMINAL",
    open_with: "Obre amb…",
    open_failed: "No s'ha pogut obrir",
    properties: "Propietats",
    find: "Cerca a la carpeta",
    search: "Cerca a les subcarpetes",
    search_placeholder: "Nom a cercar en aquesta carpeta i les subcarpetes",
    searching: "S’està cercant…",
    no_results: "Cap resultat",
    more_results: "Hi ha més resultats: afina la cerca",
    find_prompt: "Cerca",
    no_match: "Cap coincidència",
    find_hint: "⏎ anar-hi · ↑↓ anterior/següent · Esc tancar",
    prop_kind: "Tipus",
    prop_contents: "Contingut",
    prop_location: "Ubicació",
    prop_accessed: "Darrer accés",
    prop_permissions: "Permisos",
    prop_owner: "Propietari",
    prop_link: "Enllaç a",
    calculating: "Calculant…",
    kind_folder: "Carpeta",
    kind_file: "Fitxer",
    kind_link: "Enllaç simbòlic",
    kind_other: "Fitxer especial",
    kind_mixed: "Diversos",
    close: "Tanca",
};

static EN: Strings = Strings {
    aws_profile: "AWS profile (optional)",
    download: "Download",
    download_destination: "Download destination",
    downloading: "Downloading…",
    downloaded: "downloads completed",
    retry: "Retry pending items",
    places: "Places",
    pins: "Pinned folders",
    pin_folder: "Pin current folder",
    unpin_folder: "Unpin folder",
    no_pins: "No pinned folders",
    pin_error: "Could not save pinned folders",
    disks: "Drives",
    no_disks: "No additional drives",
    servers: "Servers",
    no_servers: "No servers",
    server_add: "Add Server",
    server_edit: "Edit Server",
    server_default_name: "Server",
    server_name: "Name",
    server_protocol: "Protocol",
    server_host: "Host",
    server_port: "Port",
    server_user: "User",
    server_auth: "Access",
    auth_auto: "ssh-agent and ~/.ssh keys",
    auth_key: "Key",
    auth_password: "Password",
    auth_anonymous: "Anonymous",
    server_key_file: "Key file",
    server_password: "Password",
    server_path: "Start folder",
    server_path_hint: "The user’s home",
    server_plain_ftp: "Unencrypted FTP",
    server_plain_ftp_on: "Allow if FTPS is missing (insecure)",
    server_ca_file: "CA certificate (FTPS)",
    server_host_required: "Host is missing",
    server_port_invalid: "Invalid port",
    server_key_required: "Key file is missing",
    servers_error: "Could not read servers:",
    connecting: "Connecting…",
    server_failed: "Could not connect",
    keychain_failed: "Could not save to the keychain",
    password_title: "Password",
    password_wrong: "Wrong password",
    host_key_title: "Unknown server",
    host_key_body: "This is the first time you connect to this server. Check that the fingerprint matches the server’s before trusting it.",
    trust_host: "Trust and connect",
    plain_ftp_title: "Unencrypted connection",
    plain_ftp_body: "This server does not support FTPS. Without encryption, the user name, password and files travel in clear text over the network.",
    allow_plain_ftp: "Connect without encryption",
    connect: "Connect",
    remember_password: "Remember in the system keychain",
    opening_copy: "Opening a local copy (changes are not sent back to the server)…",
    new_tab: "New Tab",
    open_in_new_tab: "Open in New Tab",
    close_tab: "Close Tab",
    next_tab: "Next Tab",
    previous_tab: "Previous Tab",
    split_view: "Split View",
    other_pane: "Switch Pane",
    copy_to_other_pane: "Copy to Other Pane",
    move_to_other_pane: "Move to Other Pane",
    new_window: "New Window",
    eject_disk: "Eject",
    ejecting: "Ejecting…",
    ejected: "Drive ejected: safe to remove",
    eject_error: "Could not eject",
    eject_busy: "Wait for the current operation to finish before ejecting",
    home: "Home",
    desktop: "Desktop",
    documents: "Documents",
    downloads: "Downloads",
    pictures: "Pictures",
    music: "Music",
    videos: "Videos",
    system: "System",
    go_up: "Go to parent folder",
    hidden: "Hidden files",
    theme_auto: "Automatic theme",
    theme_light: "Light theme",
    theme_dark: "Dark theme",
    col_name: "Name",
    col_size: "Size",
    col_modified: "Modified",
    loading: "Loading…",
    empty: "Empty folder",
    cannot_open: "Can't open",
    items: "items",
    hints: if cfg!(target_os = "macos") {
        "⌘K commands · ⏎ open · ⌘⌫ trash · F2 rename"
    } else {
        "Ctrl+K commands · ⏎ open · ⌫ up · F2 rename · Del trash"
    },
    now: "Just now",
    yesterday: "Yesterday",
    open: "Open",
    cut: "Cut",
    copy: "Copy",
    paste: "Paste",
    rename: "Rename",
    trash: "Move to Trash",
    delete: "Delete Permanently",
    new_folder: "New Folder",
    refresh: "Refresh",
    select_all: "Select All",
    copy_suffix: "copy",
    cancel: "Cancel",
    confirm_body: "This can't be undone.",
    conflict_body: "Replacing moves the existing items to the trash. Keep both pastes them under a new name.",
    replace: "Replace",
    skip: "Skip",
    keep_both: "Keep both",
    merge: "Merge",
    merge_body: "Merge combines the folders; duplicate files inside are replaced and the old ones go to the trash.",
    nothing_to_paste: "Nothing to paste",
    invalid_name: "Invalid name",
    into_itself: "Can't copy a folder into itself",
    selected: "selected",
    undo: "Undo",
    nothing_to_undo: "Nothing to undo",
    redo: "Redo",
    show_trash: "Show Trash",
    trash_label: "Trash",
    trash_empty: "The Trash is empty",
    restore: "Restore",
    empty_trash: "Empty Trash",
    confirm_empty_trash: "Yes, delete everything forever",
    nothing_to_redo: "Nothing to redo",
    redoing: "Redoing…",
    undoing: "Undoing…",
    go_to: "Go to location",
    s3_browse: "Browse Amazon S3",
    palette: "Command palette",
    palette_placeholder: "Type a command…",
    no_commands: "No matching commands",
    cycle_theme: "Change theme",
    cycle_lang: "Change language",
    quit: "Quit",
    sort_name: "Sort by name",
    sort_size: "Sort by size",
    sort_date: "Sort by date",
    cancel_job: "Cancel operation",
    cancelling: "Cancelling…",
    edit_keymap: "Edit keyboard shortcuts",
    reload_keymap: "Reload keyboard shortcuts",
    keymap_error: "Shortcuts:",
    keymap_reloaded: "Shortcuts reloaded",
    keymap_hint: "Save the file and use “Reload keyboard shortcuts”",
    s3_add: "Add S3 connection",
    s3_edit: "Edit S3 connection",
    s3_name: "Name",
    s3_credentials: "Credentials",
    s3_system: "System",
    s3_keys: "Access keys",
    s3_access_key: "Access key",
    s3_secret_key: "Secret key",
    s3_session_token: "Session token",
    s3_endpoint: "Host (endpoint)",
    s3_region: "Region",
    s3_path_style: "Path-style URLs",
    s3_ca_file: "CA certificate",
    s3_optional: "optional",
    s3_default_hint: "empty = AWS",
    s3_save: "Save",
    s3_delete: "Delete connection",
    s3_no_connections: "No connections",
    s3_name_required: "The connection needs a name (no brackets)",
    s3_name_taken: "A connection with that name already exists",
    s3_keys_required: "Enter the access key and the secret key",
    s3_endpoint_invalid: "The host must start with http:// or https://",
    s3_connections_error: "S3 connections:",
    go_back: "Back",
    go_forward: "Forward",
    new_file: "New File",
    duplicate: "Duplicate",
    compress: "Compress",
    extract: "Extract Here",
    compressing: "Compressing…",
    extracting: "Extracting…",
    compressed: "Compressed",
    extracted: "Extracted",
    archive_name: "Archive",
    copy_path: "Copy Path",
    path_copied: "Path copied to clipboard",
    open_terminal: "Open Terminal Here",
    no_terminal: "No terminal found. Set $TERMINAL",
    open_with: "Open With…",
    open_failed: "Couldn't open",
    properties: "Properties",
    find: "Find in Folder",
    search: "Search Subfolders",
    search_placeholder: "Name to search in this folder and its subfolders",
    searching: "Searching…",
    no_results: "No results",
    more_results: "More results: refine the search",
    find_prompt: "Find",
    no_match: "No matches",
    find_hint: "⏎ go · ↑↓ previous/next · Esc close",
    prop_kind: "Kind",
    prop_contents: "Contents",
    prop_location: "Location",
    prop_accessed: "Accessed",
    prop_permissions: "Permissions",
    prop_owner: "Owner",
    prop_link: "Links to",
    calculating: "Calculating…",
    kind_folder: "Folder",
    kind_file: "File",
    kind_link: "Symbolic link",
    kind_other: "Special file",
    kind_mixed: "Several",
    close: "Close",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locales() {
        assert!(Lang::parse("ca_ES.UTF-8") == Some(Lang::Ca));
        assert!(Lang::parse("es_ES@euro") == Some(Lang::Es));
        assert!(Lang::parse("en-US") == Some(Lang::En));
        assert!(Lang::parse("C.UTF-8").is_none());
    }

    #[test]
    fn op_messages() {
        use crate::ops::Op;
        assert_eq!(Lang::Es.done(Op::Copy, 3), "3 elementos copiados");
        assert_eq!(Lang::Es.done(Op::Trash, 2), "2 elementos enviados a la papelera");
        assert_eq!(Lang::Es.done(Op::Move, 1), "1 elemento movido");
        assert_eq!(Lang::Ca.done(Op::Move, 2), "2 elements moguts");
        assert_eq!(Lang::En.done(Op::Delete, 1), "Deleted 1 item");
        assert_eq!(Lang::Ca.busy(Op::Copy, 4), "S'estan copiant 4 elements…");
    }

    #[test]
    fn plurals() {
        assert_eq!(Lang::Es.age(31_536_000), "Hace 1 año");
        assert_eq!(Lang::Ca.age(3 * 2_592_000), "Fa 3 mesos");
        assert_eq!(Lang::En.age(5 * 86400), "5 days ago");
        assert_eq!(Lang::Ca.age(100_000), "Ahir");
    }
}
