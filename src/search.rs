//! Búsqueda recursiva por nombre bajo una carpeta. Sin GPUI: todo bloqueante, en hilos propios.
//!
//! Tres caminos, del más barato al más caro:
//!
//! 1. **macOS con Spotlight**: si el volumen está indexado, `mdfind -onlyin` ([`spotlight`]).
//! 2. **Índice en memoria** ([`Index`]): al abrir la búsqueda se recorre el árbol una vez, en
//!    paralelo, guardando solo nombres. Cada tecla filtra esa lista en vez de leer el disco.
//!    Vive lo que la ventana de búsqueda: al cerrarla se libera. Ficheros creados mientras está
//!    abierta no aparecen hasta reabrirla.
//! 3. **Recorrido por consulta** ([`search`]): si el árbol pasa de [`MAX_INDEX`] entradas, el
//!    índice se descarta (memoria acotada) y cada consulta vuelve a recorrer el disco.
//!
//! En todos: sin seguir symlinks, sin salir del sistema de ficheros de la raíz (como
//! `find -xdev`), en minúsculas y con todas las palabras de la consulta.

use std::{
    collections::VecDeque,
    ffi::OsString,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Tope de resultados: más no sirve para elegir y solo gasta memoria.
pub const MAX_RESULTS: usize = 2000;

/// Tope de entradas del índice en memoria (~90 B cada una: unos 45 MB como mucho).
pub const MAX_INDEX: usize = 500_000;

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
    matches_lower(&name, terms)
}

fn matches_lower(lower: &str, terms: &[String]) -> bool {
    !terms.is_empty() && terms.iter().all(|term| lower.contains(term.as_str()))
}

/// Agrupa aciertos y los entrega cada ~80 ms o 200 aciertos. `false` = parar.
struct Batcher<F: FnMut(Vec<Hit>) -> bool> {
    batch: Vec<Hit>,
    found: usize,
    last: Instant,
    send: F,
}

impl<F: FnMut(Vec<Hit>) -> bool> Batcher<F> {
    fn new(send: F) -> Self {
        Self { batch: Vec::new(), found: 0, last: Instant::now(), send }
    }

    /// `false` si hay que parar (tope o el receptor se fue).
    fn push(&mut self, hit: Hit) -> bool {
        self.batch.push(hit);
        self.found += 1;
        if self.found >= MAX_RESULTS {
            self.flush();
            return false;
        }
        true
    }

    fn maybe_flush(&mut self) -> bool {
        if !self.batch.is_empty() && (self.batch.len() >= 200 || self.last.elapsed() > Duration::from_millis(80)) {
            return self.flush();
        }
        true
    }

    fn flush(&mut self) -> bool {
        self.last = Instant::now();
        self.batch.is_empty() || (self.send)(std::mem::take(&mut self.batch))
    }
}

// ------------------------------------------------------------- recorrido ----

/// Busca bajo `root` recorriendo el disco (un hilo, en anchura). `on_batch` recibe los
/// resultados por lotes; si devuelve `false`, se para. `true` si recorrió todo sin llegar al tope.
pub fn search(
    root: &Path,
    query: &str,
    show_hidden: bool,
    cancel: &AtomicBool,
    on_batch: impl FnMut(Vec<Hit>) -> bool,
) -> bool {
    let terms = terms(query);
    if terms.is_empty() {
        return true;
    }
    let Ok(root_meta) = fs::metadata(root) else { return true };
    let device = root_meta.dev();
    let mut pending = VecDeque::from([root.to_path_buf()]);
    let mut out = Batcher::new(on_batch);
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
            if matches(&name, &terms) && !out.push(Hit { path: entry.path(), is_dir }) {
                return false;
            }
        }
        if !out.maybe_flush() {
            return false;
        }
    }
    out.flush();
    true
}

// ------------------------------------------------------ índice en memoria ----

const ROOT: u32 = u32::MAX;

struct Indexed {
    name: OsString,
    lower: Box<str>,
    /// Índice de la carpeta padre en `entries`, o [`ROOT`].
    parent: u32,
    is_dir: bool,
}

