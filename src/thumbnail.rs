//! Miniaturas según la especificación de freedesktop (Thumbnail Managing Standard):
//! `$XDG_CACHE_HOME/thumbnails/normal/<md5 de la URI>.png`, de 128 px, con `Thumb::URI` y
//! `Thumb::MTime` dentro del PNG. Así se comparten con Nautilus, Dolphin, Thunar…, y una
//! miniatura vieja (el fichero cambió) se rehace.
//!
//! Solo imágenes locales y no enormes. Todo bloqueante: se genera en segundo plano.

use std::{
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use md5::{Digest, Md5};

/// Lado de una miniatura "normal".
pub const SIZE: u32 = 128;
/// Lado máximo (px) y memoria máxima de una imagen a decodificar para hacer su miniatura.
const MAX_SIDE: u32 = 12_000;
const MAX_ALLOC: u64 = 192 * 1024 * 1024;
/// Más grande que esto no se decodifica para una miniatura (memoria y tiempo).
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// ¿Se le puede hacer miniatura a este fichero (por la extensión)?
pub fn supported(path: &Path) -> bool {
    let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) else { return false };
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff")
}

/// `file://` + ruta absoluta con los bytes que no son seguros escapados (RFC 3986), como la
/// escriben GLib y Qt: la URI tiene que ser idéntica para que el md5 coincida.
pub fn uri(path: &Path) -> String {
    const SAFE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'!')
        .remove(b'$')
        .remove(b'&')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')')
        .remove(b'*')
        .remove(b'+')
        .remove(b',')
        .remove(b';')
        .remove(b'=')
        .remove(b':')
        .remove(b'@');
    format!("file://{}", percent_encoding::percent_encode(path.as_os_str().as_bytes(), SAFE))
}

fn cache_root() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_CACHE.with(|dir| dir.borrow().clone()) {
        return Some(dir);
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("thumbnails"))
}

