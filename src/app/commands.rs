//! Registro de comandos: la única forma de exponer una acción al usuario.
//!
//! Cada comando se declara una vez con su id, etiqueta, icono, atajos, condición de
//! disponibilidad y acción. De aquí salen el teclado, el menú contextual, los botones de
//! la barra de herramientas y la paleta de comandos (`Ctrl+K`). Añadir una funcionalidad
//! nueva = añadir una entrada a [`COMMANDS`] (y, si procede, a un menú).
//!
//! Los atajos se escriben como en [`crate::keymap`]. Si dos comandos comparten atajo, gana
//! el primero de la lista cuyo `when` sea cierto: así `mod-d` fija carpetas en local y
//! descarga en S3.

use gpui::Context;

use super::Explorer;
use crate::{
    fs::SortColumn,
    i18n::Strings,
    icons::Icon,
    ops::Op,
};

type Run = fn(&mut Explorer, &mut Context<Explorer>);

pub struct Command {
    /// Identificador estable (`área.acción`). Lo usan menús, tests y, en el futuro, el keymap del usuario.
    pub id: &'static str,
    pub label: fn(&Strings) -> &'static str,
    pub icon: Option<Icon>,
    pub keys: &'static [&'static str],
    /// Se pinta en rojo: acciones destructivas.
    pub danger: bool,
    /// Aparece en la paleta. Los movimientos de cursor no.
    pub palette: bool,
    /// Disponible ahora. Si es falso no se ejecuta, no sale en menús ni en la paleta.
    pub when: fn(&Explorer) -> bool,
    /// Estado activado (botones conmutables).
    pub checked: Option<fn(&Explorer) -> bool>,
    pub run: Run,
}

impl Command {
    pub fn is_checked(&self, explorer: &Explorer) -> bool {
        self.checked.is_some_and(|checked| checked(explorer))
    }
}

const fn cmd(id: &'static str, label: fn(&Strings) -> &'static str, run: Run) -> Command {
    Command {
        id,
        label,
        icon: None,
        keys: &[],
        danger: false,
        palette: true,
        when: always,
        checked: None,
        run,
    }
}

impl Command {
    const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    const fn keys(mut self, keys: &'static [&'static str]) -> Self {
        self.keys = keys;
        self
    }
    const fn when(mut self, when: fn(&Explorer) -> bool) -> Self {
        self.when = when;
        self
    }
    const fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    const fn hidden(mut self) -> Self {
        self.palette = false;
        self
    }
    const fn checked(mut self, checked: fn(&Explorer) -> bool) -> Self {
        self.checked = Some(checked);
        self
    }
}

fn always(_: &Explorer) -> bool {
    true
}
fn no_label(_: &Strings) -> &'static str {
    ""
}
fn has_entries(e: &Explorer) -> bool {
    !e.entries.is_empty()
}
fn writable(e: &Explorer) -> bool {
    e.caps().write && e.can_start_job()
}
fn writable_with_targets(e: &Explorer) -> bool {
    writable(e) && has_items(e)
}
/// Hay algo seleccionado sobre lo que actuar (en la lista de buckets, no).
fn has_items(e: &Explorer) -> bool {
    !e.target_items().is_empty()
}

