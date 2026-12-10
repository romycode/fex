//! Estado de la aplicación y su lógica. El render vive en [`view`].
//!
//! Mapa:
//! - [`commands`]: registro de acciones (teclado, menús, barra, paleta).
//! - [`selection`]: cursor y selección múltiple, sin GPUI.
//! - [`navigation`]: listar, refrescar, ordenar, ir a rutas.
//! - [`file_ops`]: copiar, pegar, papelera, renombrar, descargar…
//! - [`jobs`]: trabajos en segundo plano, avisos y pila de deshacer.
//! - [`view`]: pintado con GPUI.

pub mod batch;
pub mod bindings;
pub mod commands;
pub mod connection_form;
mod dnd;
#[cfg(target_os = "linux")]
pub mod file_manager1;
mod ime;
mod file_ops;
pub(crate) mod jobs;
mod navigation;
mod s3_connections;
pub mod server_form;
pub(crate) mod servers;
pub mod tabs;
pub mod preview;
pub mod selection;
pub mod settings;
mod tools;
mod view;

use std::{
    collections::HashSet,
    ffi::OsString,
    path::PathBuf,
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use gpui::{AppContext, Context, FocusHandle, KeyDownEvent, Pixels, Point, Subscription, Task, UniformListScrollHandle, Window};

use crate::{
    backend::{Capabilities, Item, Location},
    fs::{self, Entry, Place, SortColumn},
    i18n::Lang,
    input::{InputResult, LineInput},
    keymap::Platform,
    ops::Op,
    sidebar,
    theme::Mode,
    watch::DirWatcher,
};
pub use jobs::Jobs;
use selection::Selection;

/// Portapapeles interno. `text` es lo que escribimos en el del sistema: si al pegar
/// sigue ahí, usamos esto (conserva copiar/cortar y rutas no UTF-8).
pub struct Clip {
    pub items: Vec<Item>,
    pub set: HashSet<Item>,
    pub op: Op,
    pub text: String,
}

pub enum LocationInput {
    Local(LineInput),
    DownloadDestination(LineInput, DownloadRequest),
}

impl LocationInput {
    fn input(&mut self) -> &mut LineInput {
        match self {
            Self::Local(input) | Self::DownloadDestination(input, _) => input,
        }
    }
}

pub struct DownloadRequest {
    pub items: Vec<Item>,
}

pub struct Rename {
    pub original: OsString,
    pub input: LineInput,
}

/// Filas visibles en la paleta.
pub const PALETTE_ROWS: usize = 12;

pub struct Palette {
    pub input: LineInput,
    pub selected: usize,
}

/// Buscar en la carpeta mientras se escribe (`/`). `origin` es donde estaba el cursor:
/// `Esc` vuelve ahí.
pub struct Find {
    pub input: LineInput,
    pub origin: usize,
    /// Lo escrito no casa con nada.
    pub missing: bool,
}

/// Filas visibles en la búsqueda recursiva.
pub const SEARCH_ROWS: usize = 14;

/// Búsqueda recursiva por nombre bajo `root` (`Ctrl+Shift+F`). Los resultados llegan por lotes.
pub struct Search {
    pub input: LineInput,
    pub root: PathBuf,
    pub hits: Vec<crate::search::Hit>,
    pub selected: usize,
    pub running: bool,
    /// Se llegó al tope de resultados.
    pub truncated: bool,
    /// Nombres bajo `root` en memoria; se llena al abrir la búsqueda. `None` en macOS mientras
    /// Spotlight sirva.
    pub index: Option<std::sync::Arc<crate::search::Index>>,
    /// macOS: Spotlight no sirve para esta carpeta (volumen sin indexar).
    pub no_spotlight: bool,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _task: Option<Task<()>>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(index) = &self.index {
            index.cancel();
        }
    }
}

/// Contenido de la papelera (Linux).
pub struct TrashView {
    /// `None` mientras se lee.
    pub entries: Option<Result<Vec<crate::trash_view::Entry>, String>>,
    pub selected: usize,
    /// Se pulsó "Vaciar": el siguiente clic (o `Enter`) lo confirma.
    pub confirm_empty: bool,
}

/// Ventana de propiedades de una selección local.
pub struct Properties {
    pub paths: Vec<PathBuf>,
    /// Datos del elemento cuando hay uno solo.
    pub single: Option<Result<crate::properties::Single, String>>,
    /// `None` mientras se recorre.
    pub totals: Option<crate::properties::Totals>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _task: Option<Task<()>>,
}