/// Nombres bajo una carpeta, en memoria. Se llena en segundo plano mientras ya se consulta.
pub struct Index {
    root: PathBuf,
    entries: RwLock<Vec<Indexed>>,
    done: AtomicBool,
    /// Pasó de [`MAX_INDEX`]: se descartó y hay que usar [`search`].
    overflow: AtomicBool,
    cancel: AtomicBool,
    limit: usize,
}

/// Cómo acabó una consulta al índice.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Se miró todo el árbol.
    Complete,
    /// Se llegó a [`MAX_RESULTS`] o se canceló.
    Stopped,
    /// El índice se descartó por grande: buscar con [`search`].
    Overflow,
}

impl Index {
    /// Empieza a recorrer `root` en paralelo y devuelve enseguida.
    pub fn build(root: PathBuf, show_hidden: bool) -> Arc<Self> {
        Self::build_with_limit(root, show_hidden, MAX_INDEX)
    }

    fn build_with_limit(root: PathBuf, show_hidden: bool, limit: usize) -> Arc<Self> {
        let index = Arc::new(Self {
            limit,
            root,
            entries: RwLock::new(Vec::new()),
            done: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let worker = index.clone();
        let spawned = std::thread::Builder::new().name("fex-index".into()).spawn(move || {
            worker.walk(show_hidden);
            worker.done.store(true, Ordering::Release);
        });
        if spawned.is_err() {
            index.overflow.store(true, Ordering::Release);
            index.done.store(true, Ordering::Release);
        }
        index
    }

    /// Para la construcción (al cerrar la búsqueda).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub fn overflowed(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }

    pub fn len(&self) -> usize {
        self.entries.read().map(|entries| entries.len()).unwrap_or(0)
    }

    /// Recorrido paralelo: varios hilos toman carpetas de una cola común.
    fn walk(&self, show_hidden: bool) {
        let Ok(device) = fs::metadata(&self.root).map(|meta| meta.dev()) else { return };
        let queue = Queue { state: Mutex::new((VecDeque::from([(self.root.clone(), ROOT)]), 0)), wake: Condvar::new() };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| self.worker(&queue, device, show_hidden));
            }
        });
    }

    fn worker(&self, queue: &Queue, device: u64, show_hidden: bool) {
        while let Some((dir, id)) = queue.pop(&self.cancel, &self.overflow) {
            let mut children = Vec::new();
            if let Ok(read) = fs::read_dir(&dir) {
                for entry in read.flatten() {
                    let name = entry.file_name();
                    let lower = name.to_string_lossy().to_lowercase();
                    if !show_hidden && lower.starts_with('.') {
                        continue;
                    }
                    let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                    let descend = is_dir && entry.metadata().is_ok_and(|meta| meta.dev() == device);
                    children.push((name, lower.into_boxed_str(), is_dir, descend));
                }
            }
            let mut subdirs = Vec::new();
            if let Ok(mut entries) = self.entries.write() {
                if entries.len() + children.len() > self.limit {
                    // Demasiado grande: se libera la memoria y las consultas van al disco.
                    self.overflow.store(true, Ordering::Release);
                    *entries = Vec::new();
                } else {
                    for (name, lower, is_dir, descend) in children {
                        let child = entries.len() as u32;
                        if descend {
                            subdirs.push((dir.join(&name), child));
                        }
                        entries.push(Indexed { name, lower, parent: id, is_dir });
                    }
                }
            }
            queue.finish(subdirs);
        }
    }

    fn path(&self, entries: &[Indexed], mut id: u32) -> PathBuf {
        let mut parts = Vec::new();
        while id != ROOT {
            let entry = &entries[id as usize];
            parts.push(&entry.name);
            id = entry.parent;
        }
        let mut path = self.root.clone();
        path.extend(parts.into_iter().rev());
        path
    }

    /// Filtra lo indexado; si aún se está construyendo, sigue con lo que va llegando.
    pub fn query(&self, query: &str, cancel: &AtomicBool, on_batch: impl FnMut(Vec<Hit>) -> bool) -> Outcome {
        let terms = terms(query);
        if terms.is_empty() {
            return Outcome::Complete;
        }
        let mut out = Batcher::new(on_batch);
        let mut seen = 0;
        loop {
            // Antes de leer: si ya estaba hecho, lo que se lea ahora es todo.
            let finished = self.is_done();
            if self.overflowed() {
                return Outcome::Overflow;
            }
            // Por tramos, para no retener el cerrojo mientras el índice crece.
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Outcome::Stopped;
                }
                let Ok(entries) = self.entries.read() else { return Outcome::Overflow };
                if seen >= entries.len() {
                    break;
                }
                let end = entries.len().min(seen + 20_000);
                for id in seen..end {
                    let entry = &entries[id];
                    if matches_lower(&entry.lower, &terms)
                        && !out.push(Hit { path: self.path(&entries, id as u32), is_dir: entry.is_dir })
                    {
                        return Outcome::Stopped;
                    }
                }
                seen = end;
                drop(entries);
                if !out.maybe_flush() {
                    return Outcome::Stopped;
                }
            }
            if finished {
                out.flush();
                return Outcome::Complete;
            }
            out.flush();
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// Cola de carpetas pendientes y cuántos hilos están leyendo una. Cuando está vacía y nadie
/// trabaja, el recorrido terminó.
struct Queue {
    state: Mutex<(VecDeque<(PathBuf, u32)>, usize)>,
    wake: Condvar,
}