/// Todos los comandos. El orden importa para resolver atajos compartidos.
pub static COMMANDS: &[Command] = &[
    // ------------------------------------------------------------- navegación
    // En la cuadrícula, ←/→ mueven el cursor (en la lista abren y suben).
    cmd("cursor.left", no_label, |e, cx| e.move_cursor(-1, false, cx)).keys(&["left", "h"]).when(|e| e.grid).hidden(),
    cmd("cursor.right", no_label, |e, cx| e.move_cursor(1, false, cx)).keys(&["right", "l"]).when(|e| e.grid).hidden(),
    cmd("nav.open", |s| s.open, |e, cx| e.open_cursor(cx))
        .icon(Icon::Open)
        .keys(&["enter", "right", "l"])
        .when(|e| e.cursor_entry().is_some_and(|entry| entry.kind.is_dir() || e.caps().open_files)),
    cmd("nav.up", |s| s.go_up, |e, cx| e.go_up(cx)).icon(Icon::ArrowUp).keys(&[
        "alt-up",
        "backspace",
        "left",
        "h",
    ]),
    cmd("nav.back", |s| s.go_back, |e, cx| e.go_back(cx))
        .icon(Icon::ArrowLeft)
        .keys(&["alt-left", "mac:mod-["])
        .when(|e| e.history.can_go_back()),
    cmd("nav.forward", |s| s.go_forward, |e, cx| e.go_forward(cx))
        .icon(Icon::ArrowRight)
        .keys(&["alt-right", "mac:mod-]"])
        .when(|e| e.history.can_go_forward()),
    cmd("tab.new", |s| s.new_tab, |e, cx| e.new_tab(None, cx)).icon(Icon::Plus).keys(&["mod-t"]),
    cmd("tab.open", |s| s.open_in_new_tab, |e, cx| e.open_in_new_tab(cx))
        .icon(Icon::Folder)
        .when(|e| e.cursor_entry().is_some_and(|entry| entry.kind.is_dir())),
    cmd("tab.close", |s| s.close_tab, |e, cx| e.close_active_tab(cx)).icon(Icon::Close).keys(&["mod-w"]).when(|e| e.tab_count() > 1),
    cmd("tab.next", |s| s.next_tab, |e, cx| e.cycle_tab(1, cx)).keys(&["ctrl-tab", "mod-pagedown"]).when(|e| e.tab_count() > 1),
    cmd("tab.previous", |s| s.previous_tab, |e, cx| e.cycle_tab(-1, cx))
        .keys(&["ctrl-shift-tab", "mod-pageup"])
        .when(|e| e.tab_count() > 1),
    cmd("view.preview", |s| s.quick_look, |e, cx| e.toggle_preview(cx)).icon(Icon::Eye).keys(&["space"]).when(|e| e.cursor_entry().is_some()),
    cmd("view.list", |s| s.view_list, |e, cx| e.set_grid(false, cx)).icon(Icon::List).keys(&["mod-1"]).checked(|e| !e.grid),
    cmd("view.grid", |s| s.view_grid, |e, cx| e.set_grid(true, cx)).icon(Icon::Grid).keys(&["mod-2"]).checked(|e| e.grid),
    cmd("view.split", |s| s.split_view, |e, cx| e.toggle_split(cx)).icon(Icon::Columns).keys(&["f3"]).checked(|e| e.other.is_some()),
    cmd("pane.focus_other", |s| s.other_pane, |e, cx| e.focus_other_pane(cx)).keys(&["tab"]).when(|e| e.other.is_some()),
    cmd("pane.copy", |s| s.copy_to_other_pane, |e, cx| e.paste_into_other_pane(crate::ops::Op::Copy, cx))
        .icon(Icon::Copy)
        .keys(&["shift-f5"])
        .when(|e| e.other.as_ref().is_some_and(|o| o.source.capabilities().write) && has_items(e)),
    cmd("pane.move", |s| s.move_to_other_pane, |e, cx| e.paste_into_other_pane(crate::ops::Op::Move, cx))
        .icon(Icon::Cut)
        .keys(&["shift-f6"])
        .when(|e| e.other.as_ref().is_some_and(|o| o.source.capabilities().write) && e.caps().write && has_items(e)),
    cmd("app.set_default", |s| s.set_default_file_manager, |e, cx| e.set_default_file_manager(cx))
        .icon(Icon::Folder)
        .when(|_| cfg!(target_os = "linux")),
    cmd("app.new_window", |s| s.new_window, |e, cx| e.new_window(cx)).icon(Icon::Plus).keys(&["mod-n"]),
    cmd("nav.open_with", |s| s.open_with, |e, cx| e.open_with(cx)).icon(Icon::Open).when(|e| e.can_open_with()),
    cmd("nav.terminal", |s| s.open_terminal, |e, cx| e.open_terminal(cx))
        .icon(Icon::Terminal)
        .keys(&["f4"])
        .when(|e| e.source.is_local()),
    cmd("view.find", |s| s.find, |e, cx| e.start_find(cx)).icon(Icon::Search).keys(&["mod-f", "/"]).when(has_entries),
    cmd("view.search", |s| s.search, |e, cx| e.start_search(cx))
        .icon(Icon::Search)
        .keys(&["mod-shift-f"])
        .when(|e| e.source.is_local()),
    cmd("nav.location", |s| s.go_to, |e, cx| e.edit_location(cx)).icon(Icon::Folder).keys(&["mod-l"]).when(|e| e.source.is_local()),
    cmd("nav.s3", |s| s.s3_browse, |e, cx| e.browse_s3(cx)).icon(Icon::Globe),
    cmd("s3.add", |s| s.s3_add, |e, cx| e.add_connection(cx)).icon(Icon::Plus),
    cmd("servers.add", |s| s.server_add, |e, cx| e.add_server(cx)).icon(Icon::Server),
    cmd("s3.edit", |s| s.s3_edit, |e, cx| e.edit_current_connection(cx))
        .icon(Icon::Pencil)
        .when(|e| !e.source.is_local()),
    cmd("view.refresh", |s| s.refresh, |e, cx| e.reload(Vec::new(), cx)).icon(Icon::Refresh).keys(&["f5", "mod-r"]),
    cmd("view.hidden", |s| s.hidden, |e, cx| e.toggle_hidden(cx))
        .icon(Icon::Eye)
        .keys(&["linux:mod-h", "mac:mod-shift-.", "mac:mod-shift->", "."])
        .when(|e| e.caps().hidden_files)
        .checked(|e| e.show_hidden),
    cmd("view.home_only", |s| s.home_only, |e, cx| e.toggle_home_only(cx)).icon(Icon::Home).checked(|e| e.scope.is_some()),
    cmd("view.sort_name", |s| s.sort_name, |e, cx| e.change_sort(SortColumn::Name, cx)),
    cmd("view.sort_size", |s| s.sort_size, |e, cx| e.change_sort(SortColumn::Size, cx)),
    cmd("view.sort_date", |s| s.sort_date, |e, cx| e.change_sort(SortColumn::Modified, cx)),
    cmd("view.theme", |s| s.cycle_theme, |e, cx| e.cycle_theme(cx)).icon(Icon::Contrast).keys(&["t"]),
    cmd("view.lang", |s| s.cycle_lang, |e, cx| e.cycle_lang(cx)).icon(Icon::Globe).keys(&["i"]),
    cmd("app.palette", |s| s.palette, |e, cx| e.open_palette(cx)).keys(&["mod-k", "mod-shift-p"]).hidden(),
    cmd("app.edit_keymap", |s| s.edit_keymap, |e, cx| e.edit_keymap(cx)).icon(Icon::Pencil),
    cmd("app.reload_keymap", |s| s.reload_keymap, |e, cx| e.reload_keymap(cx)).icon(Icon::Refresh),
    cmd("app.quit", |s| s.quit, |_, cx| cx.quit()).keys(&["mod-q", "q"]).when(|e| e.jobs.busy.is_empty()),
    // -------------------------------------------------------------- selección
    cmd("cursor.down", no_label, |e, cx| e.move_cursor(e.vertical_step(), false, cx)).keys(&["down", "j"]).hidden(),
    cmd("cursor.up", no_label, |e, cx| e.move_cursor(-e.vertical_step(), false, cx)).keys(&["up", "k"]).hidden(),
    cmd("cursor.page_down", no_label, |e, cx| e.move_cursor(25, false, cx)).keys(&["pagedown"]).hidden(),
    cmd("cursor.page_up", no_label, |e, cx| e.move_cursor(-25, false, cx)).keys(&["pageup"]).hidden(),
    cmd("cursor.first", no_label, |e, cx| e.move_cursor(isize::MIN, false, cx)).keys(&["home", "g"]).hidden(),
    cmd("cursor.last", no_label, |e, cx| e.move_cursor(isize::MAX, false, cx)).keys(&["end"]).hidden(),
    cmd("select.down", no_label, |e, cx| e.move_cursor(1, true, cx)).keys(&["shift-down"]).hidden(),
    cmd("select.up", no_label, |e, cx| e.move_cursor(-1, true, cx)).keys(&["shift-up"]).hidden(),
    cmd("select.page_down", no_label, |e, cx| e.move_cursor(25, true, cx)).keys(&["shift-pagedown"]).hidden(),
    cmd("select.page_up", no_label, |e, cx| e.move_cursor(-25, true, cx)).keys(&["shift-pageup"]).hidden(),
    cmd("select.first", no_label, |e, cx| e.move_cursor(isize::MIN, true, cx)).keys(&["shift-home"]).hidden(),
    cmd("select.last", no_label, |e, cx| e.move_cursor(isize::MAX, true, cx)).keys(&["shift-end"]).hidden(),
    cmd("select.all", |s| s.select_all, |e, cx| e.select_all(cx)).icon(Icon::SelectAll).keys(&["mod-a"]).when(has_entries),
    cmd("select.clear", no_label, |e, cx| e.escape(cx)).keys(&["escape"]).hidden(),
    // ----------------------------------------------------------- operaciones
    cmd("file.cut", |s| s.cut, |e, cx| e.copy_or_cut(Op::Move, cx))
        .icon(Icon::Cut)
        .keys(&["mod-x"])
        .when(|e| e.caps().write && has_items(e)),
    cmd("file.copy", |s| s.copy, |e, cx| e.copy_or_cut(Op::Copy, cx))
        .icon(Icon::Copy)
        .keys(&["mod-c"])
        .when(has_items),
    cmd("file.paste", |s| s.paste, |e, cx| e.paste(cx)).icon(Icon::Paste).keys(&["mod-v"]).when(writable),
    cmd("file.batch_rename", |s| s.batch_rename, |e, cx| e.start_batch_rename(cx))
        .icon(Icon::Pencil)
        .keys(&["f2"])
        .when(|e| e.source.is_local() && e.caps().write && e.selection.marked_len() > 1),
    cmd("file.rename", |s| s.rename, |e, cx| e.start_rename(cx))
        .icon(Icon::Pencil)
        .keys(&["f2"])
        .when(writable_with_targets),
    cmd("file.new_folder", |s| s.new_folder, |e, cx| e.new_folder(cx))
        .icon(Icon::FolderPlus)
        .keys(&["mod-shift-n"])
        .when(writable),
    cmd("file.new_file", |s| s.new_file, |e, cx| e.new_file(cx))
        .icon(Icon::FilePlus)
        .keys(&["mod-alt-n"])
        .when(|e| e.source.is_local() && writable(e)),
    cmd("file.duplicate", |s| s.duplicate, |e, cx| e.duplicate(cx))
        .icon(Icon::Copy)
        .keys(&["mod-shift-d"])
        .when(writable_with_targets),
    cmd("file.compress", |s| s.compress, |e, cx| e.compress_selection(cx))
        .icon(Icon::FileArchive)
        .when(|e| e.source.is_local() && e.caps().write && e.can_start_job() && !e.target_paths().is_empty()),
    cmd("file.extract", |s| s.extract, |e, cx| e.extract_selection(cx))
        .icon(Icon::FileArchive)
        .when(|e| {
            e.source.is_local()
                && e.caps().write
                && e.can_start_job()
                && e.cursor_entry().is_some_and(|entry| super::file_ops::is_archive(std::path::Path::new(&entry.name)))
        }),
    cmd("file.copy_path", |s| s.copy_path, |e, cx| e.copy_path(cx))
        .icon(Icon::Link)
        .keys(&["mod-alt-c"])
        .when(|e| has_items(e) || !matches!(e.source, crate::backend::Location::S3(crate::s3::Location::Buckets { .. }))),
    cmd("file.properties", |s| s.properties, |e, cx| e.show_properties(cx))
        .icon(Icon::Info)
        .keys(&["mod-i", "linux:alt-enter"])
        .when(|e| e.source.is_local()),
    cmd("file.trash", |s| s.trash, |e, cx| e.trash_selection(cx))
        .icon(Icon::Trash)
        .keys(&["mac:mod-backspace", "delete"])
        .when(|e| e.caps().trash && writable_with_targets(e)),
    cmd("file.delete", |s| s.delete, |e, cx| e.ask_delete(cx))
        .icon(Icon::DeleteForever)
        // Sin papelera (S3), Supr y ⌘⌫ piden borrar permanentemente: `file.trash` va antes.
        .keys(&["mac:mod-shift-backspace", "shift-delete", "delete", "mac:mod-backspace"])
        .when(writable_with_targets)
        .danger(),
    cmd("file.undo", |s| s.undo, |e, cx| e.undo_last(cx))
        .icon(Icon::Undo)
        .keys(&["mod-z"])
        .when(|e| e.can_start_job() && !e.jobs.undo.is_empty()),
    cmd("view.trash", |s| s.show_trash, |e, cx| e.show_trash(cx)).icon(Icon::Trash),
    cmd("file.redo", |s| s.redo, |e, cx| e.redo_last(cx))
        .icon(Icon::Redo)
        .keys(&["mod-shift-z", "linux:mod-y"])
        .when(|e| e.can_start_job() && !e.jobs.redo.is_empty()),
    cmd("file.download", |s| s.download, |e, cx| e.download_selection(cx))
        .icon(Icon::Download)
        .keys(&["mod-d"])
        .when(|e| e.caps().download && e.can_start_job() && has_items(e)),
    cmd("job.cancel", |s| s.cancel_job, |e, cx| e.cancel_job(cx))
        .icon(Icon::Close)
        .when(|e| e.jobs.busy.iter().any(|running| !running.progress.is_cancelled())),
    cmd("places.pin", |s| s.pin_folder, |e, cx| e.toggle_pin(cx))
        .icon(Icon::Pin)
        .keys(&["mod-d"])
        .when(|e| e.caps().pin && e.places.pins.is_some())
        .checked(|e| e.is_pinned()),
];

