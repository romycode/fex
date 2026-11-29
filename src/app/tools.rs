//! Acciones que no cambian ficheros: abrir con otra aplicación, abrir una terminal, copiar la
//! ruta, ver propiedades y buscar en la carpeta. La lógica vive en [`crate::launch`],
//! [`crate::properties`] y [`crate::find`].

use std::{
    io,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use futures::channel::oneshot;
use gpui::{ClipboardItem, Context, ScrollStrategy};

use super::{Explorer, Find, Modal, Properties, jobs::Notice};
use crate::{backend::Item, find, input::LineInput, launch, properties};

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
        cfg!(target_os = "linux") && self.cursor_file().is_some()
    }

    pub fn open_with(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        #[cfg(target_os = "linux")]
        if let Some(path) = self.cursor_file() {
            self.launch(move || launch::open_with(&path), cx);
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