impl Queue {
    fn pop(&self, cancel: &AtomicBool, overflow: &AtomicBool) -> Option<(PathBuf, u32)> {
        let mut state = self.state.lock().ok()?;
        loop {
            if cancel.load(Ordering::Relaxed) || overflow.load(Ordering::Relaxed) {
                self.wake.notify_all();
                return None;
            }
            if let Some(job) = state.0.pop_front() {
                state.1 += 1;
                return Some(job);
            }
            if state.1 == 0 {
                self.wake.notify_all();
                return None;
            }
            // Con tiempo de espera: la cancelación no despierta a nadie.
            state = self.wake.wait_timeout(state, Duration::from_millis(50)).ok()?.0;
        }
    }

    fn finish(&self, subdirs: Vec<(PathBuf, u32)>) {
        if let Ok(mut state) = self.state.lock() {
            state.0.extend(subdirs);
            state.1 -= 1;
        }
        self.wake.notify_all();
    }
}

// --------------------------------------------------------------- Spotlight ----

/// macOS: busca con Spotlight si el volumen de `root` está indexado. `None` si no se puede
/// (sin índice, `mdfind` falla…): entonces se usa el índice propio.
#[cfg(target_os = "macos")]
pub fn spotlight(
    root: &Path,
    query: &str,
    show_hidden: bool,
    cancel: &AtomicBool,
    on_batch: impl FnMut(Vec<Hit>) -> bool,
) -> Option<bool> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::ffi::OsStrExt;
    let terms = terms(query);
    let first = terms.first()?;
    // `mdutil -s` dice si el volumen está indexado; si no, `mdfind` devuelve vacío sin avisar.
    let status = std::process::Command::new("mdutil").arg("-s").arg(root).output().ok()?;
    if !String::from_utf8_lossy(&status.stdout).contains("Indexing enabled") {
        return None;
    }
    let mut child = std::process::Command::new("mdfind")
        .arg("-onlyin")
        .arg(root)
        .arg("-name")
        .arg(first)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let mut out = Batcher::new(on_batch);
    let mut complete = true;
    for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
        if cancel.load(Ordering::Relaxed) {
            complete = false;
            break;
        }
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(&line));
        let Ok(relative) = path.strip_prefix(root) else { continue };
        if !show_hidden && relative.components().any(|part| part.as_os_str().as_bytes().starts_with(b".")) {
            continue;
        }
        let Some(name) = path.file_name() else { continue };
        if !matches(&name.to_string_lossy(), &terms) {
            continue;
        }
        let is_dir = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
        if !out.push(Hit { path, is_dir }) || !out.maybe_flush() {
            complete = false;
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    out.flush();
    Some(complete)
}

// ------------------------------------------------------------------ medir ----

