//! Historial de navegación (Atrás / Adelante), como en un navegador.
//!
//! Cada paso guarda la ubicación y el nombre que tenía el cursor, para volver con la misma
//! fila seleccionada. Navegar a un sitio nuevo vacía "Adelante".

use std::ffi::OsString;

/// Pasos que se recuerdan hacia atrás. Más que suficiente y acota la memoria.
pub const MAX_HISTORY: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step<L> {
    pub location: L,
    /// Entrada con el cursor al salir de `location`.
    pub cursor: Option<OsString>,
}

#[derive(Debug)]
pub struct History<L> {
    back: Vec<Step<L>>,
    forward: Vec<Step<L>>,
}

impl<L> Default for History<L> {
    fn default() -> Self {
        Self { back: Vec::new(), forward: Vec::new() }
    }
}

impl<L: PartialEq> History<L> {
    /// Se sale de `from` hacia un sitio nuevo (no por Atrás/Adelante).
    pub fn visit(&mut self, from: Step<L>) {
        if self.back.last().is_some_and(|last| last.location == from.location) {
            self.back.pop();
        }
        self.back.push(from);
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// Paso anterior. `current` pasa a "Adelante".
    pub fn back(&mut self, current: Step<L>) -> Option<Step<L>> {
        let step = self.back.pop()?;
        self.forward.push(current);
        Some(step)
    }

    /// Paso siguiente. `current` vuelve a "Atrás".
    pub fn forward(&mut self, current: Step<L>) -> Option<Step<L>> {
        let step = self.forward.pop()?;
        self.back.push(current);
        Some(step)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(location: &'static str, cursor: Option<&str>) -> Step<&'static str> {
        Step { location, cursor: cursor.map(OsString::from) }
    }

    #[test]
    fn back_and_forward_restore_the_cursor() {
        let mut history = History::default();
        history.visit(step("/a", Some("b")));
        history.visit(step("/a/b", Some("c")));
        // Ahora en /a/b/c.
        assert_eq!(history.back(step("/a/b/c", Some("x"))), Some(step("/a/b", Some("c"))));
        assert_eq!(history.back(step("/a/b", Some("c"))), Some(step("/a", Some("b"))));
        assert!(!history.can_go_back());
        assert_eq!(history.forward(step("/a", Some("b"))), Some(step("/a/b", Some("c"))));
        assert_eq!(history.forward(step("/a/b", Some("c"))), Some(step("/a/b/c", Some("x"))));
        assert!(!history.can_go_forward());
    }

    #[test]
    fn visiting_clears_forward() {
        let mut history = History::default();
        history.visit(step("/a", None));
        history.back(step("/b", None));
        assert!(history.can_go_forward());
        history.visit(step("/a", None));
        assert!(!history.can_go_forward());
    }

    #[test]
    fn same_location_twice_is_one_step() {
        let mut history = History::default();
        history.visit(step("/a", Some("x")));
        history.visit(step("/a", Some("y")));
        assert_eq!(history.back(step("/b", None)), Some(step("/a", Some("y"))));
        assert!(!history.can_go_back());
    }

    #[test]
    fn history_is_bounded() {
        let mut history: History<String> = History::default();
        for i in 0..MAX_HISTORY + 10 {
            history.visit(Step { location: format!("/{i}"), cursor: None });
        }
        let mut oldest = None;
        while let Some(step) = history.back(Step { location: String::new(), cursor: None }) {
            oldest = Some(step.location);
        }
        assert_eq!(oldest.as_deref(), Some("/10"));
    }
}
