//! Acciones que no cambian ficheros: abrir con otra aplicación, abrir una terminal, copiar la
//! ruta, ver propiedades y buscar en la carpeta. La lógica vive en [`crate::launch`],
//! [`crate::properties`] y [`crate::find`].

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::channel::oneshot;
use gpui::{AppContext, ClipboardItem, Context, ScrollStrategy};

#[cfg(target_os = "linux")]
use super::TrashView;
use super::{Explorer, Find, Modal, Properties, Search, jobs::Notice};
use crate::{backend::Item, find, input::LineInput, launch, properties};

enum SearchMessage {
    Batch(Vec<crate::search::Hit>),
    /// Se descartan los resultados recibidos (el índice se desbordó y se recorre el disco).
    Reset,
    Done,
    /// macOS: Spotlight no indexa esta carpeta.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NoSpotlight,
}

impl Explorer {
    /// Ejecuta `work` en un hilo propio (puede esperar a otro proceso) y avisa si falla.
    fn launch(&mut self, work: impl FnOnce() -> io::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = rx.await {
                this.update(cx, |this, cx| {
                    let message = format!("{}: {error}", this.lang.t().open_failed);
                    this.set_notice(Notice::Error(message), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Abre un fichero local con la aplicación del sistema.
    pub fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.launch(move || launch::open(&path), cx);
    }

    /// Fichero local bajo el cursor (no carpetas).
    fn cursor_file(&self) -> Option<PathBuf> {
        let entry = self.cursor_entry()?;
        (self.source.is_local() && !entry.kind.is_dir()).then(|| self.cwd.join(&entry.name))
    }

    pub fn can_open_with(&self) -> bool {
        self.cursor_file().is_some()
    }

    /// Hace de fex el explorador predeterminado para carpetas (Linux, `xdg-mime`).
    pub fn set_default_file_manager(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async { crate::integration::set_default_file_manager() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.set_notice(Notice::Info(this.lang.t().default_set), cx),
                Err(error) => this.set_notice(Notice::Error(format!("xdg-mime: {error}")), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn open_with(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        #[cfg(target_os = "linux")]
        if let Some(path) = self.cursor_file() {
            self.launch(move || launch::open_with(&path), cx);
        }
        // macOS: elegir la aplicación (un .app) con el selector del sistema y abrir con `open -a`.
        #[cfg(target_os = "macos")]
        if let Some(path) = self.cursor_file() {
            let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: true,
                multiple: false,
                prompt: Some(self.lang.t().choose_app.into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(mut apps))) = receiver.await else { return };
                let Some(app) = apps.pop() else { return };
                this.update(cx, |this, cx| this.launch(move || launch::open_with_app(&app, &path), cx)).ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// El menú contextual se abrió en una zona vacía: la acción es sobre la carpeta actual,
    /// no sobre la fila con el cursor.
    fn take_background_menu(&mut self) -> bool {
        self.menu = None;
        self.background_action
    }

    /// Terminal en la carpeta seleccionada (si es una sola) o en la actual.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let targets = if self.take_background_menu() { Vec::new() } else { self.target_paths() };
        let dir = match targets.as_slice() {
            [single] if single.is_dir() => single.clone(),
            _ => self.cwd.clone(),
        };
        let missing = self.lang.t().no_terminal;
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(launch::terminal(&dir));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = rx.await {
                this.update(cx, |this, cx| {
                    let message = if error.kind() == io::ErrorKind::NotFound {
                        missing.to_owned()
                    } else {
                        format!("{}: {error}", this.lang.t().open_failed)
                    };
                    this.set_notice(Notice::Error(message), cx);
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Rutas (o URIs `s3://`) de la selección como texto; sin selección, la carpeta actual.
    /// No prepara un pegado de ficheros: es solo texto.
    pub fn copy_path(&mut self, cx: &mut Context<Self>) {
        let items = if self.take_background_menu() { Vec::new() } else { self.target_items() };
        let text = if items.is_empty() {
            match &self.source {
                crate::backend::Location::Local(path) => path.to_string_lossy().into_owned(),
                crate::backend::Location::S3(location) => match location.as_object() {
                    Some(object) => object.uri(),
                    None => return,
                },
                crate::backend::Location::Remote(location) => location.uri(),
            }
        } else {
            items.iter().map(Item::to_clipboard).collect::<Vec<_>>().join("\n")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_notice(Notice::Info(self.lang.t().path_copied), cx);
    }

    // ---------------------------------------------------------- propiedades ----

    pub fn show_properties(&mut self, cx: &mut Context<Self>) {
        let mut paths = if self.take_background_menu() { Vec::new() } else { self.target_paths() };
        if paths.is_empty() && self.source.is_local() {
            paths.push(self.cwd.clone());
        }
        if paths.is_empty() {
            return;
        }
        let single = match paths.as_slice() {
            [path] => Some(properties::single(path).map_err(|error| error.to_string())),
            _ => None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        // Un hilo propio, como los trabajos: recorrer un árbol enorme puede tardar minutos y no
        // debe ocupar los hilos que listan carpetas.
        let (tx, rx) = oneshot::channel();
        {
            let paths = paths.clone();
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                let _ = tx.send(properties::totals(&paths, &cancel));
            });
        }
        let task = cx.spawn(async move |this, cx| {
            let Ok(Some(totals)) = rx.await else { return };
            this.update(cx, |this, cx| {
                if let Modal::Properties(open) = &mut this.modal {
                    open.totals = Some(totals);
                    cx.notify();
                }
            })
            .ok();
        });
        self.modal = Modal::Properties(Properties { paths, single, totals: None, cancel, _task: Some(task) });
        cx.notify();
    }

    // ------------------------------------------------------- buscar dentro ----

    /// Abre la búsqueda recursiva en la carpeta actual. El índice en memoria empieza a llenarse
    /// ya, mientras se escribe (en macOS, solo si Spotlight no sirve).
    pub fn start_search(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let index = (!cfg!(target_os = "macos")).then(|| crate::search::Index::build(self.cwd.clone(), self.show_hidden));
        self.modal = Modal::Search(Search {
            input: LineInput::new(String::new(), 0),
            root: self.cwd.clone(),
            hits: Vec::new(),
            selected: 0,
            running: false,
            truncated: false,
            index,
            no_spotlight: false,
            cancel: Arc::new(AtomicBool::new(false)),
            _task: None,
        });
        cx.notify();
    }

    /// Lo escrito cambió: corta la consulta anterior y lanza otra. Con índice, cada tecla solo
    /// filtra memoria; sin él (o desbordado) se recorre el disco tras una pausa corta.
    pub(super) fn search_changed(&mut self, cx: &mut Context<Self>) {
        let show_hidden = self.show_hidden;
        let Modal::Search(state) = &mut self.modal else { return };
        state.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        state.cancel = cancel.clone();
        state.hits.clear();
        state.selected = 0;
        state.truncated = false;
        let query = state.input.text.clone();
        state.running = !crate::search::terms(&query).is_empty();
        if !state.running {
            state._task = None;
            return;
        }
        let root = state.root.clone();
        let index = state.index.clone();
        let use_spotlight = cfg!(target_os = "macos") && !state.no_spotlight;
        // Recorrer el disco por cada tecla es caro: se espera a que se deje de escribir.
        let pause = index.as_ref().is_none_or(|index| index.overflowed()) && !use_spotlight;
        state._task = Some(cx.spawn(async move |this, cx| {
            if pause {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
            }
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            {
                let cancel = cancel.clone();
                // Hilo propio: recorrer un disco entero no debe ocupar los hilos de listado.
                std::thread::spawn(move || {
                    let send = |batch| tx.unbounded_send(SearchMessage::Batch(batch)).is_ok();
                    #[cfg(target_os = "macos")]
                    if use_spotlight {
                        if crate::search::spotlight(&root, &query, show_hidden, &cancel, send).is_some() {
                            let _ = tx.unbounded_send(SearchMessage::Done);
                            return;
                        }
                        let _ = tx.unbounded_send(SearchMessage::NoSpotlight);
                        return;
                    }
                    let _ = use_spotlight;
                    let indexed = index.map(|index| index.query(&query, &cancel, send));
                    if matches!(indexed, None | Some(crate::search::Outcome::Overflow)) {
                        // Sin índice o demasiado grande: al disco, desde cero.
                        let _ = tx.unbounded_send(SearchMessage::Reset);
                        crate::search::search(&root, &query, show_hidden, &cancel, |batch| {
                            tx.unbounded_send(SearchMessage::Batch(batch)).is_ok()
                        });
                    }
                    let _ = tx.unbounded_send(SearchMessage::Done);
                });
            }
            while let Some(message) = futures::StreamExt::next(&mut rx).await {
                let alive = this
                    .update(cx, |this, cx| {
                        let Modal::Search(state) = &mut this.modal else { return false };
                        if !Arc::ptr_eq(&state.cancel, &cancel) {
                            return false;
                        }
                        match message {
                            SearchMessage::Batch(batch) => state.hits.extend(batch),
                            SearchMessage::Reset => state.hits.clear(),
                            SearchMessage::Done => {
                                state.running = false;
                                state.truncated = state.hits.len() >= crate::search::MAX_RESULTS;
                            }
                            SearchMessage::NoSpotlight => {
                                // Volumen sin Spotlight: índice propio y se repite la consulta.
                                state.no_spotlight = true;
                                state.index = Some(crate::search::Index::build(state.root.clone(), show_hidden));
                                this.search_changed(cx);
                                return false;
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }));
    }

    pub(super) fn search_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Modal::Search(state) = &mut self.modal {
            let last = state.hits.len().saturating_sub(1) as isize;
            state.selected = (state.selected as isize + delta).clamp(0, last.max(0)) as usize;
            cx.notify();
        }
    }

    /// Va al resultado: una carpeta se abre; un fichero queda seleccionado en la suya.
    pub fn open_search_hit(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Modal::Search(state) = &self.modal else { return };
        let Some(hit) = state.hits.get(index.unwrap_or(state.selected)) else { return };
        let (path, is_dir) = (hit.path.clone(), hit.is_dir);
        self.modal = Modal::None;
        if is_dir {
            self.navigate(path, None, cx);
        } else if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            self.navigate(parent.to_path_buf(), Some(name.to_os_string()), cx);
        }
    }

    // ---------------------------------------------------------- papelera ----

    /// Linux: lista la papelera en una ventana. macOS: la papelera es una carpeta y se abre.
    pub fn show_trash(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        #[cfg(target_os = "macos")]
        if let Some(home) = self.home.clone() {
            self.navigate(home.join(".Trash"), None, cx);
        }
        #[cfg(target_os = "linux")]
        {
            self.modal = Modal::Trash(TrashView { entries: None, selected: 0, confirm_empty: false });
            let task = cx.background_spawn(async { crate::trash_view::list() });
            cx.spawn(async move |this, cx| {
                let entries = task.await;
                this.update(cx, |this, cx| {
                    if let Modal::Trash(view) = &mut this.modal {
                        view.entries = Some(entries);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
        }
    }

    pub fn select_trash_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Modal::Trash(view) = &mut self.modal {
            view.selected = index;
            view.confirm_empty = false;
            cx.notify();
        }
    }

    /// Devuelve el elemento elegido a su sitio y va a esa carpeta con él seleccionado.
    pub fn restore_from_trash(&mut self, cx: &mut Context<Self>) {
        let Modal::Trash(view) = &self.modal else { return };
        let Some(Ok(entries)) = &view.entries else { return };
        let Some(entry) = entries.get(view.selected).cloned() else { return };
        if !self.can_start_job() {
            return;
        }
        self.modal = Modal::None;
        if let Some(parent) = entry.original.parent().filter(|parent| parent.is_dir()) {
            self.navigate(parent.to_path_buf(), None, cx);
        }
        self.run_job(
            super::jobs::Job::Undo(crate::undo::UndoKind::Trash),
            1,
            async move { crate::trash_view::restore(std::slice::from_ref(&entry)) },
            |_| None,
            cx,
        );
    }

    /// "Vaciar papelera": la primera vez pide confirmación; la segunda borra para siempre.
    pub fn empty_trash(&mut self, cx: &mut Context<Self>) {
        let can_start = self.can_start_job();
        let Modal::Trash(view) = &mut self.modal else { return };
        let Some(Ok(entries)) = &view.entries else { return };
        if entries.is_empty() || !can_start {
            return;
        }
        if !view.confirm_empty {
            view.confirm_empty = true;
            cx.notify();
            return;
        }
        let entries = entries.clone();
        self.modal = Modal::None;
        let n = entries.len();
        self.run_job(
            super::jobs::Job::Op(crate::ops::Op::Delete),
            n,
            async move { crate::trash_view::purge(&entries) },
            |_| None,
            cx,
        );
    }

    // ------------------------------------------------------------- permisos ----

    /// Alterna un bit de permisos (`0o400`, `0o200`…) del elemento de Propiedades.
    pub fn toggle_permission(&mut self, bit: u32, cx: &mut Context<Self>) {
        let Modal::Properties(props) = &self.modal else { return };
        let [path] = props.paths.as_slice() else { return };
        let Some(Ok(single)) = &props.single else { return };
        let mode = (single.mode ^ bit) & 0o7777;
        let path = path.clone();
        let result = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
        };
        match result {
            Ok(()) => {
                if let Modal::Properties(props) = &mut self.modal
                    && let Some(Ok(single)) = &mut props.single
                {
                    single.mode = (single.mode & !0o7777) | mode;
                }
            }
            Err(error) => self.set_notice(Notice::Error(format!("chmod: {error}")), cx),
        }
        cx.notify();
    }

    // ------------------------------------------------------------- buscar ----

    pub fn start_find(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.modal = Modal::Find(Find {
            input: LineInput::new(String::new(), 0),
            origin: self.selection.cursor,
            missing: false,
        });
        cx.notify();
    }

    /// Lo escrito cambió: saltar a la primera entrada que casa.
    pub(super) fn find_changed(&mut self, cx: &mut Context<Self>) {
        let Modal::Find(state) = &mut self.modal else { return };
        let query = state.input.text.clone();
        let hit = find::first(self.entries.iter().map(|entry| entry.search_key()), &query);
        state.missing = !query.is_empty() && hit.is_none();
        if let Some(ix) = hit {
            self.jump_to(ix, cx);
        }
    }

    /// Siguiente o anterior coincidencia.
    pub(super) fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Modal::Find(state) = &self.modal else { return };
        let keys = self.entries.iter().map(|entry| entry.search_key());
        if let Some(ix) = find::step(keys, &state.input.text, self.selection.cursor, forward) {
            self.jump_to(ix, cx);
        }
    }

    /// `Esc`: el cursor vuelve a donde estaba.
    pub(super) fn cancel_find(&mut self, cx: &mut Context<Self>) {
        if let Modal::Find(state) = std::mem::take(&mut self.modal) {
            self.jump_to(state.origin.min(self.entries.len().saturating_sub(1)), cx);
        }
    }

    fn jump_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.entries.len() {
            self.selection.select_only(ix);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            cx.notify();
        }
    }
}
