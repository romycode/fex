//! Diálogo de renombrar varios a la vez (F2 con varios seleccionados). La lógica de nombres
//! está en [`crate::batch_rename`]; aquí el estado del diálogo y aplicarlo como un trabajo con
//! un único paso de deshacer.

use std::{ffi::OsString, path::PathBuf};

use gpui::Context;

use super::{Explorer, Modal, jobs::Job};
use crate::{
    batch_rename::{self, Planned, Rule},
    input::{InputResult, LineInput},
    ops::{OpError, Report},
    undo::{Undo, UndoKind},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Replace,
    Template,
    Case,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Find,
    With,
    Template,
    Start,
}

pub struct BatchRename {
    pub dir: PathBuf,
    /// (nombre, es carpeta) de lo seleccionado, en el orden de la lista.
    pub items: Vec<(OsString, bool)>,
    /// Todos los nombres de la carpeta (para ver choques).
    pub existing: Vec<OsString>,
    pub mode: Mode,
    pub upper: bool,
    pub case_sensitive: bool,
    pub inputs: Vec<(Field, LineInput)>,
    pub focus: Field,
}

impl BatchRename {
    pub fn input(&self, field: Field) -> &LineInput {
        &self.inputs.iter().find(|(f, _)| *f == field).expect("campo").1
    }

    fn input_mut(&mut self, field: Field) -> &mut LineInput {
        &mut self.inputs.iter_mut().find(|(f, _)| *f == field).expect("campo").1
    }

    /// Campos que se ven en el modo actual, en orden de tabulación.
    pub fn fields(&self) -> &'static [Field] {
        match self.mode {
            Mode::Replace => &[Field::Find, Field::With],
            Mode::Template => &[Field::Template, Field::Start],
            Mode::Case => &[],
        }
    }

    pub fn rule(&self) -> Rule {
        match self.mode {
            Mode::Replace => Rule::Replace {
                find: self.input(Field::Find).text.clone(),
                with: self.input(Field::With).text.clone(),
                case_sensitive: self.case_sensitive,
            },
            Mode::Template => {
                let start_text = self.input(Field::Start).text.trim().to_owned();
                let start = start_text.parse().unwrap_or(1);
                // Tantos dígitos como escribió el usuario ("001") o los que pida el total.
                let digits = start_text.len().max((start + self.items.len()).to_string().len());
                Rule::Template { template: self.input(Field::Template).text.clone(), start, digits }
            }
            Mode::Case if self.upper => Rule::Upper,
            Mode::Case => Rule::Lower,
        }
    }

    pub fn plan(&self) -> Vec<Planned> {
        batch_rename::plan(&self.items, &self.rule(), &self.existing)
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if let Some(first) = self.fields().first() {
            self.focus = *first;
        }
    }

    /// Tab/⇧Tab cambian de campo; el resto va al campo con el foco.
    pub fn key(&mut self, key: &str, shift: bool, ch: Option<&str>, ctrl: bool) -> InputResult {
        let fields = self.fields();
        match key {
            "tab" if !fields.is_empty() => {
                let index = fields.iter().position(|f| *f == self.focus).unwrap_or(0) as isize;
                let next = (index + if shift { -1 } else { 1 }).rem_euclid(fields.len() as isize) as usize;
                self.focus = fields[next];
                self.input_mut(self.focus).select_all();
                InputResult::Continue
            }
            "enter" => InputResult::Commit,
            "escape" => InputResult::Cancel,
            _ if fields.contains(&self.focus) => {
                let focus = self.focus;
                match self.input_mut(focus).key(key, ch, ctrl) {
                    InputResult::Cancel => InputResult::Cancel,
                    _ => InputResult::Continue,
                }
            }
            _ => InputResult::Continue,
        }
    }

    pub fn insert(&mut self, text: &str) {
        let focus = self.focus;
        if self.fields().contains(&focus) {
            self.input_mut(focus).insert(text);
        }
    }
}

