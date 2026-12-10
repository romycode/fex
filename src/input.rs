//! Editor de una línea (renombrar, rutas, paleta, buscar). Selección simple.
//!
//! IME: el sistema escribe a través de `EntityInputHandler` (ver `app::ime`) con rangos en
//! UTF-16; aquí se traducen a bytes. El texto en composición (`marked`) forma parte de `text`
//! hasta que el IME lo confirma o lo quita.
//!
//! Ratón: clic coloca el cursor, arrastrar selecciona, doble clic toma la palabra y triple clic
//! todo. Las posiciones llegan en bytes desde la línea maquetada (`view::text_field`).

use std::ops::Range;

pub struct LineInput {
    pub text: String,
    /// Índice en bytes, siempre en frontera de carácter.
    pub cursor: usize,
    /// Texto seleccionado: lo que se escriba lo reemplaza (como Nautilus al renombrar).
    pub sel: Option<Range<usize>>,
    /// Texto en composición del IME (bytes).
    pub marked: Option<Range<usize>>,
}

pub enum InputResult {
    Continue,
    Commit,
    Cancel,
}

impl LineInput {
    /// Empieza con `0..sel_end` seleccionado (el nombre sin extensión).
    pub fn new(text: String, sel_end: usize) -> Self {
        let sel_end = sel_end.min(text.len());
        Self { sel: (sel_end > 0).then_some(0..sel_end), cursor: sel_end, text, marked: None }
    }

    /// (antes, seleccionado, después). Sin selección, el cursor va entre `antes` y `después`.
    pub fn parts(&self) -> (&str, &str, &str) {
        match &self.sel {
            Some(r) => (&self.text[..r.start], &self.text[r.clone()], &self.text[r.end..]),
            None => (&self.text[..self.cursor], "", &self.text[self.cursor..]),
        }
    }

    pub fn select_all(&mut self) {
        self.sel = (!self.text.is_empty()).then_some(0..self.text.len());
        self.cursor = self.text.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn prev_word(&self) -> usize {
        let s = &self.text[..self.cursor];
        let trimmed = s.trim_end_matches(|c: char| !c.is_alphanumeric());
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| !c.is_alphanumeric())
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    fn next_word(&self) -> usize {
        let s = &self.text[self.cursor..];
        let start = s.find(|c: char| c.is_alphanumeric()).unwrap_or(s.len());
        let end = s[start..].find(|c: char| !c.is_alphanumeric()).map_or(s.len(), |i| start + i);
        self.cursor + end
    }

    /// Borra la selección si la hay. Devuelve true si borró algo.
    fn delete_sel(&mut self) -> bool {
        match self.sel.take() {
            Some(r) => {
                self.cursor = r.start;
                self.text.replace_range(r, "");
                true
            }
            None => false,
        }
    }

    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        self.delete_sel();
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }

    // ---------------------------------------------------------------- ratón ----

    /// `index` ajustado a una frontera de carácter dentro del texto.
    fn boundary(&self, index: usize) -> usize {
        let mut index = index.min(self.text.len());
        while !self.text.is_char_boundary(index) {
            index -= 1;
        }
        index
    }

    /// Clic: cursor ahí, sin selección.
    pub fn click(&mut self, index: usize) {
        self.cursor = self.boundary(index);
        self.sel = None;
        self.marked = None;
    }

    /// Arrastrar (o Shift+clic) desde `anchor` hasta `index`.
    pub fn select_to(&mut self, anchor: usize, index: usize) {
        let (anchor, index) = (self.boundary(anchor), self.boundary(index));
        self.cursor = index;
        self.sel = (anchor != index).then(|| anchor.min(index)..anchor.max(index));
        self.marked = None;
    }

    /// Doble clic: la palabra bajo `index` (letras y números; si no hay, el carácter).
    pub fn select_word(&mut self, index: usize) {
        let index = self.boundary(index);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let start = self.text[..index].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(index, |(i, _)| i);
        let end = self.text[index..].char_indices().find(|(_, c)| !word(*c)).map_or(self.text.len(), |(i, _)| index + i);
        let end = if start == end { self.text[index..].chars().next().map_or(index, |c| index + c.len_utf8()) } else { end };
        self.select_to(start, end);
    }

