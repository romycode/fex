//! Buscar en la carpeta actual mientras se escribe (`/`): el cursor salta a la primera entrada
//! cuyo nombre casa, sin filtrar la lista. Sin GPUI, para poder testearlo.
//!
//! Se compara en minúsculas. Un nombre que *empieza* por lo escrito gana a uno que solo lo
//! contiene, así `/rea` lleva a `README.md` antes que a `bread.txt`.

/// Índice al que saltar al escribir `query`. `keys` son los nombres en minúsculas, en el orden
/// de la lista. `None` si nada casa (el cursor se queda donde estaba).
pub fn first<'a>(keys: impl IntoIterator<Item = &'a str>, query: &str) -> Option<usize> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return None;
    }
    let mut contains = None;
    for (ix, key) in keys.into_iter().enumerate() {
        if key.starts_with(&query) {
            return Some(ix);
        }
        if contains.is_none() && key.contains(&query) {
            contains = Some(ix);
        }
    }
    contains
}

/// Siguiente (o anterior, con `forward = false`) entrada que contiene `query` a partir de
/// `from`, dando la vuelta al final. `None` si nada casa.
pub fn step<'a>(keys: impl IntoIterator<Item = &'a str>, query: &str, from: usize, forward: bool) -> Option<usize> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return None;
    }
    let hits: Vec<usize> =
        keys.into_iter().enumerate().filter(|(_, key)| key.contains(&query)).map(|(ix, _)| ix).collect();
    let next = if forward {
        hits.iter().find(|&&ix| ix > from).or(hits.first())
    } else {
        hits.iter().rev().find(|&&ix| ix < from).or(hits.last())
    };
    next.copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [&str; 5] = ["bread.txt", "docs", "readme.md", "src", "thread.rs"];

    #[test]
    fn prefix_wins_over_contains() {
        assert_eq!(first(KEYS, "rea"), Some(2));
        assert_eq!(first(KEYS, "READ"), Some(2));
        assert_eq!(first(KEYS, "ead."), Some(0));
        assert_eq!(first(KEYS, "zzz"), None);
        assert_eq!(first(KEYS, ""), None);
    }

    #[test]
    fn steps_through_matches_and_wraps() {
        // "ead" está en bread.txt (0), readme.md (2) y thread.rs (4).
        assert_eq!(step(KEYS, "ead", 0, true), Some(2));
        assert_eq!(step(KEYS, "ead", 2, true), Some(4));
        assert_eq!(step(KEYS, "ead", 4, true), Some(0));
        assert_eq!(step(KEYS, "ead", 0, false), Some(4));
        assert_eq!(step(KEYS, "ead", 2, false), Some(0));
        assert_eq!(step(KEYS, "src", 3, true), Some(3));
        assert_eq!(step(KEYS, "nope", 0, true), None);
    }

    #[test]
    fn non_ascii_names() {
        let keys = ["árbol", "canción.mp3"];
        assert_eq!(first(keys, "Á"), Some(0));
        assert_eq!(first(keys, "CIÓN"), Some(1));
    }
}