pub fn find(id: &str) -> &'static Command {
    COMMANDS.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("comando desconocido: {id}"))
}

/// Entrada de menú: un comando o un separador. `Single` solo aparece con un único objetivo.
#[derive(Clone, Copy)]
pub enum MenuItem {
    Cmd(&'static str),
    Single(&'static str),
    Separator,
}

use MenuItem::{Cmd, Separator, Single};

/// Menú al hacer clic derecho sobre una fila.
pub static ITEM_MENU: &[MenuItem] = &[
    Single("nav.open"),
    Single("tab.open"),
    Single("nav.open_with"),
    Separator,
    Cmd("file.download"),
    Cmd("file.cut"),
    Cmd("file.copy"),
    Cmd("file.paste"),
    Cmd("file.duplicate"),
    Cmd("file.copy_path"),
    Separator,
    Cmd("file.compress"),
    Cmd("file.extract"),
    Separator,
    Single("file.rename"),
    Cmd("file.batch_rename"),
    Separator,
    Cmd("file.trash"),
    Cmd("file.delete"),
    Separator,
    Cmd("file.properties"),
];

/// Menú al hacer clic derecho en una zona vacía.
pub static BACKGROUND_MENU: &[MenuItem] = &[
    Cmd("file.undo"),
    Cmd("file.redo"),
    Separator,
    Cmd("file.paste"),
    Cmd("file.new_folder"),
    Cmd("file.new_file"),
    Separator,
    Cmd("nav.terminal"),
    Cmd("file.copy_path"),
    Separator,
    Cmd("view.refresh"),
    Cmd("select.all"),
    Separator,
    Cmd("file.properties"),
];

/// Comandos visibles de un menú, sin separadores al principio, al final ni repetidos.
pub fn resolve_menu(items: &[MenuItem], explorer: &Explorer) -> Vec<Option<&'static Command>> {
    let single = explorer.selection.targets(&explorer.entries).len() == 1;
    let mut out: Vec<Option<&'static Command>> = Vec::new();
    for item in items {
        match *item {
            Separator => {
                if out.last().is_some_and(Option::is_some) {
                    out.push(None);
                }
            }
            Cmd(id) | Single(id) => {
                let command = find(id);
                if (command.when)(explorer) && (single || !matches!(item, Single(_))) {
                    out.push(Some(command));
                }
            }
        }
    }
    if out.last().is_some_and(Option::is_none) {
        out.pop();
    }
    out
}

/// Ejecuta el primer comando disponible cuyo atajo case con la pulsación.
pub fn dispatch(explorer: &mut Explorer, keystroke: &gpui::Keystroke, cx: &mut Context<Explorer>) -> bool {
    let Some(command) = explorer.bindings.find(explorer, keystroke) else {
        return false;
    };
    run(explorer, command, cx);
    true
}

pub fn run(explorer: &mut Explorer, command: &Command, cx: &mut Context<Explorer>) {
    if !(command.when)(explorer) {
        return;
    }
    // Desde el menú de una zona vacía, las acciones de carpeta son sobre la carpeta actual.
    explorer.background_action = explorer.menu.take().is_some_and(|menu| !menu.on_item);
    let started = std::time::Instant::now();
    crate::telemetry::set_last_command(command.id);
    (command.run)(explorer, cx);
    log_command(command.id, started.elapsed());
    explorer.background_action = false;
    cx.notify();
}

/// Lo que tarda la parte síncrona (en el hilo de UI) de cada comando. Los movimientos del
/// cursor son cientos por minuto: solo se apuntan si tardan.
fn log_command(id: &'static str, took: std::time::Duration) {
    let movement = id.starts_with("cursor.") || id.starts_with("select.") && id != "select.all";
    if movement && took < std::time::Duration::from_millis(16) {
        return;
    }
    crate::telemetry::event("command", serde_json::json!({ "id": id, "ms": crate::telemetry::ms(took) }));
}

/// Puntuación de coincidencia para la paleta: subcadena > iniciales > subsecuencia.
pub fn fuzzy_score(label: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    let label = label.to_lowercase();
    let query = query.to_lowercase();
    if let Some(at) = label.find(&query) {
        return Some(1000 - at.min(999) as u32);
    }
    let mut chars = label.chars();
    query.chars().filter(|c| !c.is_whitespace()).all(|q| chars.any(|c| c == q)).then_some(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{i18n::Lang, keymap};
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_menus_reference_known_commands() {
        let mut seen = HashSet::new();
        for command in COMMANDS {
            assert!(seen.insert(command.id), "id repetido: {}", command.id);
            for spec in command.keys {
                let valid = [keymap::Platform::Linux, keymap::Platform::Mac]
                    .into_iter()
                    .any(|platform| keymap::Chord::parse(spec, platform).is_some());
                assert!(valid, "atajo inválido en {}: {spec}", command.id);
            }
        }
        for item in ITEM_MENU.iter().chain(BACKGROUND_MENU) {
            if let Cmd(id) | Single(id) = item {
                assert!(seen.contains(id), "el menú usa un comando desconocido: {id}");
            }
        }
    }

    /// En cada plataforma, un atajo solo se comparte a propósito (con `when` excluyentes) y
    /// ningún comando con atajo se queda sin él en una de las dos.
    #[test]
    fn shortcuts_are_consistent_on_linux_and_macos() {
        use keymap::{Chord, Platform};
        // Atajos compartidos a propósito: local vs. S3.
        // Papelera vs. borrado permanente: el segundo solo responde donde no hay papelera.
        // F2: renombrar en lote si hay varios marcados (va antes), si no, renombrar.
        // ←/→ (y h/l): en la cuadrícula mueven el cursor; en la lista suben y abren
        // (cursor.left/right van antes y solo responden con la cuadrícula).
        const SHARED: &[&str] = &["mod-d", "mod-l", "delete", "mod-backspace", "left", "right", "h", "l", "f2"];
        for platform in [Platform::Linux, Platform::Mac] {
            let mut owners: std::collections::HashMap<Chord, Vec<&str>> = Default::default();
            for command in COMMANDS {
                let chords: Vec<_> = command.keys.iter().filter_map(|spec| Chord::parse(spec, platform)).collect();
                assert!(
                    command.keys.is_empty() || !chords.is_empty(),
                    "{} no tiene atajo en {platform:?}",
                    command.id
                );
                for chord in chords {
                    owners.entry(chord).or_default().push(command.id);
                }
            }
            for (chord, ids) in owners {
                let spec = command_spec(&chord);
                assert!(ids.len() == 1 || SHARED.contains(&spec.as_str()), "{spec} repetido en {platform:?}: {ids:?}");
            }
        }
    }

    fn command_spec(chord: &keymap::Chord) -> String {
        let mut spec = String::new();
        for (on, name) in [(chord.command, "mod-"), (chord.ctrl, "ctrl-"), (chord.alt, "alt-"), (chord.shift, "shift-")] {
            if on {
                spec.push_str(name);
            }
        }
        spec + chord.key
    }

    #[test]
    fn palette_commands_have_labels_in_every_language() {
        for lang in [Lang::Es, Lang::Ca, Lang::En] {
            for command in COMMANDS.iter().filter(|c| c.palette) {
                assert!(!(command.label)(lang.t()).is_empty(), "{} sin etiqueta", command.id);
            }
        }
    }

    #[test]
    fn fuzzy_prefers_substrings() {
        assert!(fuzzy_score("Nueva carpeta", "carp").unwrap() > fuzzy_score("Nueva carpeta", "nc").unwrap());
        assert_eq!(fuzzy_score("Copiar", "xyz"), None);
        assert_eq!(fuzzy_score("Copiar", ""), Some(0));
        assert!(fuzzy_score("Mover a la papelera", "mvpap").is_some());
    }
}