#[cfg(test)]
thread_local! {
    static TEST_CACHE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Dónde va (o está) la miniatura de `path`.
pub fn cache_path(path: &Path) -> Option<PathBuf> {
    let hash = Md5::digest(uri(path).as_bytes());
    let name: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(cache_root()?.join("normal").join(format!("{name}.png")))
}

fn mtime(path: &Path) -> io::Result<u64> {
    Ok(fs::metadata(path)?.modified()?.duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs())
}

/// La miniatura en caché, si existe y corresponde a la versión actual del fichero.
pub fn cached(path: &Path) -> Option<PathBuf> {
    let thumb = cache_path(path)?;
    let file = fs::File::open(&thumb).ok()?;
    let decoder = png::Decoder::new(io::BufReader::new(file));
    let reader = decoder.read_info().ok()?;
    let info = reader.info();
    let text = |key: &str| {
        info.uncompressed_latin1_text
            .iter()
            .find(|chunk| chunk.keyword == key)
            .map(|chunk| chunk.text.clone())
            .or_else(|| info.utf8_text.iter().find(|chunk| chunk.keyword == key).and_then(|chunk| chunk.get_text().ok()))
    };
    let current = mtime(path).ok()?.to_string();
    (text("Thumb::URI")? == uri(path) && text("Thumb::MTime")? == current).then_some(thumb)
}

/// Devuelve la miniatura de `path`, haciéndola si no está o está vieja.
/// ¿Se puede decodificar entera sin riesgo? Mira el tamaño del fichero y las dimensiones de la
/// cabecera (sin decodificar). Lo usa la vista rápida, que pinta la imagen completa.
pub fn safe_to_decode(path: &Path) -> bool {
    if fs::metadata(path).map_or(true, |meta| meta.len() > MAX_BYTES) {
        return false;
    }
    let Ok(reader) = image::ImageReader::open(path).and_then(|reader| reader.with_guessed_format()) else { return false };
    reader.into_dimensions().is_ok_and(|(width, height)| {
        width <= MAX_SIDE && height <= MAX_SIDE && u64::from(width) * u64::from(height) * 4 <= MAX_ALLOC
    })
}

pub fn get(path: &Path) -> io::Result<PathBuf> {
    if let Some(thumb) = cached(path) {
        return Ok(thumb);
    }
    if fs::metadata(path)?.len() > MAX_BYTES {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "demasiado grande para una miniatura"));
    }
    // Una imagen pequeña en disco puede declarar dimensiones enormes ("bomba"): con límites,
    // el decodificador la rechaza antes de reservar memoria. Se decodifican varias a la vez.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits);
    let image = reader.decode().map_err(io::Error::other)?;
    let thumb = image.thumbnail(SIZE, SIZE).into_rgba8();
    let target = cache_path(path).ok_or_else(|| io::Error::other("sin directorio de caché"))?;
    let dir = target.parent().ok_or_else(|| io::Error::other("ruta de caché"))?;
    // La especificación pide la carpeta privada.
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, thumb.width(), thumb.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.add_text_chunk("Thumb::URI".into(), uri(path)).map_err(io::Error::other)?;
        encoder.add_text_chunk("Thumb::MTime".into(), mtime(path)?.to_string()).map_err(io::Error::other)?;
        encoder.add_text_chunk("Software".into(), "fex".into()).map_err(io::Error::other)?;
        let mut writer = encoder.write_header().map_err(io::Error::other)?;
        writer.write_image_data(thumb.as_raw()).map_err(io::Error::other)?;
    }
    // Atómico: otro programa puede estar leyendo la caché a la vez.
    let mut pending = tempfile::Builder::new().prefix(".fex-thumb-").tempfile_in(dir)?;
    pending.write_all(&encoded)?;
    fs::set_permissions(pending.path(), std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    pending.persist(&target).map_err(|error| error.error)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_match_glib() {
        assert_eq!(uri(Path::new("/home/ana/a b.png")), "file:///home/ana/a%20b.png");
        assert_eq!(uri(Path::new("/tmp/niño.jpg")), "file:///tmp/ni%C3%B1o.jpg");
        assert_eq!(uri(Path::new("/tmp/x#y?.png")), "file:///tmp/x%23y%3F.png");
        // md5 de "file:///home/jens/photos/me.png", el ejemplo de la especificación.
        TEST_CACHE.with(|dir| *dir.borrow_mut() = Some("/c".into()));
        assert_eq!(
            cache_path(Path::new("/home/jens/photos/me.png")).unwrap(),
            Path::new("/c/normal/c6ee772d9e49320e97ec29a7eb5b1697.png")
        );
        TEST_CACHE.with(|dir| *dir.borrow_mut() = None);
    }

    #[test]
    fn makes_reuses_and_refreshes_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        TEST_CACHE.with(|cache| *cache.borrow_mut() = Some(dir.path().join("cache")));
        let picture = dir.path().join("foto.png");
        image::RgbImage::from_pixel(400, 200, image::Rgb([200, 30, 30])).save(&picture).unwrap();
        assert!(supported(&picture) && !supported(Path::new("a.txt")));

        let thumb = get(&picture).unwrap();
        let made = image::open(&thumb).unwrap();
        assert_eq!((made.width(), made.height()), (128, 64), "128 px por el lado largo");
        assert_eq!(cached(&picture), Some(thumb.clone()), "con sus metadatos, se reutiliza");

        // El fichero cambia: la miniatura deja de valer.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        fs::File::options().write(true).open(&picture).unwrap().set_modified(later).unwrap();
        assert_eq!(cached(&picture), None);
        assert!(get(&picture).is_ok());
        assert!(cached(&picture).is_some());

        // Un "png" que no es una imagen: error, sin miniatura.
        let broken = dir.path().join("roto.png");
        fs::write(&broken, "no soy un png").unwrap();
        assert!(get(&broken).is_err());
        TEST_CACHE.with(|cache| *cache.borrow_mut() = None);
    }
}