    /// Donde empezó la selección actual (para seguir arrastrando o Shift+clic).
    pub fn anchor(&self) -> usize {
        match &self.sel {
            Some(range) if range.start == self.cursor => range.end,
            Some(range) => range.start,
            None => self.cursor,
        }
    }

    // ------------------------------------------------------------------ IME ----

    pub fn byte_to_utf16(&self, byte: usize) -> usize {
        self.text[..byte.min(self.text.len())].encode_utf16().count()
    }

    pub fn utf16_to_byte(&self, utf16: usize) -> usize {
        let mut count = 0;
        for (i, ch) in self.text.char_indices() {
            if count >= utf16 {
                return i;
            }
            count += ch.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.byte_to_utf16(range.start)..self.byte_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf16_to_byte(range.start)..self.utf16_to_byte(range.end)
    }

    /// Selección (o cursor vacío) en bytes.
    pub fn selected_range(&self) -> Range<usize> {
        self.sel.clone().unwrap_or(self.cursor..self.cursor)
    }

    /// Lo que reemplaza el IME si no dice qué: lo que se está componiendo, o la selección.
    fn target(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .map(|range| self.range_from_utf16(&range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected_range())
    }

    /// Texto confirmado por el IME (o por el sistema al escribir).
    pub fn replace_utf16(&mut self, range_utf16: Option<Range<usize>>, text: &str) {
        let range = self.target(range_utf16);
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.replace_range(range.clone(), &text);
        self.cursor = range.start + text.len();
        self.sel = None;
        self.marked = None;
    }

    /// Texto en composición: se ve en el campo, marcado, hasta que se confirme.
    pub fn replace_and_mark_utf16(&mut self, range_utf16: Option<Range<usize>>, text: &str, selected_utf16: Option<Range<usize>>) {
        let range = self.target(range_utf16);
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.replace_range(range.clone(), &text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        self.sel = None;
        self.cursor = range.start + text.len();
        if let Some(selected) = selected_utf16 {
            // Relativo al texto marcado.
            let base = self.byte_to_utf16(range.start);
            let start = self.utf16_to_byte(base + selected.start);
            let end = self.utf16_to_byte(base + selected.end);
            self.cursor = end;
            self.sel = (start != end).then_some(start..end);
        }
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// `key` es el nombre de tecla de GPUI; `ch` el texto producido (si lo hay).
    pub fn key(&mut self, key: &str, ch: Option<&str>, ctrl: bool) -> InputResult {
        match (ctrl, key) {
            (_, "enter") => return InputResult::Commit,
            (_, "escape") => return InputResult::Cancel,
            (_, "backspace" | "delete") if self.delete_sel() => {}
            (true, "backspace") => {
                let p = self.prev_word();
                self.text.replace_range(p..self.cursor, "");
                self.cursor = p;
            }
            (false, "backspace") => {
                let p = self.prev();
                self.text.replace_range(p..self.cursor, "");
                self.cursor = p;
            }
            (_, "delete") => {
                let n = self.next();
                self.text.replace_range(self.cursor..n, "");
            }
            (_, "left") if self.sel.is_some() => self.cursor = self.sel.take().unwrap().start,
            (_, "right") if self.sel.is_some() => self.cursor = self.sel.take().unwrap().end,
            (true, "left") => self.cursor = self.prev_word(),
            (false, "left") => self.cursor = self.prev(),
            (true, "right") => self.cursor = self.next_word(),
            (false, "right") => self.cursor = self.next(),
            (_, "home") => {
                self.sel = None;
                self.cursor = 0
            }
            (_, "end") => {
                self.sel = None;
                self.cursor = self.text.len()
            }
            (false, _) => {
                if let Some(ch) = ch {
                    self.insert(ch);
                }
            }
            _ => {}
        }
        InputResult::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_stem_keeps_extension() {
        let mut i = LineInput::new("foto vieja.jpg".into(), "foto vieja".len());
        assert_eq!(i.parts(), ("", "foto vieja", ".jpg"));
        i.key("n", Some("n"), false);
        i.key("ñ", Some("ñ"), false);
        assert_eq!(i.text, "nñ.jpg");
        assert_eq!(i.parts(), ("nñ", "", ".jpg"));
    }

    #[test]
    fn editing_utf8() {
        let mut i = LineInput::new("niño.txt".into(), "niño".len());
        i.key("right", None, false); // quita la selección, cursor tras "niño"
        i.key("backspace", None, false);
        assert_eq!(i.text, "niñ.txt");
        i.key("x", Some("ç"), false);
        assert_eq!(i.parts().0, "niñç");
        i.key("left", None, false);
        i.key("delete", None, false);
        assert_eq!(i.text, "niñ.txt");
        i.key("end", None, false);
        i.key("backspace", None, true);
        assert_eq!(i.text, "niñ.");
        i.select_all();
        i.key("backspace", None, false);
        assert_eq!(i.text, "");
    }

    #[test]
    fn word_moves_and_line_ends() {
        let mut i = LineInput::new("foto de niño.jpg".into(), 0);
        i.key("right", None, true);
        assert_eq!(i.cursor, "foto".len());
        i.key("right", None, true);
        assert_eq!(i.cursor, "foto de".len());
        i.key("right", None, true);
        assert_eq!(i.cursor, "foto de niño".len());
        i.key("left", None, true);
        assert_eq!(i.cursor, "foto de ".len());
        i.key("end", None, true);
        assert_eq!(i.cursor, i.text.len());
        i.key("home", None, true);
        assert_eq!(i.cursor, 0);
    }

    #[test]
    fn ime_composition_uses_utf16_ranges() {
        let mut i = LineInput::new("𝄞 niño".into(), 0);
        i.key("end", None, false);
        assert_eq!(i.byte_to_utf16(i.text.len()), 7); // 𝄞 son 2 unidades UTF-16
        // Componer "かな" y confirmarlo como "仮名".
        i.replace_and_mark_utf16(None, "かな", Some(2..2));
        assert_eq!(i.text, "𝄞 niñoかな");
        assert_eq!(i.marked.clone().map(|m| i.range_to_utf16(&m)), Some(7..9));
        i.replace_utf16(None, "仮名");
        assert_eq!(i.text, "𝄞 niño仮名");
        assert_eq!(i.marked, None);
        assert_eq!(i.cursor, i.text.len());
        // Reemplazar un rango explícito: "niño" (UTF-16 3..7).
        i.replace_utf16(Some(3..7), "nino");
        assert_eq!(i.text, "𝄞 nino仮名");
    }

    #[test]
    fn mouse_click_drag_and_word() {
        let mut i = LineInput::new("foto de niño.jpg".into(), 0);
        i.click(5);
        assert_eq!((i.cursor, i.sel.clone()), (5, None));
        // Dentro de "ñ" (2 bytes): se ajusta a la frontera anterior.
        i.click(11);
        assert_eq!(i.cursor, 10);
        i.select_to(5, 2);
        assert_eq!(i.parts(), ("fo", "to ", "de niño.jpg"));
        assert_eq!(i.anchor(), 5);
        i.select_word(9);
        assert_eq!(i.parts(), ("foto de ", "niño", ".jpg"));
        // Al borde de una palabra se toma la palabra.
        i.select_word(4);
        assert_eq!(i.parts(), ("", "foto", " de niño.jpg"));
        // Entre separadores: solo ese carácter.
        let mut i = LineInput::new("a - b".into(), 0);
        i.select_word(2);
        assert_eq!(i.parts(), ("a ", "-", " b"));
        let mut i = LineInput::new("foto de niño.jpg".into(), 0);
        i.select_to(0, 0);
        assert_eq!(i.sel, None);
    }
}
