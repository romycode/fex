//! Renombrar varios elementos a la vez. Lógica pura: calcula los nombres nuevos y comprueba,
//! antes de tocar nada, que ninguno choca. Si hay un choque no se aplica: así nunca se pisa
//! nada y deshacer (devolver cada uno a su nombre) siempre puede.

use std::{collections::HashSet, ffi::OsString};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Cambiar un texto por otro en el nombre (sin la extensión, salvo que se pida).
    Replace { find: String, with: String, case_sensitive: bool },
    /// Nombre nuevo con numeración: `{n}` es el número, con tantos dígitos como `digits`.
    /// La extensión se conserva.
    Template { template: String, start: usize, digits: usize },
    Lower,
    Upper,
}

/// Lo que pasaría con un elemento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub old: OsString,
    pub new: String,
    /// Por qué no se puede (nombre vacío, con `/`, repetido u ocupado).
    pub problem: Option<Problem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Invalid,
    Duplicate,
    Taken,
}

/// Separa "foto.jpg" en ("foto", ".jpg"). Las carpetas y los nombres que empiezan por punto
/// sin otra extensión no tienen extensión.
fn split_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(i) => (&name[..i], &name[i..]),
    }
}

fn replace(text: &str, find: &str, with: &str, case_sensitive: bool) -> String {
    if find.is_empty() {
        return text.to_owned();
    }
    if case_sensitive {
        return text.replace(find, with);
    }
    // Sin distinguir mayúsculas: buscar en minúsculas y cortar en el original (mismas fronteras
    // salvo en alfabetos raros; si no cuadran, se deja tal cual).
    let (lower, needle) = (text.to_lowercase(), find.to_lowercase());
    if lower.len() != text.len() {
        return text.replace(find, with);
    }
    let mut out = String::new();
    let mut last = 0;
    for (start, _) in lower.match_indices(&needle) {
        out.push_str(&text[last..start]);
        out.push_str(with);
        last = start + needle.len();
    }
    out.push_str(&text[last..]);
    out
}

/// Calcula los nombres nuevos de `items` (nombre, es carpeta) en una carpeta que ya tiene
/// `existing` (todos sus nombres, incluidos los de `items`).
pub fn plan(items: &[(OsString, bool)], rule: &Rule, existing: &[OsString]) -> Vec<Planned> {
    let mut out: Vec<Planned> = items
        .iter()
        .enumerate()
        .map(|(index, (old, is_dir))| {
            let name = old.to_string_lossy();
            let (stem, ext) = split_ext(&name, *is_dir);
            let new = match rule {
                Rule::Replace { find, with, case_sensitive } => format!("{}{ext}", replace(stem, find, with, *case_sensitive)),
                Rule::Template { template, start, digits } => {
                    let number = format!("{:0width$}", start + index, width = *digits);
                    let base = if template.contains("{n}") { template.replace("{n}", &number) } else { format!("{template} {number}") };
                    format!("{base}{ext}")
                }
                Rule::Lower => name.to_lowercase(),
                Rule::Upper => name.to_uppercase(),
            };
            let invalid = new.trim().is_empty() || new.contains('/') || new == "." || new == ".." || new.contains('\0');
            Planned { old: old.clone(), new, problem: invalid.then_some(Problem::Invalid) }
        })
        .collect();
    // Repetidos entre sí, u ocupados por algo que no se renombra (o que se renombra a otra
    // cosa: no se encadenan cambios, para que deshacer siempre pueda).
    let mut seen = HashSet::new();
    let news: Vec<String> = out.iter().map(|p| p.new.clone()).collect();
    for (planned, new) in out.iter_mut().zip(news) {
        if planned.problem.is_some() || planned.old == OsString::from(&new) {
            continue;
        }
        if !seen.insert(new.clone()) {
            planned.problem = Some(Problem::Duplicate);
        } else if existing.iter().any(|name| *name == OsString::from(&new)) {
            // Ocupado por otro elemento (renombrado o no): no se pisa ni se encadena.
            planned.problem = Some(Problem::Taken);
        }
    }
    out
}

/// ¿Se puede aplicar? Sin problemas y con algún cambio.
pub fn applicable(plan: &[Planned]) -> bool {
    plan.iter().all(|p| p.problem.is_none()) && plan.iter().any(|p| p.old != OsString::from(&p.new))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<(OsString, bool)> {
        names.iter().map(|n| (OsString::from(n), false)).collect()
    }

    #[test]
    fn replace_keeps_extensions_and_ignores_case_if_asked() {
        let rule = Rule::Replace { find: "img".into(), with: "foto".into(), case_sensitive: false };
        let planned = plan(&items(&["IMG_001.jpg", "img_002.JPG", "nada.png"]), &rule, &[]);
        let names: Vec<_> = planned.iter().map(|p| p.new.as_str()).collect();
        assert_eq!(names, ["foto_001.jpg", "foto_002.JPG", "nada.png"]);
        assert!(applicable(&planned));
    }

    #[test]
    fn templates_number_with_padding() {
        let rule = Rule::Template { template: "Vacaciones {n}".into(), start: 1, digits: 3 };
        let planned = plan(&items(&["a.jpg", "b.png", ".oculto"]), &rule, &[]);
        let names: Vec<_> = planned.iter().map(|p| p.new.as_str()).collect();
        assert_eq!(names, ["Vacaciones 001.jpg", "Vacaciones 002.png", "Vacaciones 003"]);
        let rule = Rule::Template { template: "X".into(), start: 7, digits: 1 };
        assert_eq!(plan(&items(&["a.txt"]), &rule, &[])[0].new, "X 7.txt");
    }

    #[test]
    fn collisions_block_the_whole_rename() {
        // Dos acaban igual.
        let rule = Rule::Lower;
        let p = plan(&items(&["A.txt", "a.TXT"]), &Rule::Replace { find: "A".into(), with: "a".into(), case_sensitive: true }, &[]);
        assert_eq!(p[1].problem, None);
        let p = plan(&items(&["Foto.JPG", "FOTO.jpg"]), &rule, &[]);
        assert_eq!(p[1].problem, Some(Problem::Duplicate));
        assert!(!applicable(&p));
        // Ocupado por algo que no se renombra.
        let existing = vec![OsString::from("b.txt"), OsString::from("a.txt")];
        let p = plan(&items(&["a.txt"]), &Rule::Replace { find: "a".into(), with: "b".into(), case_sensitive: true }, &existing);
        assert_eq!(p[0].problem, Some(Problem::Taken));
        // Inválido.
        let p = plan(&items(&["a.txt"]), &Rule::Replace { find: "a".into(), with: "x/y".into(), case_sensitive: true }, &[]);
        assert_eq!(p[0].problem, Some(Problem::Invalid));
        // Sin cambios no es aplicable.
        assert!(!applicable(&plan(&items(&["a"]), &Rule::Lower, &[])));
    }
}
