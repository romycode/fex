//! Búsqueda recursiva por nombre bajo una carpeta. Sin GPUI: bloqueante, se llama en un hilo
//! propio y entrega resultados por lotes para que la UI los muestre según llegan.
//!
//! - Recorrido en anchura: lo cercano sale antes que lo profundo.
//! - Sin seguir symlinks y sin salir del sistema de ficheros de la raíz (como `find -xdev`),
//!   así no se mete en montajes de red ni en `/proc`.
//! - Compara en minúsculas; todas las palabras de la consulta deben aparecer en el nombre.

use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Tope de resultados: más no sirve para elegir y solo gasta memoria.
pub const MAX_RESULTS: usize = 2000;

pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Palabras de la consulta en minúsculas. Vacía = no buscar.
pub fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

pub fn matches(name: &str, terms: &[String]) -> bool {
    let name = name.to_lowercase();
    !terms.is_empty() && terms.iter().all(|term| name.contains(term.as_str()))
}

/// Busca bajo `root`. `on_batch` recibe los resultados en lotes (cada ~80 ms o 200 aciertos);
/// si devuelve `false`, se para. Devuelve `true` si recorrió todo sin llegar al tope.
pub fn search(
    root: &Path,
    query: &str,
    show_hidden: bool,
    cancel: &AtomicBool,
    mut on_batch: impl FnMut(Vec<Hit>) -> bool,
) -> bool {
    let terms = terms(query);
    if terms.is_empty() {
        return true;
    }
    let Ok(root_meta) = fs::metadata(root) else { return true };
    let device = root_meta.dev();
    let mut pending = VecDeque::from([root.to_path_buf()]);
    let mut batch = Vec::new();
    let mut found = 0;
    let mut last_flush = Instant::now();
    while let Some(dir) = pending.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            // `file_type` no sigue symlinks: un enlace a carpeta no se recorre.
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_dir && entry.metadata().is_ok_and(|meta| meta.dev() == device) {
                pending.push_back(entry.path());
            }
            if matches(&name, &terms) {
                batch.push(Hit { path: entry.path(), is_dir });
                found += 1;
                if found >= MAX_RESULTS {
                    on_batch(batch);
                    return false;
                }
            }
        }
        if !batch.is_empty() && (batch.len() >= 200 || last_flush.elapsed() > Duration::from_millis(80)) {
            last_flush = Instant::now();
            if !on_batch(std::mem::take(&mut batch)) {
                return false;
            }
        }
    }
    if !batch.is_empty() {
        on_batch(batch);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(root: &Path, query: &str, hidden: bool) -> (Vec<PathBuf>, bool) {
        let mut all = Vec::new();
        let complete = search(root, query, hidden, &AtomicBool::new(false), |batch| {
            all.extend(batch.into_iter().map(|hit| hit.path.strip_prefix(root).unwrap().to_path_buf()));
            true
        });
        (all, complete)
    }

    #[test]
    fn finds_nested_names_shallow_first() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        fs::create_dir_all(r.join("a/b/c")).unwrap();
        fs::write(r.join("a/b/c/Report Final.txt"), "").unwrap();
        fs::write(r.join("report.md"), "").unwrap();
        fs::write(r.join("a/other.txt"), "").unwrap();
        let (found, complete) = run(r, "REPORT", false);
        assert!(complete);
        assert_eq!(found, [PathBuf::from("report.md"), PathBuf::from("a/b/c/Report Final.txt")]);
        // Todas las palabras, en cualquier orden.
        assert_eq!(run(r, "final rep", false).0, [PathBuf::from("a/b/c/Report Final.txt")]);
        assert!(run(r, "   ", false).0.is_empty());
    }

    #[test]
    fn hidden_entries_and_symlinks_are_not_walked() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        fs::create_dir_all(r.join(".cache/deep")).unwrap();
        fs::write(r.join(".cache/deep/needle"), "").unwrap();
        fs::create_dir(r.join("real")).unwrap();
        fs::write(r.join("real/needle.txt"), "").unwrap();
        std::os::unix::fs::symlink(r.join("real"), r.join("loop")).unwrap();
        assert_eq!(run(r, "needle", false).0, [PathBuf::from("real/needle.txt")]);
        let (with_hidden, _) = run(r, "needle", true);
        assert_eq!(with_hidden.len(), 2);
        assert!(with_hidden.contains(&PathBuf::from(".cache/deep/needle")));
    }

    #[test]
    fn cancel_stops_the_walk() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("x"), "").unwrap();
        assert!(!search(root.path(), "x", false, &AtomicBool::new(true), |_| true));
    }
}
