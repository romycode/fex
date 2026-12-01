//! Vista previa rápida (Espacio), miniaturas y vista de iconos.
//!
//! - **Vista previa**: imágenes a tamaño de ventana, texto (los primeros 64 KB) o los datos del
//!   elemento. Con la vista previa abierta, ↑/↓ cambian de elemento, como en Finder.
//! - **Miniaturas**: en segundo plano y solo para las filas visibles, como mucho tres a la vez.
//!   Se guardan en la caché estándar (ver [`crate::thumbnail`]).
//! - **Vista de iconos**: una cuadrícula; ↑/↓ saltan una fila entera y ←/→ van de uno en uno.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

use gpui::{AppContext, Context};

use super::{Explorer, Modal};
use crate::backend::Location;

/// Texto que se lee como mucho para la vista previa.
const TEXT_LIMIT: usize = 64 * 1024;
/// Miniaturas que se hacen a la vez.
const THUMB_WORKERS: usize = 3;

pub enum PreviewContent {
    Loading,
    Image(PathBuf),
    Text(String),
    /// Ni imagen ni texto: solo los datos del elemento.
    Info,
}

pub struct Preview {
    pub name: String,
    pub content: PreviewContent,
}

#[derive(Clone)]
pub enum Thumb {
    Pending,
    Ready(PathBuf),
    Failed,
}

#[derive(Default)]
pub struct Thumbs {
    pub map: HashMap<PathBuf, Thumb>,
    queue: VecDeque<PathBuf>,
    running: usize,
}

/// ¿Parece texto? Sin bytes nulos en lo leído y UTF-8 válido (salvo un carácter cortado al final).
fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none() && error.valid_up_to() + 4 > bytes.len(),
    }
}

/// Lee el principio de un fichero para la vista previa.
fn load_preview(path: PathBuf) -> PreviewContent {
    if crate::thumbnail::supported(&path) || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
        return PreviewContent::Image(path);
    }
    let Ok(file) = std::fs::File::open(&path) else { return PreviewContent::Info };
    let mut bytes = Vec::with_capacity(TEXT_LIMIT);
    if std::io::Read::read_to_end(&mut std::io::Read::take(file, TEXT_LIMIT as u64), &mut bytes).is_err() || !looks_like_text(&bytes)
    {
        return PreviewContent::Info;
    }
    PreviewContent::Text(String::from_utf8_lossy(&bytes).into_owned())
}

impl Explorer {
    // --------------------------------------------------------- vista previa ----

    /// Espacio: abre (o cierra) la vista previa del elemento del cursor.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if matches!(self.modal, Modal::Preview(_)) {
            self.modal = Modal::None;
        } else {
            self.load_preview_for_cursor(cx);
        }
        cx.notify();
    }

    pub(super) fn load_preview_for_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.cursor_entry() else { return };
        let name = self.source.entry_label(entry);
        let local = match &self.source {
            Location::Local(dir) if !entry.kind.is_dir() => Some(dir.join(&entry.name)),
            _ => None,
        };
        let Some(path) = local else {
            // Carpetas y elementos remotos: sus datos, sin leer contenido.
            self.modal = Modal::Preview(Preview { name, content: PreviewContent::Info });
            return;
        };
        self.modal = Modal::Preview(Preview { name: name.clone(), content: PreviewContent::Loading });
        let task = cx.background_spawn(async move { load_preview(path) });
        cx.spawn(async move |this, cx| {
            let content = task.await;
            this.update(cx, |this, cx| {
                // Solo si sigue abierta y en el mismo elemento.
                if let Modal::Preview(preview) = &mut this.modal
                    && preview.name == name
                {
                    preview.content = content;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// ↑/↓ con la vista previa abierta: cambia de elemento.
    pub(super) fn preview_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.move_cursor(delta, false, cx);
        self.load_preview_for_cursor(cx);
    }

    // ------------------------------------------------------------ miniaturas ----

    /// La miniatura de una entrada local, si ya está; si no, se pide.
    pub(super) fn thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Option<PathBuf> {
        match self.thumbs.map.get(&path) {
            Some(Thumb::Ready(thumb)) => return Some(thumb.clone()),
            Some(Thumb::Pending | Thumb::Failed) => return None,
            None => {}
        }
        // Sin límite la caché de la sesión crecería sin fin con carpetas enormes.
        if self.thumbs.map.len() > 20_000 {
            self.thumbs.map.retain(|_, thumb| matches!(thumb, Thumb::Pending));
        }
        self.thumbs.map.insert(path.clone(), Thumb::Pending);
        self.thumbs.queue.push_back(path);
        self.pump_thumbnails(cx);
        None
    }

    fn pump_thumbnails(&mut self, cx: &mut Context<Self>) {
        while self.thumbs.running < THUMB_WORKERS {
            let Some(path) = self.thumbs.queue.pop_back() else { return };
            self.thumbs.running += 1;
            let task = cx.background_spawn({
                let path = path.clone();
                async move { crate::thumbnail::get(&path) }
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    this.thumbs.running -= 1;
                    this.thumbs.map.insert(path, result.map_or(Thumb::Failed, Thumb::Ready));
                    this.pump_thumbnails(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    // ------------------------------------------------------- vista de iconos ----

    pub fn set_grid(&mut self, grid: bool, cx: &mut Context<Self>) {
        self.grid = grid;
        self.prefs.grid = Some(grid);
        self.save_prefs(cx);
        cx.notify();
    }

    /// Lo que salta ↑/↓: una fila de la cuadrícula, o una fila de la lista.
    pub fn vertical_step(&self) -> isize {
        if self.grid { self.grid_cols.get().max(1) as isize } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_detection() {
        assert!(looks_like_text(b"hola\nmundo"));
        assert!(looks_like_text("niño".as_bytes()));
        // Un carácter de varios bytes cortado al final del trozo leído sigue siendo texto.
        assert!(looks_like_text(&"ñ".as_bytes()[..1]));
        assert!(!looks_like_text(b"\x00\x01binario"));
        assert!(!looks_like_text(b"\xff\xfe\xfd mal"));
    }

    #[test]
    fn previews_images_text_and_binaries() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "contenido").unwrap();
        std::fs::write(dir.path().join("b.bin"), [0u8, 1, 2]).unwrap();
        assert!(matches!(load_preview(dir.path().join("a.txt")), PreviewContent::Text(t) if t == "contenido"));
        assert!(matches!(load_preview(dir.path().join("b.bin")), PreviewContent::Info));
        assert!(matches!(load_preview(dir.path().join("c.PNG")), PreviewContent::Image(_)));
    }
}
