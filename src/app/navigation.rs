//! Navegación: listar en background, refrescar, ordenar, ir a rutas y abrir entradas.

use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, PathPromptOptions, ScrollStrategy};

use super::{DownloadRequest, Explorer, LocationInput, Modal, Rename};
use crate::{
    backend::Location,
    fs::{self, Entry, SortColumn},
    history::Step,
    input::LineInput,
    watch::DirWatcher,
};

/// Listados: los de navegar siempre; los refrescos (el watcher puede lanzar varios por
/// segundo) solo si tardan o fallan.
fn log_listing(source: &Location, refresh: bool, took: Duration, result: &io::Result<Vec<Entry>>) {
    use crate::telemetry;
    match result {
        Ok(_) if refresh && took < Duration::from_millis(100) => {}
        Ok(entries) => telemetry::event(
            "list",
            serde_json::json!({
                "backend": source.kind_name(),
                "entries": entries.len(),
                "ms": telemetry::ms(took),
                "refresh": refresh,
            }),
        ),
        Err(error) => telemetry::event(
            "list_error",
            serde_json::json!({
                "backend": source.kind_name(),
                "kind": format!("{:?}", error.kind()),
                "os_error": error.raw_os_error(),
                "msg": telemetry::scrub(&error.to_string()),
                "ms": telemetry::ms(took),
            }),
        ),
    }
}

impl Explorer {
    pub fn navigate(&mut self, dir: PathBuf, select: Option<OsString>, cx: &mut Context<Self>) {
        self.navigate_to(Location::Local(dir), select, cx);
    }

    /// `select` = nombre que debe quedar con el cursor (p. ej. la carpeta de la que se sube).
    /// Ir a otro sitio queda en el historial (Atrás).
    pub fn navigate_to(&mut self, location: Location, select: Option<OsString>, cx: &mut Context<Self>) {
        // Fuera de la carpeta personal (ver `crate::scope`): no se va. La primera carga (fex
        // lanzado desde otra carpeta, o «Mostrar en la carpeta» de otra app) abre la personal.
        if let Location::Local(path) = &location
            && !self.allows(path)
        {
            self.set_notice(super::jobs::Notice::Info(self.lang.t().outside_home), cx);
            match self.home.clone() {
                Some(home) if self.generation == 0 && self.allows(&home) => self.navigate(home, None, cx),
                _ => {}
            }
            return;
        }
        // `generation == 0`: primera carga, no hay de dónde venir.
        if location != self.source && self.generation > 0 {
            self.history.visit(self.current_step());
        }
        self.open_location(location, select, cx);
    }