impl Explorer {
    /// F2 con varios seleccionados: abre el diálogo.
    pub fn start_batch_rename(&mut self, cx: &mut Context<Self>) {
        let crate::backend::Location::Local(dir) = self.source.clone() else { return };
        let items: Vec<(OsString, bool)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(i, entry)| self.selection.is_selected(*i, &entry.name))
            .map(|(_, entry)| (entry.name.clone(), entry.kind.is_dir()))
            .collect();
        if items.len() < 2 {
            return;
        }
        let existing = self.entries.iter().map(|entry| entry.name.clone()).collect();
        let template = LineInput::new(self.lang.t().batch_default_name.to_owned(), 0);
        self.modal = Modal::BatchRename(BatchRename {
            dir,
            items,
            existing,
            mode: Mode::Replace,
            upper: false,
            case_sensitive: false,
            inputs: vec![
                (Field::Find, LineInput::new(String::new(), 0)),
                (Field::With, LineInput::new(String::new(), 0)),
                (Field::Template, template),
                (Field::Start, LineInput::new("1".into(), 0)),
            ],
            focus: Field::Find,
        });
        self.menu = None;
        cx.notify();
    }

    /// Aplica el renombrado como un trabajo; se deshace de una vez.
    pub fn apply_batch_rename(&mut self, cx: &mut Context<Self>) {
        let Modal::BatchRename(batch) = &self.modal else { return };
        let plan = batch.plan();
        if !batch_rename::applicable(&plan) {
            return;
        }
        let dir = batch.dir.clone();
        self.modal = Modal::None;
        let changes: Vec<(OsString, String)> =
            plan.into_iter().filter(|p| p.old != OsString::from(&p.new)).map(|p| (p.old, p.new)).collect();
        let n = changes.len();
        self.run_job(
            Job::Rename,
            n,
            async move {
                let mut report = Report::default();
                for (old, new) in changes {
                    match crate::ops::rename(&dir, &old, &new) {
                        Ok(()) => {
                            report.done += 1;
                            report.created.push(new.clone().into());
                            report.created_paths.push(dir.join(&new));
                            report.pairs.push((dir.join(&old), dir.join(&new)));
                        }
                        Err(crate::ops::NameError::Exists(name)) => report.errors.push(OpError::Exists(name)),
                        Err(crate::ops::NameError::Invalid) => {
                            report.errors.push(OpError::Io(new, std::io::Error::new(std::io::ErrorKind::InvalidInput, "nombre no válido")))
                        }
                        Err(crate::ops::NameError::Io(error)) => report.errors.push(OpError::Io(new, error)),
                    }
                }
                report
            },
            |report| {
                (!report.pairs.is_empty())
                    .then(|| Undo::Kind { kind: UndoKind::Rename, action: Box::new(Undo::Move { pairs: report.pairs.clone() }) })
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(names: &[&str]) -> BatchRename {
        BatchRename {
            dir: "/tmp".into(),
            items: names.iter().map(|n| (OsString::from(n), false)).collect(),
            existing: names.iter().map(OsString::from).collect(),
            mode: Mode::Replace,
            upper: false,
            case_sensitive: false,
            inputs: vec![
                (Field::Find, LineInput::new(String::new(), 0)),
                (Field::With, LineInput::new(String::new(), 0)),
                (Field::Template, LineInput::new("Foto".into(), 0)),
                (Field::Start, LineInput::new("001".into(), 0)),
            ],
            focus: Field::Find,
        }
    }

    #[test]
    fn typing_and_tab_drive_the_rule() {
        let mut b = batch(&["IMG_1.jpg", "IMG_2.jpg"]);
        for ch in ["I", "M", "G"] {
            b.key(ch, false, Some(ch), false);
        }
        b.key("tab", false, None, false);
        assert_eq!(b.focus, Field::With);
        b.insert("foto");
        let names: Vec<_> = b.plan().into_iter().map(|p| p.new).collect();
        assert_eq!(names, ["foto_1.jpg", "foto_2.jpg"]);
        // Plantilla: "001" pide tres dígitos.
        b.set_mode(Mode::Template);
        let names: Vec<_> = b.plan().into_iter().map(|p| p.new).collect();
        assert_eq!(names, ["Foto 001.jpg", "Foto 002.jpg"]);
        assert!(matches!(b.key("enter", false, None, false), InputResult::Commit));
    }
}