impl Drop for Properties {
    /// Cerrar la ventana corta el recorrido de una carpeta enorme.
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub struct Conflict {
    pub sources: Vec<PathBuf>,
    /// (origen, ruta ocupada en el destino)
    pub taken: Vec<(PathBuf, PathBuf)>,
    pub dest: PathBuf,
    pub op: Op,
    /// Algún conflicto es carpeta contra carpeta: se ofrece fusionar.
    pub folders: bool,
}

/// Lo que captura el teclado. Solo puede haber uno a la vez: el tipo impide estados imposibles
/// como renombrar con el diálogo de borrado abierto.
#[derive(Default)]
pub enum Modal {
    #[default]
    None,
    Rename(Rename),
    Location(LocationInput),
    Palette(Palette),
    Find(Find),
    Search(Search),
    Trash(TrashView),
    Properties(Properties),
    ConfirmDelete(Vec<Item>),
    /// Pegar con nombres ocupados en el destino: reemplazar, omitir o mantener ambos.
    Conflict(Conflict),
    /// Añadir o editar una conexión S3.
    Connection(connection_form::ConnectionForm),
    /// Añadir o editar un servidor SFTP/FTP.
    Server(server_form::ServerForm),
    /// Contraseña (o frase de la clave) de un servidor.
    ServerPassword(servers::PasswordPrompt),
    /// Servidor SSH nuevo: ¿fiarse de su huella?
    HostKey(servers::HostKeyPrompt),
    /// El servidor FTP no admite TLS: ¿seguir sin cifrar? (conexión, qué repetir)
    PlainFtp(String, servers::Retry),
    /// Vista previa rápida (Espacio).
    Preview(preview::Preview),
    /// Renombrar varios a la vez.
    BatchRename(batch::BatchRename),
    /// Ajustes (`Ctrl+,`).
    Settings(settings::Settings),
    Errors(Vec<String>),
}

/// Menú contextual. No es modal: el teclado sigue funcionando y cualquier comando lo cierra.
pub struct Menu {
    pub pos: Point<Pixels>,
    pub on_item: bool,
}

/// Barra lateral: lugares fijos, carpetas fijadas y discos.
pub struct Places {
    pub fixed: Vec<Place>,
    /// `None` hasta cargarlas del disco.
    pub pins: Option<Vec<PathBuf>>,
    pub disks: Vec<PathBuf>,
    /// Los de `disks` que muestran el botón de expulsar (extraíbles o montados por el escritorio).
    pub ejectable: Vec<PathBuf>,
    /// Red y dispositivos que monta el sistema (GVFS) o nubes (macOS).
    pub network: Vec<crate::network::Place>,
    pub pin_busy: bool,
    /// Disco que se está expulsando (un solo a la vez).
    pub ejecting: Option<PathBuf>,
}

pub struct Explorer {
    // ------------------------------------------------------------ ubicación
    pub source: Location,
    /// Último directorio local; se conserva al navegar por otro backend.
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub show_hidden: bool,
    pub sort_column: SortColumn,
    pub sort_descending: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// Sube con cada carga: los resultados de cargas anteriores se descartan.
    generation: u64,
    pub status_count: Option<(usize, f64)>,
    /// Espacio (libre, total) del disco de la carpeta actual. Solo en local.
    pub free_space: Option<(u64, u64)>,

    /// Atrás / Adelante.
    pub history: crate::history::History<Location>,

    // ------------------------------------------------------------ vistas
    /// Pestañas, en orden. La activa es `None`: su estado son los campos de arriba.
    pub tabs: Vec<Option<tabs::View>>,
    pub active_tab: usize,
    /// El otro panel, si la vista está dividida en dos.
    pub other: Option<tabs::View>,
    /// La vista activa es la de la izquierda (con dos paneles).
    pub active_left: bool,
    /// Vista de iconos.
    pub grid: bool,
    /// Columnas de la cuadrícula; lo calcula el render según el ancho.
    pub grid_cols: std::cell::Cell<usize>,
    pub thumbs: preview::Thumbs,