    fn current_step(&self) -> Step<Location> {
        Step { location: self.source.clone(), cursor: self.cursor_entry().map(|entry| entry.name.clone()) }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(step) = self.history.back(self.current_step()) {
            self.open_location(step.location, step.cursor, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(step) = self.history.forward(self.current_step()) {
            self.open_location(step.location, step.cursor, cx);
        }
    }

    fn open_location(&mut self, location: Location, select: Option<OsString>, cx: &mut Context<Self>) {
        let refresh = location == self.source;
        if !refresh {
            // Las filas y las acciones pendientes pertenecen al directorio anterior.
            self.entries.clear();
            self.selection = Default::default();
            self.status_count = None;
            self.pending_rename = None;
        }
        // Un informe de errores sobrevive a la navegación. Renombrar sobrevive a un refresco.
        match self.modal {
            Modal::Errors(_) => {}
            Modal::Rename(_) if refresh => {}
            _ => self.modal = Modal::None,
        }
        self.menu = None;
        self.load(location, refresh, select.into_iter().collect(), cx);
    }

    /// Vuelve a listar la ubicación actual. `select` no vacío → esos nombres quedan seleccionados.
    pub fn reload(&mut self, select: Vec<OsString>, cx: &mut Context<Self>) {
        self.load(self.source.clone(), true, select, cx);
    }

    fn load(&mut self, location: Location, refresh: bool, select: Vec<OsString>, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        if let Location::Local(dir) = &location {
            self.cwd = dir.clone();
        }
        if !location.capabilities().watch {
            self.watcher = None;
        }
        self.source = location.clone();
        if !refresh {
            self.loading = true;
            self.error = None;
        }
        self._stat_task = None;
        cx.notify();

        let show_hidden = self.show_hidden;
        let started = Instant::now();
        // La ruta real, no el texto: un enlace simbólico no sirve para salir del límite.
        let scope = self.scope.clone().filter(|_| location.is_local());
        let outside = self.lang.t().outside_home;
        let listing = cx.background_spawn(async move {
            if let (Some(scope), Location::Local(dir)) = (&scope, &location) {
                scope.check(dir, outside)?;
            }
            location.list(show_hidden).await
        });

        self._list_task = Some(cx.spawn(async move |this, cx| {
            let result = listing.await;
            let took = started.elapsed();
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return; // hay una carga más reciente
                }
                this.loading = false;
                log_listing(&this.source, refresh, took, &result);
                match result {
                    Ok(entries) => this.apply_listing(entries, refresh, select, took, generation, cx),
                    Err(e) if this.source.is_local() && refresh && e.kind() == io::ErrorKind::NotFound => {
                        // Han borrado el directorio actual: subir al primer ancestro que exista.
                        let up = this.cwd.ancestors().skip(1).find(|p| p.is_dir()).map(Path::to_path_buf);
                        if let Some(up) = up {
                            this.navigate(up, None, cx);
                        }
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.selection.clear_marks();
                        this.error = Some(e.to_string());
                        // Contraseña, huella de un servidor nuevo, FTP sin cifrar: preguntar.
                        if matches!(this.source, Location::Remote(_)) && crate::remote::as_prompt(&e).is_some() {
                            this.remote_error(&e, super::servers::Retry::Reload, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn apply_listing(
        &mut self,
        entries: Vec<Entry>,
        refresh: bool,
        select: Vec<OsString>,
        took: Duration,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let previous = self.cursor_entry().map(|e| e.name.clone());
        self.entries = entries;
        fs::sort_entries(&mut self.entries, self.sort_column, self.sort_descending);
        self.error = None;
        self.selection.restore(&self.entries, refresh, &select, previous);
        let cursor = self.selection.cursor;
        if !refresh {
            self.scroll.scroll_to_item(cursor, ScrollStrategy::Center);
        } else if !select.is_empty() {
            self.scroll.scroll_to_item(cursor, ScrollStrategy::Nearest);
        }

        let pos = |name: &OsString, entries: &[Entry]| entries.iter().position(|e| &e.name == name);
        if let Some(name) = self.pending_rename.take()
            && let Some(ix) = pos(&name, &self.entries)
        {
            self.selection.select_only(ix);
            let mut input = LineInput::new(name.to_string_lossy().into_owned(), 0);
            input.select_all();
            self.modal = Modal::Rename(Rename { original: name, input });
        }
        if let Modal::Rename(r) = &self.modal
            && pos(&r.original, &self.entries).is_none()
        {
            self.modal = Modal::None;
        }

        self.status_count = Some((self.entries.len(), took.as_secs_f64() * 1e3));
        self.refresh_free_space(cx);
        let caps = self.caps();
        if caps.watch {
            self.watch_cwd();
        }
        if caps.stat_pass {
            self.start_stat_pass(generation, cx);
        }
    }

    /// Espacio libre del disco actual. Tras cada listado (también los refrescos que siguen a
    /// copiar o borrar). En background: en un disco de red `statvfs` puede tardar.
    fn refresh_free_space(&mut self, cx: &mut Context<Self>) {
        if !self.source.is_local() {
            self.free_space = None;
            return;
        }
        let dir = self.cwd.clone();
        let task = cx.background_spawn(async move { (crate::fs::free_space(&dir).ok(), dir) });
        cx.spawn(async move |this, cx| {
            let (space, dir) = task.await;
            this.update(cx, |this, cx| {
                // Si mientras tanto se navegó a otro sitio, el dato ya no vale.
                if this.cwd == dir && this.source.is_local() && this.free_space != space {
                    this.free_space = space;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn watch_cwd(&mut self) {
        if self.watcher.is_none() {
            self.watcher = DirWatcher::new(self.watch_tx.clone()).ok();
        }
        if let Some(w) = &mut self.watcher {
            w.watch(&self.cwd);
        }
    }

    /// Segunda pasada: tamaño y fecha, sin bloquear el primer pintado del listado.
    fn start_stat_pass(&mut self, generation: u64, cx: &mut Context<Self>) {
        let dir = self.cwd.clone();
        let names: Vec<OsString> = self.entries.iter().map(|e| e.name.clone()).collect();
        let stats = cx.background_spawn(async move { fs::stat_all(&dir, names) });
        self._stat_task = Some(cx.spawn(async move |this, cx| {
            let stats = stats.await;
            this.update(cx, |this, cx| {
                if this.generation != generation || stats.len() != this.entries.len() {
                    return;
                }
                let stats: HashMap<_, _> =
                    stats.into_iter().map(|(name, size, modified)| (name, (size, modified))).collect();
                for entry in &mut this.entries {
                    if let Some(&(size, modified)) = stats.get(&entry.name) {
                        entry.size = size;
                        entry.modified = modified;
                    }
                }
                this.sort_listing();
                cx.notify();
            })
            .ok();
        }));
    }

    fn sort_listing(&mut self) {
        let selected = self.cursor_entry().map(|entry| entry.name.clone());
        fs::sort_entries(&mut self.entries, self.sort_column, self.sort_descending);
        self.selection.follow(selected, &self.entries);
    }

    pub fn change_sort(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        if self.sort_column == column {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort_column = column;
            self.sort_descending = false;
        }
        self.prefs.sort = Some(self.sort_column);
        self.prefs.descending = Some(self.sort_descending);
        self.save_prefs(cx);
        self.sort_listing();
        self.scroll.scroll_to_item(self.selection.cursor, ScrollStrategy::Nearest);
        cx.notify();
    }

    // ------------------------------------------------------- ir a una ruta ----

    pub fn edit_location(&mut self, cx: &mut Context<Self>) {
        let mut input = LineInput::new(self.cwd.to_string_lossy().into_owned(), 0);
        input.select_all();
        self.modal = Modal::Location(LocationInput::Local(input));
        self.menu = None;
        cx.notify();
    }

    pub fn commit_location(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.modal, Modal::Location(_)) {
            return;
        }
        let Modal::Location(location) = std::mem::take(&mut self.modal) else { return };
        match location {
            // smb://, dav://, mtp://…: lo monta el sistema y se entra en su carpeta local.
            LocationInput::Local(input) if crate::network::is_network_uri(input.text.trim()) => {
                self.connect_network(input.text.trim().to_owned(), None, cx)
            }
            LocationInput::Local(input) => self.navigate(self.resolve_local_path(&input.text), None, cx),
            LocationInput::DownloadDestination(input, request) => {
                self.start_download(request, self.resolve_local_path(&input.text), cx);
            }
        }
    }

    /// Admite rutas absolutas, relativas al directorio actual, `~` y `~/…`.
    pub fn resolve_local_path(&self, input: &str) -> PathBuf {
        if input == "~" {
            self.home.clone().unwrap_or_else(|| self.cwd.clone())
        } else if let Some(suffix) = input.strip_prefix("~/") {
            self.home.as_ref().unwrap_or(&self.cwd).join(suffix)
        } else {
            self.cwd.join(input)
        }
    }

    pub fn open_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.cursor_entry() else { return };
        if let Some(location) = self.source.child(entry) {
            self.navigate_to(location, None, cx);
        } else if self.caps().open_files {
            let path = self.cwd.join(&entry.name);
            self.open_file(path, cx);
        } else if let Some(crate::backend::Item::Remote(item)) = self.source.item(entry) {
            self.open_remote_file(item, cx);
        }
    }

    /// Abre un fichero de un servidor: se baja a la caché y se abre con la aplicación del
    /// sistema. Es una copia: lo que se cambie ahí no vuelve al servidor.
    fn open_remote_file(&mut self, item: crate::remote::RemotePath, cx: &mut Context<Self>) {
        self.set_notice(super::jobs::Notice::Info(self.lang.t().opening_copy), cx);
        let progress = crate::ops::Progress::default();
        let task = cx.background_spawn(async move {
            let cache = crate::config::cache_dir()?.join("remote");
            std::fs::create_dir_all(&cache)?;
            let dir = tempfile::Builder::new().prefix("open-").tempdir_in(&cache)?.keep();
            let report = crate::remote::ops::download(&[item], &dir, crate::ops::Op::Copy, &progress);
            match (report.created_paths.into_iter().next(), report.errors.into_iter().next()) {
                (Some(path), _) => Ok(path),
                (None, Some(crate::ops::OpError::Io(_, error))) => Err(error),
                (None, _) => Err(io::Error::other("no se pudo descargar")),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(path) => this.open_file(path, cx),
                Err(error) => this.remote_error(&error, super::servers::Retry::Reload, cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some((Location::Local(parent), _)) = self.source.parent()
            && !self.allows(&parent)
        {
            return; // en el borde del límite: no hay más arriba
        }
        if let Some((parent, child)) = self.source.parent() {
            self.navigate_to(parent, Some(child), cx);
        } else if !self.source.is_local() {
            self.navigate(self.cwd.clone(), None, cx);
        }
    }

    // ------------------------------------------------------------------ S3 ----

    pub fn download_selection(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_job() || !self.caps().download {
            return;
        }
        let items = self.target_items();
        if items.is_empty() {
            return;
        }
        let request = DownloadRequest { items };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.lang.t().download_destination.into()),
        });
        self.menu = None;
        self.download_prompt = Some(cx.spawn(async move |this, cx| {
            let response = receiver.await;
            this.update(cx, |this, cx| {
                this.download_prompt = None;
                match response {
                    Ok(Ok(None)) => {}
                    Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                        this.start_download(request, paths.pop().unwrap(), cx);
                    }
                    // Sin diálogo nativo (portal ausente): pedir la ruta en la barra.
                    _ => {
                        let mut input = LineInput::new(this.cwd.to_string_lossy().into_owned(), 0);
                        input.select_all();
                        this.modal = Modal::Location(LocationInput::DownloadDestination(input, request));
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Descargar = pegar en un directorio local elegido (copia, con deshacer a la papelera).
    fn start_download(&mut self, request: DownloadRequest, directory: PathBuf, cx: &mut Context<Self>) {
        let progress = self.jobs.progress.clone();
        let label = self.lang.t().copy_suffix;
        let items = request.items;
        let n = items.len();
        let work = crate::backend::paste(items, Location::Local(directory), crate::ops::Op::Copy, label, progress);
        self.run_job(super::jobs::Job::Download, n, work, |report| crate::backend::paste_undo(report, crate::ops::Op::Copy), cx);
    }
}
