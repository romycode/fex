//! Arrastrar y soltar: filas de la lista hacia carpetas (de la lista o de la barra lateral),
//! archivos de otras aplicaciones hacia fex, y archivos de fex hacia otras aplicaciones.
//!
//! Como en Nautilus y Finder: dentro del mismo sistema de ficheros se mueve, entre discos se
//! copia. `Ctrl` (`⌥` en macOS) fuerza copiar y `Shift` (`⌘` en macOS) fuerza mover.

use std::{os::unix::fs::MetadataExt, path::PathBuf, sync::Arc};

use gpui::{Context, ExternalDragPayload, ExternalPaths, FileDragPaths, Modifiers, Render, Window, div, prelude::*, px};

use super::Explorer;
use crate::{
    backend::{Item, Location},
    icons::Icon,
    ops::Op,
    theme::Theme,
};

/// Lo que se arrastra desde la lista.
#[derive(Clone)]
pub struct DraggedItems {
    pub items: Arc<Vec<Item>>,
    /// Rutas locales con "es carpeta", para ofrecerlas a otras aplicaciones.
    pub local: Arc<Vec<(PathBuf, bool)>>,
    pub label: String,
    pub theme: Theme,
}

impl DraggedItems {
    pub fn external_payload(&self) -> Option<ExternalDragPayload> {
        (!self.local.is_empty()).then(|| ExternalDragPayload::Files(FileDragPaths::new(self.local.iter().cloned())))
    }

    /// No se puede soltar una carpeta dentro de sí misma (ni en la carpeta donde ya está).
    pub fn can_drop_into(&self, dest: &Location) -> bool {
        self.items.iter().any(|item| !is_same_or_parent(item, dest))
    }
}

/// `dest` es el propio elemento o la carpeta donde ya está.
fn is_same_or_parent(item: &Item, dest: &Location) -> bool {
    match (item, dest) {
        (Item::Local(path), Location::Local(dir)) => path == dir || path.parent() == Some(dir.as_path()) || dir.starts_with(path),
        _ => false,
    }
}

/// Vista previa que sigue al puntero.
impl Render for DraggedItems {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(t.accent)
            .bg(t.popover)
            .shadow_md()
            .text_sm()
            .text_color(t.text)
            .child(Icon::Copy.el(14.).text_color(t.accent))
            .child(div().max_w(px(260.)).truncate().child(self.label.clone()))
    }
}

/// Copiar o mover al soltar `items` en `dest`.
pub fn drop_op(items: &[Item], dest: &Location, modifiers: &Modifiers) -> Op {
    let (force_copy, force_move) = if cfg!(target_os = "macos") {
        (modifiers.alt, modifiers.platform)
    } else {
        (modifiers.control, modifiers.shift)
    };
    if force_copy {
        return Op::Copy;
    }
    if force_move {
        return Op::Move;
    }
    let Location::Local(dir) = dest else { return Op::Copy };
    let Ok(dest_dev) = std::fs::metadata(dir).map(|meta| meta.dev()) else { return Op::Copy };
    let same_device = items.iter().all(|item| match item {
        Item::Local(path) => std::fs::symlink_metadata(path).is_ok_and(|meta| meta.dev() == dest_dev),
        Item::S3(_) | Item::Remote(_) => false,
    });
    if same_device { Op::Move } else { Op::Copy }
}

impl Explorer {
    /// Valor de arrastre para la fila `ix`: toda la selección si la fila está seleccionada.
    pub(super) fn dragged_for(&self, ix: usize, selected: Option<&DraggedItems>, theme: Theme) -> Option<DraggedItems> {
        // Arrastrar dentro del campo de renombrar selecciona texto, no mueve la fila.
        if let super::Modal::Rename(rename) = &self.modal
            && self.entries.get(ix).is_some_and(|entry| entry.name == rename.original)
        {
            return None;
        }
        if let Some(selected) = selected
            && self.selection.is_selected(ix, &self.entries.get(ix)?.name)
        {
            return Some(selected.clone());
        }
        let entry = self.entries.get(ix)?;
        let item = self.source.item(entry)?;
        Some(dragged(vec![(item, entry.kind.is_dir())], self.lang, theme))
    }

    /// La selección como valor de arrastre (una vez por pintado, no por fila).
    pub(super) fn dragged_selection(&self, theme: Theme) -> Option<DraggedItems> {
        if self.selection.marked_len() == 0 {
            return None;
        }
        let items: Vec<(Item, bool)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(i, entry)| self.selection.is_selected(*i, &entry.name))
            .filter_map(|(_, entry)| Some((self.source.item(entry)?, entry.kind.is_dir())))
            .collect();
        (!items.is_empty()).then(|| dragged(items, self.lang, theme))
    }

    pub fn drop_items(&mut self, dragged: &DraggedItems, dest: Location, modifiers: &Modifiers, cx: &mut Context<Self>) {
        let items: Vec<Item> = dragged.items.iter().filter(|item| !is_same_or_parent(item, &dest)).cloned().collect();
        if items.is_empty() {
            return;
        }
        let op = drop_op(&items, &dest, modifiers);
        self.paste_items(items, dest, op, cx);
    }

    /// Archivos soltados desde otra aplicación.
    pub fn drop_external(&mut self, paths: &ExternalPaths, dest: Location, modifiers: &Modifiers, cx: &mut Context<Self>) {
        let items: Vec<Item> = paths
            .paths()
            .iter()
            .map(|path| Item::Local(path.clone()))
            .filter(|item| !is_same_or_parent(item, &dest))
            .collect();
        if items.is_empty() {
            return;
        }
        let op = drop_op(&items, &dest, modifiers);
        self.paste_items(items, dest, op, cx);
    }
}

fn dragged(items: Vec<(Item, bool)>, lang: crate::i18n::Lang, theme: Theme) -> DraggedItems {
    let label = match items.as_slice() {
        [(item, _)] => item.name(),
        _ => format!("{} {}", items.len(), lang.items(items.len())),
    };
    let local = items
        .iter()
        .filter_map(|(item, is_dir)| match item {
            Item::Local(path) => Some((path.clone(), *is_dir)),
            Item::S3(_) | Item::Remote(_) => None,
        })
        .collect();
    DraggedItems {
        items: Arc::new(items.into_iter().map(|(item, _)| item).collect()),
        local: Arc::new(local),
        label,
        theme,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_force_the_operation_and_same_disk_moves() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("dest")).unwrap();
        std::fs::write(dir.path().join("f"), "").unwrap();
        let items = [Item::Local(dir.path().join("f"))];
        let dest = Location::Local(dir.path().join("dest"));
        assert_eq!(drop_op(&items, &dest, &Modifiers::default()), Op::Move);
        let copy = if cfg!(target_os = "macos") {
            Modifiers { alt: true, ..Default::default() }
        } else {
            Modifiers { control: true, ..Default::default() }
        };
        assert_eq!(drop_op(&items, &dest, &copy), Op::Copy);
    }

    #[test]
    fn cannot_drop_into_itself_or_where_it_already_is() {
        let item = Item::Local(PathBuf::from("/a/b"));
        assert!(is_same_or_parent(&item, &Location::Local(PathBuf::from("/a"))));
        assert!(is_same_or_parent(&item, &Location::Local(PathBuf::from("/a/b"))));
        assert!(is_same_or_parent(&item, &Location::Local(PathBuf::from("/a/b/c"))));
        assert!(!is_same_or_parent(&item, &Location::Local(PathBuf::from("/a/bc"))));
        assert!(!is_same_or_parent(&item, &Location::Local(PathBuf::from("/x"))));
    }
}
