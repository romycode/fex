//! Pestañas, vista en dos paneles y ventanas nuevas.
//!
//! El estado de una vista (dónde está, qué lista, su historial, selección y scroll) vive en los
//! campos de [`Explorer`] para la vista activa. Las pestañas de fondo y el otro panel guardan
//! el suyo en un [`View`]; activarlos es intercambiar. Así el resto de la app sigue hablando
//! con `self.source`, `self.entries`… sin saber que hay más vistas.
//!
//! Al activar una vista se vuelve a listar (se ve al instante la lista guardada y se refresca
//! en segundo plano): lo que haya cambiado mientras estaba de fondo aparece solo.

use std::path::PathBuf;

use gpui::{App, AppContext, Bounds, Context, UniformListScrollHandle, WindowBackgroundAppearance, WindowBounds, WindowOptions, px, size};

use super::{Explorer, Modal, selection::Selection};
use crate::{backend::Location, fs::Entry, history::History};

/// Lo que define una vista que no está activa.
pub struct View {
    pub source: Location,
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    pub history: History<Location>,
    pub selection: Selection,
    pub scroll: UniformListScrollHandle,
    pub status_count: Option<(usize, f64)>,
    pub free_space: Option<(u64, u64)>,
    pub error: Option<String>,
}

impl View {
    /// Nombre corto para la pestaña o la cabecera del panel.
    pub fn label(&self, home: Option<&std::path::Path>, home_label: &str) -> String {
        location_label(&self.source, home, home_label)
    }
}

pub fn location_label(location: &Location, home: Option<&std::path::Path>, home_label: &str) -> String {
    match location {
        Location::Local(path) if Some(path.as_path()) == home => home_label.to_owned(),
        Location::Local(path) => path.file_name().map_or_else(|| "/".to_owned(), |name| name.to_string_lossy().into_owned()),
        Location::S3(location) => location.label(),
        Location::Remote(location) => location.label(),
    }
}

impl Explorer {
    /// Saca la vista activa (la deja vacía hasta que se ponga otra).
    fn take_view(&mut self) -> View {
        // Lo que estuviera cargando era para esta vista: se descarta.
        self.generation += 1;
        self._list_task = None;
        self._stat_task = None;
        View {
            source: self.source.clone(),
            cwd: self.cwd.clone(),
            entries: std::mem::take(&mut self.entries),
            history: std::mem::take(&mut self.history),
            selection: std::mem::take(&mut self.selection),
            scroll: std::mem::replace(&mut self.scroll, UniformListScrollHandle::new()),
            status_count: self.status_count.take(),
            free_space: self.free_space.take(),
            error: self.error.take(),
        }
    }

