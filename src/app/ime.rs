//! Entrada de texto del sistema (IME, composición de caracteres) para los campos de una línea:
//! renombrar, ruta, paleta, buscar en la carpeta y buscar en subcarpetas.
//!
//! El campo activo registra un `ElementInputHandler` al pintarse (`view::text_field`); el sistema
//! escribe a través de estos métodos. Las teclas que ya trata `on_key` paran la propagación
//! para que el sistema no las escriba dos veces.

use std::ops::Range;

use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};

use super::{Explorer, LocationInput, Modal};
use crate::input::LineInput;

impl Explorer {
    /// El campo de texto que tiene el teclado, si hay uno.
    pub(super) fn text_input(&mut self) -> Option<&mut LineInput> {
        match &mut self.modal {
            Modal::Rename(rename) => Some(&mut rename.input),
            Modal::Location(LocationInput::Local(input) | LocationInput::DownloadDestination(input, _)) => Some(input),
            Modal::Palette(palette) => Some(&mut palette.input),
            Modal::Find(find) => Some(&mut find.input),
            Modal::Search(search) => Some(&mut search.input),
            Modal::ServerPassword(prompt) => Some(&mut prompt.input),
            _ => None,
        }
    }

    fn text_input_ref(&self) -> Option<&LineInput> {
        match &self.modal {
            Modal::Rename(rename) => Some(&rename.input),
            Modal::Location(LocationInput::Local(input) | LocationInput::DownloadDestination(input, _)) => Some(input),
            Modal::Palette(palette) => Some(&palette.input),
            Modal::Find(find) => Some(&find.input),
            Modal::Search(search) => Some(&search.input),
            Modal::ServerPassword(prompt) => Some(&prompt.input),
            _ => None,
        }
    }

    /// Lo mismo que tras una tecla: la paleta vuelve arriba y las búsquedas se actualizan.
    fn text_changed(&mut self, cx: &mut Context<Self>) {
        match &mut self.modal {
            Modal::Palette(palette) => palette.selected = 0,
            Modal::Find(_) => self.find_changed(cx),
            Modal::Search(_) => self.search_changed(cx),
            _ => {}
        }
        cx.notify();
    }
}

impl EntityInputHandler for Explorer {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let input = self.text_input_ref()?;
        let bytes = input.range_from_utf16(&range);
        *adjusted = Some(input.range_to_utf16(&bytes));
        Some(input.text[bytes].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let input = self.text_input_ref()?;
        let range = input.range_to_utf16(&input.selected_range());
        Some(UTF16Selection { range, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let input = self.text_input_ref()?;
        input.marked.as_ref().map(|marked| input.range_to_utf16(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.text_input() {
            input.unmark();
            cx.notify();
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.text_input() {
            input.replace_utf16(range, text);
            self.text_changed(cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self.text_input() {
            input.replace_and_mark_utf16(range, text, selected);
            self.text_changed(cx);
        }
    }

    /// La ventana de candidatos se coloca bajo el texto en composición.
    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let input = self.text_input_ref()?;
        let range = input.range_from_utf16(&range_utf16);
        let Some(layout) = &self.field else { return Some(element_bounds) };
        let (start, end) = (layout.x_for_index(range.start), layout.x_for_index(range.end));
        Some(Bounds::from_corners(gpui::point(start, layout.bounds.top()), gpui::point(end, layout.bounds.bottom())))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let index = self.field.as_ref()?.index_for_x(point.x);
        Some(self.text_input_ref()?.byte_to_utf16(index))
    }
}