    // ------------------------------------------------------------ interacción
    pub selection: Selection,
    pub modal: Modal,
    /// Ventana con bordes redondeados (no maximizada ni a pantalla completa). Lo fija `render`.
    pub framed: bool,
    pub menu: Option<Menu>,
    /// Maquetación del campo de texto activo (ratón e IME).
    pub field: Option<view::text_field::FieldLayout>,
    /// Arrastrando en el campo de texto: dónde empezó la selección.
    pub field_drag: Option<usize>,
    /// El comando en curso se lanzó desde el menú de una zona vacía (ver [`commands::run`]).
    background_action: bool,
    pub clip: Option<Clip>,
    /// Carpeta recién creada que debe entrar en modo renombrar al aparecer en el listado.
    pending_rename: Option<OsString>,

    // ------------------------------------------------------------ resto
    pub places: Places,
    /// Conexiones S3 guardadas (barra lateral). La primera es la de "Explorar Amazon S3".
    pub s3_connections: Vec<crate::s3::connection::Connection>,
    /// Servidores SFTP/FTP: los de fex y los de `~/.ssh/config`.
    pub servers: Vec<crate::remote::Connection>,
    /// Conexiones cuya contraseña ya se buscó en el llavero (no repetir si no vale).
    keychain_tried: HashSet<String>,
    /// Conectando a este servidor (la barra lateral lo marca).
    pub connecting: Option<String>,
    pub jobs: Jobs,
    pub mode: Mode,
    pub lang: Lang,
    /// Atajos efectivos (por defecto + fichero `keymap` del usuario).
    pub bindings: bindings::Bindings,
    /// Preferencias guardadas. Solo cambian cuando el usuario cambia algo: lo que fuerzan
    /// `--light`, `--dark` o `--lang=` no se guarda.
    pub prefs: crate::prefs::Prefs,
    /// Hasta dónde se puede navegar en local. `None` = sin límite.
    pub scope: Option<crate::scope::Scope>,
    /// Guardado de la ventana pendiente (se espera a que se deje de redimensionar).
    prefs_task: Option<Task<()>>,
    /// Orden de los guardados (ver [`crate::prefs::save`]).
    prefs_order: u64,
    _window_bounds: Subscription,

    watcher: Option<DirWatcher>,
    watch_tx: mpsc::UnboundedSender<()>,

    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    _list_task: Option<Task<()>>,
    _stat_task: Option<Task<()>>,
    download_prompt: Option<Task<()>>,
    _watch_task: Task<()>,
    _sidebar_task: Task<()>,
    _appearance: Subscription,
}

impl Explorer {
    pub fn new(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Re-pinta cuando el sistema cambia entre claro y oscuro (portal color-scheme).
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());
        let window_bounds = cx.observe_window_bounds(window, |this, window, cx| this.window_resized(window, cx));
        let prefs = crate::prefs::load();