    /// Pone `view` como activa y la refresca.
    fn put_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.source = view.source;
        self.cwd = view.cwd;
        self.entries = view.entries;
        self.history = view.history;
        self.selection = view.selection;
        self.scroll = view.scroll;
        self.status_count = view.status_count;
        self.free_space = view.free_space;
        self.error = view.error;
        self.modal = Modal::None;
        self.menu = None;
        self.reload(Vec::new(), cx);
    }

    /// Una vista nueva en `location`, sin historial.
    fn fresh_view(&self, location: Location) -> View {
        View {
            cwd: match &location {
                Location::Local(path) => path.clone(),
                _ => self.cwd.clone(),
            },
            source: location,
            entries: Vec::new(),
            history: History::default(),
            selection: Selection::default(),
            scroll: UniformListScrollHandle::new(),
            status_count: None,
            free_space: None,
            error: None,
        }
    }

    // ------------------------------------------------------------ pestañas ----

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Pestaña nueva en la carpeta actual (o en `location`), y se pasa a ella.
    pub fn new_tab(&mut self, location: Option<Location>, cx: &mut Context<Self>) {
        let location = location.unwrap_or_else(|| self.source.clone());
        let current = self.take_view();
        self.tabs[self.active_tab] = Some(current);
        self.active_tab += 1;
        self.tabs.insert(self.active_tab, None);
        let view = self.fresh_view(location);
        self.put_view(view, cx);
    }

    /// Abre en una pestaña nueva la carpeta del cursor (o la actual).
    pub fn open_in_new_tab(&mut self, cx: &mut Context<Self>) {
        let location = self.cursor_entry().and_then(|entry| self.source.child(entry));
        self.new_tab(location, cx);
    }

    pub fn activate_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index == self.active_tab || index >= self.tabs.len() {
            return;
        }
        let Some(target) = self.tabs[index].take() else { return };
        let current = self.take_view();
        self.tabs[self.active_tab] = Some(current);
        self.active_tab = index;
        self.put_view(target, cx);
    }

    /// Siguiente (`1`) o anterior (`-1`) pestaña, dando la vuelta.
    pub fn cycle_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.tabs.len() as isize;
        if count > 1 {
            let index = (self.active_tab as isize + delta).rem_euclid(count) as usize;
            self.activate_tab(index, cx);
        }
    }

    /// Cierra una pestaña. La última no se cierra (la ventana se cierra con su botón).
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        if index != self.active_tab {
            self.tabs.remove(index);
            if index < self.active_tab {
                self.active_tab -= 1;
            }
            cx.notify();
            return;
        }
        self.tabs.remove(index);
        self.active_tab = index.min(self.tabs.len() - 1);
        let Some(next) = self.tabs[self.active_tab].take() else { return };
        self.take_view();
        self.put_view(next, cx);
    }

    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        self.close_tab(self.active_tab, cx);
    }

    /// Etiquetas de las pestañas, en orden.
    pub fn tab_labels(&self) -> Vec<String> {
        let home = self.home.as_deref();
        let home_label = self.lang.t().home;
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| match tab {
                _ if i == self.active_tab => location_label(&self.source, home, home_label),
                Some(view) => view.label(home, home_label),
                None => String::new(),
            })
            .collect()
    }

    // --------------------------------------------------------- dos paneles ----

    /// Muestra u oculta el segundo panel. Se abre en la misma carpeta.
    pub fn toggle_split(&mut self, cx: &mut Context<Self>) {
        if self.other.take().is_some() {
            self.active_left = true;
        } else {
            self.other = Some(self.fresh_view(self.source.clone()));
            self.refresh_other(cx);
        }
        cx.notify();
    }

    /// Pasa el teclado al otro panel.
    pub fn focus_other_pane(&mut self, cx: &mut Context<Self>) {
        let Some(other) = self.other.take() else { return };
        let current = self.take_view();
        self.other = Some(current);
        self.active_left = !self.active_left;
        self.put_view(other, cx);
    }

    /// Lista de nuevo el panel inactivo, en segundo plano (tras una operación, por ejemplo).
    pub fn refresh_other(&mut self, cx: &mut Context<Self>) {
        let Some(other) = &self.other else { return };
        let location = other.source.clone();
        let show_hidden = self.show_hidden;
        let task = cx.background_spawn({
            let location = location.clone();
            async move { location.list(show_hidden).await }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let (column, descending) = (this.sort_column, this.sort_descending);
                // Solo si el otro panel sigue en el mismo sitio.
                let Some(other) = this.other.as_mut().filter(|other| other.source == location) else { return };
                match result {
                    Ok(mut entries) => {
                        crate::fs::sort_entries(&mut entries, column, descending);
                        other.status_count = Some((entries.len(), 0.));
                        other.entries = entries;
                        other.error = None;
                    }
                    Err(error) => {
                        other.entries.clear();
                        other.error = Some(error.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copia o mueve la selección a la carpeta del otro panel (como los gestores de dos paneles).
    pub fn paste_into_other_pane(&mut self, op: crate::ops::Op, cx: &mut Context<Self>) {
        let Some(dest) = self.other.as_ref().map(|other| other.source.clone()) else { return };
        let items = self.target_items();
        if !items.is_empty() {
            self.paste_items(items, dest, op, cx);
        }
    }

    // ------------------------------------------------------------- ventanas ----

    /// Ventana nueva en la carpeta actual.
    pub fn new_window(&mut self, cx: &mut Context<Self>) {
        let dir = self.cwd.clone();
        let (mode, lang) = (self.mode, self.lang);
        cx.defer(move |cx| {
            open_window(cx, dir, None, move |explorer, _| {
                explorer.mode = mode;
                explorer.lang = lang;
            });
        });
    }
}

/// Abre una ventana de fex en `dir`. La usan el arranque y "Nueva ventana".
/// `bounds = None`: tamaño guardado (o por defecto), centrada.
pub fn open_window(
    cx: &mut App,
    dir: PathBuf,
    bounds: Option<WindowBounds>,
    configure: impl FnOnce(&mut Explorer, &mut Context<Explorer>) + 'static,
) -> Option<gpui::WindowHandle<Explorer>> {
    let bounds = bounds.unwrap_or_else(|| {
        let saved = crate::prefs::load();
        let (mut width, mut height) = saved.window.unwrap_or((1000., 640.));
        if let Some(display) = cx.primary_display() {
            let screen = display.bounds().size;
            width = width.min(screen.width.as_f32());
            height = height.min(screen.height.as_f32());
        }
        let centered = Bounds::centered(None, size(px(width), px(height)), cx);
        if saved.maximized == Some(true) { WindowBounds::Maximized(centered) } else { WindowBounds::Windowed(centered) }
    });
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        window_bounds: Some(bounds),
        app_id: Some("fex".into()),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    if let Some(titlebar) = &mut options.titlebar {
        // El marco llega al borde de arriba y se conservan los botones nativos.
        titlebar.appears_transparent = true;
    }
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            let mut explorer = Explorer::new(dir, window, cx);
            configure(&mut explorer, cx);
            explorer
        });
        // No cerrar con una operación de ficheros a medias.
        let closing = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| closing.upgrade().is_none_or(|view| !view.read(cx).is_busy()));
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    })
    .ok()
}

/// Abre una ventana para lo que pide otra aplicación: una carpeta, o la carpeta de un fichero
/// con él seleccionado.
pub fn open_target(cx: &mut App, target: crate::integration::Target) {
    use crate::integration::Target;
    match target {
        Target::Folder(dir) => {
            open_window(cx, dir, None, |_, _| {});
        }
        Target::Item { dir, name } => {
            open_window(cx, dir.clone(), None, move |explorer, cx| explorer.navigate(dir, Some(name), cx));
        }
    }
}