/// `fex --bench-search DIR CONSULTA…`: compara recorrer el disco con el índice en memoria.
pub fn bench(root: &Path, queries: &[String]) {
    let never = AtomicBool::new(false);
    let count = |run: &mut dyn FnMut(&mut dyn FnMut(Vec<Hit>) -> bool)| {
        let mut n = 0;
        let t = Instant::now();
        run(&mut |batch| {
            n += batch.len();
            true
        });
        (n, t.elapsed().as_secs_f64() * 1e3)
    };
    for query in queries {
        let (hits, ms) = count(&mut |send| {
            search(root, query, false, &never, send);
        });
        println!("recorrido  «{query}»: {hits:>5} resultados en {ms:>8.1} ms");
    }
    let t = Instant::now();
    let index = Index::build(root.to_path_buf(), false);
    while !index.is_done() {
        std::thread::sleep(Duration::from_millis(1));
    }
    if index.overflowed() {
        println!("índice: más de {MAX_INDEX} entradas, se descarta (las consultas recorren el disco)");
        return;
    }
    println!(
        "índice: {} entradas en {:.1} ms ({} hilos)",
        index.len(),
        t.elapsed().as_secs_f64() * 1e3,
        std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8)
    );
    for query in queries {
        let (hits, ms) = count(&mut |send| {
            index.query(query, &never, send);
        });
        println!("índice     «{query}»: {hits:>5} resultados en {ms:>8.1} ms");
    }
    #[cfg(target_os = "macos")]
    for query in queries {
        let mut available = false;
        let (hits, ms) = count(&mut |send| {
            available = spotlight(root, query, false, &never, send).is_some();
        });
        if available {
            println!("Spotlight  «{query}»: {hits:>5} resultados en {ms:>8.1} ms");
        } else {
            println!("Spotlight: volumen sin indexar");
        }
    }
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

    fn indexed(root: &Path, query: &str, hidden: bool) -> (Vec<PathBuf>, Outcome) {
        let index = Index::build(root.to_path_buf(), hidden);
        let mut all = Vec::new();
        let outcome = index.query(query, &AtomicBool::new(false), |batch| {
            all.extend(batch.into_iter().map(|hit| hit.path.strip_prefix(root).unwrap().to_path_buf()));
            true
        });
        all.sort();
        (all, outcome)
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
        // El índice sigue las mismas reglas.
        assert_eq!(indexed(r, "needle", false), (vec![PathBuf::from("real/needle.txt")], Outcome::Complete));
        assert_eq!(indexed(r, "needle", true).0.len(), 2);
    }

    #[test]
    fn index_matches_the_walk_on_a_bigger_tree() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        for a in 0..8 {
            for b in 0..8 {
                let dir = r.join(format!("d{a}/e{b}"));
                fs::create_dir_all(&dir).unwrap();
                for c in 0..5 {
                    fs::write(dir.join(format!("file-{a}{b}{c}.txt")), "").unwrap();
                }
            }
        }
        for query in ["file-3", "e7", "1 txt", "nothing"] {
            let (mut walked, _) = run(r, query, false);
            walked.sort();
            let (from_index, outcome) = indexed(r, query, false);
            assert_eq!(outcome, Outcome::Complete);
            assert_eq!(walked, from_index, "consulta «{query}»");
        }
        let index = Index::build(r.to_path_buf(), false);
        while !index.is_done() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(index.len(), 8 + 64 + 320);
    }

    #[test]
    fn a_too_big_tree_drops_the_index() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..50 {
            fs::write(root.path().join(format!("f{i}")), "").unwrap();
        }
        let index = Index::build_with_limit(root.path().to_path_buf(), false, 10);
        while !index.is_done() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(index.overflowed());
        assert_eq!(index.len(), 0, "la memoria se libera");
        assert_eq!(index.query("f", &AtomicBool::new(false), |_| true), Outcome::Overflow);
    }

    #[test]
    fn cancel_stops_the_walk_and_the_query() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("x"), "").unwrap();
        assert!(!search(root.path(), "x", false, &AtomicBool::new(true), |_| true));
        let index = Index::build(root.path().to_path_buf(), false);
        assert_eq!(index.query("x", &AtomicBool::new(true), |_| true), Outcome::Stopped);
    }
}