        // Eventos del watcher nativo → refresco con debounce y como mucho ~2.5/s.
        let (watch_tx, mut watch_rx) = mpsc::unbounded::<()>();
        let watch_task = cx.spawn(async move |this, cx| {
            while watch_rx.next().await.is_some() {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                while watch_rx.try_recv().is_ok() {}
                let updated = this.update(cx, |this, cx| {
                    // Hasta que termine la navegación, el watcher sigue en la ruta anterior.
                    if this.caps().watch && !this.loading {
                        this.reload(Vec::new(), cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
        });
        let sidebar_task = cx.spawn(async move |this, cx| {
            let pins = cx.background_spawn(async { sidebar::load_pins().unwrap_or_default() }).await;
            if this
                .update(cx, |this, cx| {
                    this.places.pins = Some(pins);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            loop {
                let disks = cx
                    .background_spawn(async {
                        let network = crate::network::places();
                        sidebar::mounted_disks().map(|disks| {
                            // Lo de GVFS va en su propia sección, no entre los discos.
                            let disks: Vec<_> = disks.into_iter().filter(|d| !network.iter().any(|n| n.path.as_ref() == Some(d))).collect();
                            let ejectable = sidebar::ejectable(&disks);
                            (disks, ejectable, network)
                        })
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if let Ok((disks, ejectable, network)) = disks
                            && (this.places.disks != disks || this.places.ejectable != ejectable || this.places.network != network)
                        {
                            this.places.disks = disks;
                            this.places.ejectable = ejectable;
                            this.places.network = network;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });

        let mut this = Self {
            source: Location::Local(PathBuf::new()),
            cwd: PathBuf::new(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            entries: Vec::new(),
            show_hidden: prefs.show_hidden.unwrap_or(false),
            sort_column: prefs.sort.unwrap_or(SortColumn::Name),
            sort_descending: prefs.descending.unwrap_or(false),
            loading: false,
            error: None,
            generation: 0,
            status_count: None,
            free_space: None,
            history: Default::default(),
            tabs: vec![None],
            active_tab: 0,
            other: None,
            active_left: true,
            grid: prefs.grid.unwrap_or(false),
            grid_cols: std::cell::Cell::new(4),
            thumbs: preview::Thumbs::default(),
            selection: Selection::default(),
            modal: Modal::None,
            framed: false,
            menu: None,
            field: None,
            field_drag: None,
            background_action: false,
            clip: None,
            pending_rename: None,
            places: Places { fixed: fs::places(), pins: None, disks: Vec::new(), ejectable: Vec::new(), network: Vec::new(), pin_busy: false, ejecting: None },
            s3_connections: Vec::new(),
            servers: Vec::new(),
            keychain_tried: HashSet::new(),
            connecting: None,
            jobs: Jobs::default(),
            mode: prefs.theme.unwrap_or(Mode::System),
            lang: prefs.lang.unwrap_or_else(Lang::detect),
            bindings: bindings::Bindings::default(),
            scope: user_scope(&prefs),
            prefs,
            prefs_task: None,
            prefs_order: 0,
            _window_bounds: window_bounds,
            watcher: None,
            watch_tx,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _list_task: None,
            _stat_task: None,
            download_prompt: None,
            _watch_task: watch_task,
            _sidebar_task: sidebar_task,
            _appearance: appearance,
        };
        this.navigate(cwd, None, cx);
        this.load_keymap(false, cx);
        this.load_s3_connections(cx);
        this.load_servers(cx);
        this
    }

    // -------------------------------------------------------- consultas ----

    pub fn caps(&self) -> Capabilities {
        self.source.capabilities()
    }

    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.entries.get(self.selection.cursor)
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub fn target_names(&self) -> Vec<OsString> {
        self.selection.targets(&self.entries)
    }

    /// Elementos afectados por una acción (cualquier backend). Vacío en la lista de buckets.
    pub fn target_items(&self) -> Vec<Item> {
        // O(n): la selección se consulta por índice, sin buscar nombres (100k+ entradas).
        self.entries
            .iter()
            .enumerate()
            .filter(|(i, entry)| self.selection.is_selected(*i, &entry.name))
            .filter_map(|(_, entry)| self.source.item(entry))
            .collect()
    }

    /// Rutas locales afectadas por una acción. Vacío fuera del sistema de ficheros local.
    pub fn target_paths(&self) -> Vec<PathBuf> {
        self.target_items()
            .into_iter()
            .filter_map(|item| match item {
                Item::Local(path) => Some(path),
                Item::S3(_) | Item::Remote(_) => None,
            })
            .collect()
    }

    pub fn is_pinned(&self) -> bool {
        self.places.pins.as_ref().is_some_and(|pins| pins.contains(&self.cwd))
    }

    pub fn is_busy(&self) -> bool {
        !self.jobs.busy.is_empty()
    }

    // ------------------------------------------------------------ atajos ----

    /// Etiqueta del atajo efectivo de un comando ("" si no tiene).
    pub fn shortcut(&self, command: &commands::Command) -> String {
        self.bindings.label(command, self.lang)
    }

    /// Lee el keymap del usuario en background. Sin fichero = atajos por defecto.
    fn load_keymap(&mut self, announce: bool, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async {
            let path = crate::config::file(bindings::FILE_NAME)?;
            match std::fs::read_to_string(&path) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                let s = this.lang.t();
                match result {
                    Ok(text) => {
                        let (bindings, errors) = bindings::Bindings::parse(text.as_deref().unwrap_or(""));
                        this.bindings = bindings;
                        if let Some(first) = errors.first() {
                            let more = if errors.len() > 1 { this.lang.more_errors(errors.len() - 1) } else { String::new() };
                            let first = this.lang.keymap_line_error(first);
                            this.set_notice(jobs::Notice::Error(format!("{} {first}{more}", s.keymap_error)), cx);
                        } else if announce {
                            this.set_notice(jobs::Notice::Info(s.keymap_reloaded), cx);
                        }
                    }
                    Err(error) => this.set_notice(jobs::Notice::Error(format!("{} {error}", s.keymap_error)), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn reload_keymap(&mut self, cx: &mut Context<Self>) {
        self.load_keymap(true, cx);
    }

    /// Abre el keymap en el editor del sistema; la primera vez lo crea con la plantilla.
    pub fn edit_keymap(&mut self, cx: &mut Context<Self>) {
        let template = bindings::template(self.lang);
        let task = cx.background_spawn(async move {
            let path = crate::config::file(bindings::FILE_NAME)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => std::io::Write::write_all(&mut file, template.as_bytes())?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok(path)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(path) => {
                    this.set_notice(jobs::Notice::Info(this.lang.t().keymap_hint), cx);
                    this.open_file(path, cx);
                }
                Err(error) => {
                    let message = format!("{} {error}", this.lang.t().keymap_error);
                    this.set_notice(jobs::Notice::Error(message), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------- preferencias ----

    pub fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.prefs.show_hidden = Some(self.show_hidden);
        self.save_prefs(cx);
        self.reload(Vec::new(), cx);
    }

    /// Activa o quita el límite a la carpeta personal. Al activarlo fuera de ella, vuelve a casa.
    pub fn toggle_home_only(&mut self, cx: &mut Context<Self>) {
        self.prefs.home_only = Some(self.scope.is_none());
        self.scope = user_scope(&self.prefs);
        self.save_prefs(cx);
        if self.source.is_local()
            && !self.allows(&self.cwd.clone())
            && let Some(home) = self.home.clone()
        {
            self.navigate(home, None, cx);
        }
        cx.notify();
    }

    /// Se puede navegar a esta ruta local (comprobación léxica, sin E/S).
    pub fn allows(&self, path: &std::path::Path) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.allows(path))
    }

    pub fn cycle_lang(&mut self, cx: &mut Context<Self>) {
        self.lang = self.lang.next();
        self.prefs.lang = Some(self.lang);
        self.save_prefs(cx);
        cx.notify();
    }

    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        self.mode = self.mode.next();
        self.prefs.theme = Some(self.mode);
        self.save_prefs(cx);
        cx.notify();
    }

    /// Guarda las preferencias en background. Un fallo se avisa pero no estorba.
    pub(crate) fn save_prefs(&mut self, cx: &mut Context<Self>) {
        let prefs = self.prefs;
        // Ordenados también entre ventanas: el reloj, no un contador por ventana.
        self.prefs_order = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(self.prefs_order + 1, |d| (d.as_nanos() as u64).max(self.prefs_order + 1));
        let order = self.prefs_order;
        let task = cx.background_spawn(async move { crate::prefs::save(&prefs, order) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                this.update(cx, |this, cx| this.set_notice(jobs::Notice::Error(format!("prefs: {error}")), cx)).ok();
            }
        })
        .detach();
    }

    /// La ventana cambió de tamaño o se maximizó: se guarda medio segundo después del último
    /// cambio, no en cada paso de un redimensionado.
    fn window_resized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut prefs = self.prefs;
        match window.window_bounds() {
            gpui::WindowBounds::Windowed(bounds) => {
                prefs.window = Some((bounds.size.width.as_f32().round(), bounds.size.height.as_f32().round()));
                prefs.maximized = Some(false);
            }
            gpui::WindowBounds::Maximized(_) => prefs.maximized = Some(true),
            // Pantalla completa es de un momento: no se recuerda.
            gpui::WindowBounds::Fullscreen(_) => return,
        }
        if prefs == self.prefs {
            return;
        }
        self.prefs = prefs;
        self.prefs_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            this.update(cx, |this, cx| this.save_prefs(cx)).ok();
        }));
    }

    pub fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.set_pinned(self.cwd.clone(), !self.is_pinned(), cx);
    }

    pub fn set_pinned(&mut self, path: PathBuf, pinned: bool, cx: &mut Context<Self>) {
        if self.places.pin_busy {
            return;
        }
        self.places.pin_busy = true;
        let task = cx.background_spawn(async move { sidebar::set_pinned(&path, pinned) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.places.pin_busy = false;
                match result {
                    Ok(pins) => this.places.pins = Some(pins),
                    Err(error) => {
                        let message = format!("{}: {error}", this.lang.t().pin_error);
                        this.set_notice(jobs::Notice::Error(message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Expulsa un disco de la barra lateral. Si estamos dentro, sale antes a la carpeta personal
    /// (el watcher y los listados no deben retener el montaje).
    pub fn eject_disk(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.places.ejecting.is_some() {
            return;
        }
        // Una copia o un movimiento en curso puede estar escribiendo en ese disco: desmontar
        // fallaría con "ocupado" sin explicar por qué.
        if self.is_busy() {
            self.set_notice(jobs::Notice::Info(self.lang.t().eject_busy), cx);
            return;
        }
        if self.source.is_local() && self.cwd.starts_with(&path) {
            let home = self.home.clone().unwrap_or_else(|| PathBuf::from("/"));
            self.navigate(home, None, cx);
            self.watcher = None;
        }
        self.places.ejecting = Some(path.clone());
        self.set_notice(jobs::Notice::Info(self.lang.t().ejecting), cx);
        let task = cx.background_spawn({
            let path = path.clone();
            async move { sidebar::eject(&path) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.places.ejecting = None;
                match result {
                    Ok(()) => {
                        this.places.disks.retain(|disk| disk != &path);
                        this.set_notice(jobs::Notice::Info(this.lang.t().ejected), cx);
                    }
                    Err(error) => {
                        let message = format!("{}: {error}", this.lang.t().eject_error);
                        this.set_notice(jobs::Notice::Error(message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------- selección ----

    pub fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.selection.move_by(delta, extend, &self.entries);
        self.scroll.scroll_to_item(self.selection.cursor, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(&self.entries);
        cx.notify();
    }

    pub fn escape(&mut self, cx: &mut Context<Self>) {
        self.selection.clear_marks();
        cx.notify();
    }

    pub fn click_row(&mut self, ix: usize, ev: &gpui::ClickEvent, cx: &mut Context<Self>) {
        let Some(name) = self.entries.get(ix).map(|e| e.name.clone()) else { return };
        if let Modal::Rename(r) = &self.modal {
            if r.original == name {
                return; // clic dentro del campo de texto
            }
            self.commit_rename(cx);
        }
        let m = ev.modifiers();
        if Platform::CURRENT.toggle_click(&m) {
            self.selection.toggle(ix, &self.entries);
        } else if m.shift {
            self.selection.extend_to(ix, &self.entries);
        } else {
            self.selection.select_only(ix);
            if ev.click_count() >= 2 {
                self.open_cursor(cx);
            }
        }
        cx.notify();
    }

    pub fn right_click_row(&mut self, ix: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(name) = self.entries.get(ix).map(|e| e.name.clone()) else { return };
        if !self.selection.is_selected(ix, &name) {
            self.selection.select_only(ix);
        }
        self.menu = Some(Menu { pos, on_item: true });
        cx.notify();
    }

    // ------------------------------------------------------- paleta ----

    pub fn open_palette(&mut self, cx: &mut Context<Self>) {
        self.modal = Modal::Palette(Palette { input: LineInput::new(String::new(), 0), selected: 0 });
        cx.notify();
    }

    /// Comandos disponibles que casan con lo escrito, mejor puntuados primero.
    pub fn palette_matches(&self, query: &str) -> Vec<&'static commands::Command> {
        let s = self.lang.t();
        let mut matches: Vec<_> = commands::COMMANDS
            .iter()
            .filter(|c| c.palette && (c.when)(self))
            .filter_map(|c| commands::fuzzy_score((c.label)(s), query).map(|score| (score, c)))
            .collect();
        matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        matches.into_iter().map(|(_, c)| c).collect()
    }

    fn palette_key(&mut self, key: &str, ch: Option<&str>, ctrl: bool, cx: &mut Context<Self>) {
        let Modal::Palette(palette) = &mut self.modal else { return };
        match key {
            "down" => palette.selected += 1,
            "up" => palette.selected = palette.selected.saturating_sub(1),
            _ => match palette.input.key(key, ch, ctrl) {
                InputResult::Commit => {
                    let query = palette.input.text.clone();
                    let selected = palette.selected;
                    self.modal = Modal::None;
                    if let Some(command) = self.palette_matches(&query).get(selected).copied() {
                        commands::run(self, command, cx);
                    }
                    return;
                }
                InputResult::Cancel => {
                    self.modal = Modal::None;
                    return;
                }
                InputResult::Continue => palette.selected = 0,
            },
        }
        let query = palette.input.text.clone();
        let count = self.palette_matches(&query).len().min(PALETTE_ROWS);
        if let Modal::Palette(palette) = &mut self.modal {
            palette.selected = palette.selected.min(count.saturating_sub(1));
        }
    }

    // ---------------------------------------------------------- teclado ----

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let key = k.key.as_str();
        let command = Platform::CURRENT.command(m);
        let ch = k.key_char.as_deref();
        // Para los campos de texto: ⌘←/⌘→ de macOS como Inicio/Fin, y qué mueve por palabras.
        let (text_key, word) = Platform::CURRENT.text_key(key, m);

        // En los campos de texto ya se trata cada tecla aquí: que el sistema no la escriba otra
        // vez por la entrada de texto (IME).
        if matches!(
            self.modal,
            Modal::Rename(_) | Modal::Location(_) | Modal::Palette(_) | Modal::Find(_) | Modal::Search(_) | Modal::ServerPassword(_)
        ) {
            cx.stop_propagation();
        }
        // Lo modal captura el teclado antes que los comandos.
        match &mut self.modal {
            Modal::None => {}
            Modal::Settings(_) => {
                self.settings_key(key, m.shift, cx);
                return;
            }
            Modal::Errors(_) => {
                if key == "escape" || key == "enter" {
                    self.modal = Modal::None;
                }
                cx.notify();
                return;
            }
            Modal::Server(form) => {
                match (command, key) {
                    (true, "v") => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            form.insert(&text);
                        }
                    }
                    (true, "a") => form.select_all(),
                    _ => match form.key(text_key, m.shift, ch, word) {
                        server_form::Outcome::Save => self.save_server(cx),
                        server_form::Outcome::Cancel => self.modal = Modal::None,
                        server_form::Outcome::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
            Modal::ServerPassword(prompt) => {
                match (command, key) {
                    (true, "v") => paste_line(&mut prompt.input, cx),
                    (true, "a") => prompt.input.select_all(),
                    _ => match prompt.input.key(text_key, ch, word) {
                        InputResult::Commit => self.submit_server_password(cx),
                        InputResult::Cancel => self.modal = Modal::None,
                        InputResult::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
            Modal::BatchRename(batch) => {
                match (command, key) {
                    (true, "v") => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            batch.insert(text.lines().next().unwrap_or(""));
                        }
                    }
                    _ => match batch.key(text_key, m.shift, ch, word) {
                        InputResult::Commit => self.apply_batch_rename(cx),
                        InputResult::Cancel => self.modal = Modal::None,
                        InputResult::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
            Modal::Preview(_) => {
                match key {
                    "space" | "escape" => self.modal = Modal::None,
                    "down" => self.preview_step(self.vertical_step(), cx),
                    "up" => self.preview_step(-self.vertical_step(), cx),
                    "right" if self.grid => self.preview_step(1, cx),
                    "left" if self.grid => self.preview_step(-1, cx),
                    "enter" => {
                        self.modal = Modal::None;
                        self.open_cursor(cx);
                    }
                    _ => {}
                }
                cx.notify();
                return;
            }
            Modal::HostKey(_) | Modal::PlainFtp(..) => {
                // Sin atajo para aceptar: fiarse de un servidor tiene que ser un clic deliberado.
                if key == "escape" {
                    self.modal = Modal::None;
                }
                cx.notify();
                return;
            }
            Modal::Conflict(_) => {
                match key {
                    "enter" => self.resolve_conflict(crate::ops::Resolution::KeepBoth, cx),
                    "escape" => self.modal = Modal::None,
                    _ => {}
                }
                cx.notify();
                return;
            }
            Modal::ConfirmDelete(_) => {
                match key {
                    "enter" => self.confirm_delete(cx),
                    "escape" => self.modal = Modal::None,
                    _ => {}
                }
                cx.notify();
                return;
            }
            Modal::Connection(form) => {
                match (command, key) {
                    (true, "v") => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            form.insert(&text);
                        }
                    }
                    (true, "a") => form.select_all(),
                    _ => match form.key(text_key, m.shift, ch, word) {
                        connection_form::Outcome::Save => self.save_connection(cx),
                        connection_form::Outcome::Cancel => self.modal = Modal::None,
                        connection_form::Outcome::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
            Modal::Palette(palette) => {
                if command && key == "v" {
                    paste_line(&mut palette.input, cx);
                } else if command && key == "a" {
                    palette.input.select_all();
                } else {
                    self.palette_key(text_key, ch, word, cx);
                }
                cx.notify();
                return;
            }
            Modal::Properties(_) => {
                if key == "escape" || key == "enter" {
                    self.modal = Modal::None;
                }
                cx.notify();
                return;
            }
            Modal::Trash(view) => {
                let count = view.entries.as_ref().and_then(|e| e.as_ref().ok()).map_or(0, Vec::len);
                match key {
                    "escape" if view.confirm_empty => view.confirm_empty = false,
                    "escape" => self.modal = Modal::None,
                    "down" => view.selected = (view.selected + 1).min(count.saturating_sub(1)),
                    "up" => view.selected = view.selected.saturating_sub(1),
                    "enter" if view.confirm_empty => self.empty_trash(cx),
                    "enter" => self.restore_from_trash(cx),
                    _ => {}
                }
                cx.notify();
                return;
            }
            Modal::Search(search) => {
                let page = SEARCH_ROWS as isize;
                match (command, key) {
                    (_, "down") => self.search_move(1, cx),
                    (_, "up") => self.search_move(-1, cx),
                    (_, "pagedown") => self.search_move(page, cx),
                    (_, "pageup") => self.search_move(-page, cx),
                    (true, "v") => {
                        paste_line(&mut search.input, cx);
                        self.search_changed(cx);
                    }
                    (true, "a") => search.input.select_all(),
                    _ => match search.input.key(text_key, ch, word) {
                        InputResult::Commit => self.open_search_hit(None, cx),
                        InputResult::Cancel => self.modal = Modal::None,
                        InputResult::Continue => self.search_changed(cx),
                    },
                }
                cx.notify();
                return;
            }
            Modal::Find(find) => {
                match (command, key) {
                    (_, "escape") => self.cancel_find(cx),
                    (_, "enter") => self.modal = Modal::None,
                    (_, "down") => self.find_step(true, cx),
                    (_, "up") => self.find_step(false, cx),
                    (true, "v") => {
                        paste_line(&mut find.input, cx);
                        self.find_changed(cx);
                    }
                    (true, "a") => find.input.select_all(),
                    _ => match find.input.key(text_key, ch, word) {
                        InputResult::Commit => self.modal = Modal::None,
                        InputResult::Cancel => self.cancel_find(cx),
                        InputResult::Continue => self.find_changed(cx),
                    },
                }
                cx.notify();
                return;
            }
            Modal::Location(location) => {
                let input = location.input();
                match (command, key) {
                    (true, "v") => paste_line(input, cx),
                    (true, "a" | "l") => input.select_all(),
                    _ => match input.key(text_key, ch, word) {
                        InputResult::Commit => self.commit_location(cx),
                        InputResult::Cancel => self.modal = Modal::None,
                        InputResult::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
            Modal::Rename(r) => {
                match (command, key) {
                    (true, "v") => paste_line(&mut r.input, cx),
                    (true, "a") => r.input.select_all(),
                    _ => match r.input.key(text_key, ch, word) {
                        InputResult::Commit => self.commit_rename(cx),
                        InputResult::Cancel => self.modal = Modal::None,
                        InputResult::Continue => {}
                    },
                }
                cx.notify();
                return;
            }
        }

        if key == "escape" && self.menu.take().is_some() {
            cx.notify();
            return;
        }
        commands::dispatch(self, k, cx);
    }
}

/// Para los tests de UI: "repetir el listado" tras responder a una pregunta.
#[cfg(all(test, feature = "ui-tests"))]
pub fn servers_retry_reload() -> servers::Retry {
    servers::Retry::Reload
}

/// Pega la primera línea del portapapeles en un campo de texto.
fn paste_line(input: &mut LineInput, cx: &mut Context<Explorer>) {
    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
        input.insert(text.lines().next().unwrap_or(""));
    }
}

/// El límite que piden las preferencias: activo salvo `home_only = false`. Sin `HOME`, ninguno.
/// Los tests trabajan en carpetas temporales: allí, sin preferencia, no hay límite.
fn user_scope(prefs: &crate::prefs::Prefs) -> Option<crate::scope::Scope> {
    if !prefs.home_only.unwrap_or(!cfg!(test)) {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(crate::scope::Scope::user(&home))
}
