//! Campo de texto de una línea pintado a mano: maqueta el texto para saber dónde cae cada
//! carácter. Con eso funcionan el ratón (clic, arrastrar, doble y triple clic), la ventana de
//! candidatos del IME bajo el cursor y el desplazamiento horizontal cuando el texto no cabe.
//!
//! El estado sigue en [`LineInput`]; esto solo pinta y guarda la maquetación en
//! [`Explorer::field`] para convertir posiciones del ratón en índices.

use gpui::{
    App, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Hsla, IntoElement,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString,
    Style, TextRun, UnderlineStyle, Window, fill, point, prelude::*, px, relative, size,
};

use crate::{app::Explorer, input::LineInput};

/// Maquetación del último campo pintado (solo hay uno activo a la vez: es modal).
pub struct FieldLayout {
    pub bounds: Bounds<Pixels>,
    pub line: ShapedLine,
    /// Desplazamiento horizontal para que el cursor se vea en textos largos.
    pub scroll: Pixels,
    /// Se pintó el texto de ejemplo: los índices no corresponden a nada.
    pub empty: bool,
    /// Contraseña: se pintan puntos y los índices son de los puntos, no del texto.
    pub masked: bool,
}

impl FieldLayout {
    pub fn index_for_x(&self, x: Pixels) -> usize {
        if self.empty { 0 } else { self.line.closest_index_for_x(x - self.bounds.left() + self.scroll) }
    }

    pub fn x_for_index(&self, index: usize) -> Pixels {
        let x = if self.empty { px(0.) } else { self.line.x_for_index(index) };
        self.bounds.left() + x - self.scroll
    }
}

pub struct TextField {
    entity: Entity<Explorer>,
    text: String,
    selection: std::ops::Range<usize>,
    cursor: usize,
    marked: Option<std::ops::Range<usize>>,
    placeholder: Option<SharedString>,
    placeholder_color: Hsla,
    selection_color: Hsla,
    caret_color: Hsla,
    masked: bool,
}

impl TextField {
    pub fn new(entity: Entity<Explorer>, input: &LineInput, selection_color: impl Into<Hsla>, caret_color: impl Into<Hsla>) -> Self {
        Self {
            entity,
            text: input.text.clone(),
            selection: input.selected_range(),
            cursor: input.cursor,
            marked: input.marked.clone(),
            placeholder: None,
            placeholder_color: gpui::transparent_black(),
            selection_color: selection_color.into(),
            caret_color: caret_color.into(),
            masked: false,
        }
    }

    /// Contraseña: un punto por carácter.
    pub fn masked(mut self) -> Self {
        let dots = |byte: usize| self.text[..byte.min(self.text.len())].chars().count() * MASK.len_utf8();
        self.selection = dots(self.selection.start)..dots(self.selection.end);
        self.cursor = dots(self.cursor);
        self.marked = None;
        self.text = MASK.to_string().repeat(self.text.chars().count());
        self.masked = true;
        self
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>, color: impl Into<Hsla>) -> Self {
        self.placeholder = Some(text.into());
        self.placeholder_color = color.into();
        self
    }
}

const MASK: char = '•';

pub struct Prepaint {
    line: Option<ShapedLine>,
    scroll: Pixels,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl IntoElement for TextField {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextField {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        style.min_size.width = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Prepaint {
        let style = window.text_style();
        let empty = self.text.is_empty();
        let (text, color) = match (&self.placeholder, empty) {
            (Some(placeholder), true) => (placeholder.clone(), self.placeholder_color),
            _ => (SharedString::from(self.text.clone()), style.color),
        };
        let run = TextRun { len: text.len(), font: style.font(), color, background_color: None, underline: None, strikethrough: None };
        // Lo que el IME está componiendo va subrayado.
        let runs = match (&self.marked, empty) {
            (Some(marked), false) if marked.end <= text.len() => [
                TextRun { len: marked.start, ..run.clone() },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle { color: Some(color), thickness: px(1.), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: text.len() - marked.end, ..run },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            _ => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text, font_size, &runs, None);

        let cursor = if empty { 0 } else { self.cursor };
        let caret_x = line.x_for_index(cursor);
        // Desplaza lo justo para que el cursor quede dentro (con 2 px de margen).
        let width = bounds.size.width;
        let scroll = (caret_x + px(2.) - width).max(px(0.));
        let x = |index: usize| bounds.left() + line.x_for_index(index) - scroll;
        let (selection, caret) = if self.selection.is_empty() || empty {
            let caret = fill(
                Bounds::new(point(x(cursor), bounds.top() + px(1.)), size(px(1.5), bounds.size.height - px(2.))),
                self.caret_color,
            );
            (None, Some(caret))
        } else {
            let selection = fill(
                Bounds::from_corners(point(x(self.selection.start), bounds.top()), point(x(self.selection.end), bounds.bottom())),
                self.selection_color,
            );
            (Some(selection), None)
        };
        Prepaint { line: Some(line), scroll, selection, caret }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.entity.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.entity.clone()), cx);
        let Some(line) = prepaint.line.take() else { return };
        let scroll = prepaint.scroll;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection);
            }
            let origin = point(bounds.left() - scroll, bounds.top());
            let _ = line.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
            if let Some(caret) = prepaint.caret.take() {
                window.paint_quad(caret);
            }
        });
        let empty = self.text.is_empty();
        let masked = self.masked;
        self.entity.update(cx, |explorer, _| explorer.field = Some(FieldLayout { bounds, line, scroll, empty, masked }));
    }
}

/// Contenedor de un campo de texto: rol, nombre y valor para los lectores de pantalla
/// (sin valor en las contraseñas) y los eventos de ratón.
pub fn field_box(label: &'static str, value: Option<&str>, cx: &mut gpui::Context<Explorer>) -> gpui::Stateful<gpui::Div> {
    let element = gpui::div().id("text-field").role(gpui::Role::TextInput).aria_label(label);
    let element = match value {
        Some(value) => element.aria_value(SharedString::from(value.to_owned())),
        None => element,
    };
    mouse_handlers(element, cx)
}

/// Eventos de ratón del campo (en el contenedor, que es más alto que la línea de texto).
pub fn mouse_handlers<E: InteractiveElement>(element: E, cx: &mut gpui::Context<Explorer>) -> E {
    element
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.field_mouse_down(event.position, event.click_count, event.modifiers.shift, cx);
                cx.stop_propagation();
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            if event.dragging() {
                this.field_mouse_drag(event.position, cx);
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, _| this.field_drag = None),
        )
}

impl Explorer {
    fn field_index(&mut self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.field.as_ref()?;
        let index = layout.index_for_x(position.x);
        if !layout.masked {
            return Some(index);
        }
        // Del n-ésimo punto al byte del n-ésimo carácter.
        let text = &self.text_input()?.text;
        let chars = index / MASK.len_utf8();
        Some(text.char_indices().nth(chars).map_or(text.len(), |(byte, _)| byte))
    }

    pub fn field_mouse_down(&mut self, position: Point<Pixels>, clicks: usize, shift: bool, cx: &mut gpui::Context<Self>) {
        let Some(index) = self.field_index(position) else { return };
        let Some(input) = self.text_input() else { return };
        let anchor = match clicks {
            2 => {
                input.select_word(index);
                None
            }
            3.. => {
                input.select_all();
                None
            }
            _ if shift => {
                let anchor = input.anchor();
                input.select_to(anchor, index);
                Some(anchor)
            }
            _ => {
                input.click(index);
                Some(index)
            }
        };
        self.field_drag = anchor;
        cx.notify();
    }

    pub fn field_mouse_drag(&mut self, position: Point<Pixels>, cx: &mut gpui::Context<Self>) {
        let (Some(anchor), Some(index)) = (self.field_drag, self.field_index(position)) else { return };
        if let Some(input) = self.text_input() {
            input.select_to(anchor, index);
            cx.notify();
        }
    }
}
