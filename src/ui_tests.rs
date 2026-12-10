use std::{ffi::OsString, os::unix::ffi::OsStringExt, sync::Arc};

use gpui::{App, AppContext, HeadlessAppContext, KeyDownEvent, Keystroke, PlatformInput, Window, px, size};

use crate::{
    app::{Explorer, LocationInput, Modal},
    fs::SortColumn,
    icons::Assets,
    ops::Op,
    theme::Mode,
};

fn key(window: &mut Window, cx: &mut App, value: &'static str) {
    window.dispatch_event(
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke::parse(value).unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        cx,
    );
}

/// Los trabajos corren en un hilo del sistema: `run_until_parked` no basta para esperarlos.
fn wait_for_jobs(app: &mut HeadlessAppContext, handle: gpui::WindowHandle<Explorer>) {
    for _ in 0..500 {
        app.run_until_parked();
        if !handle.update(app, |explorer, _, _| explorer.is_busy()).unwrap() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("el trabajo no terminó a tiempo");
}

#[test]
fn navigation_sort_and_location_use_real_ui_entry_points() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("first");
    let second = folder.path().join("second");
    std::fs::create_dir_all(first.join("folder")).unwrap();
    std::fs::create_dir(&second).unwrap();
    std::fs::write(first.join("small"), "x").unwrap();
    std::fs::write(first.join("large"), "longer file").unwrap();
    let raw = OsString::from_vec(vec![b'r', b'a', b'w', b'-', 0xff]);
    std::fs::write(first.join(&raw), "raw name").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let start = first.clone();
    let handle = app.open_window(size(px(1000.), px(640.)), move |window, cx| {
        let view = cx.new(|cx| Explorer::new(start, window, cx));
        window.focus(&view.read(cx).focus.clone(), cx);
        view
    }).unwrap();
    app.run_until_parked();
    app.update_window(handle.into(), |_, window, cx| { let _ = window.draw(cx); }).unwrap();
    handle.update(&mut app, |explorer, _, cx| {
        explorer.selection.cursor = explorer.entries.iter().position(|entry| entry.name == raw).unwrap();
        assert_eq!(explorer.target_paths(), [first.join(&raw)]);
        explorer.change_sort(SortColumn::Size, cx);
        assert_eq!(explorer.target_paths(), [first.join(&raw)]);
        assert!(explorer.entries[0].kind.is_dir());
    }).unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-l")).unwrap();
    handle.update(&mut app, |explorer, _, _| {
        let Modal::Location(LocationInput::Local(input)) = &mut explorer.modal else {
            panic!("Ctrl+L should open the local location input");
        };
        input.insert(second.to_str().unwrap());
    }).unwrap();
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
        key(window, cx, "enter");
    }).unwrap();
    handle.update(&mut app, |explorer, _, _| {
        assert_eq!(explorer.cwd, second);
        assert!(explorer.entries.is_empty());
        assert!(explorer.target_paths().is_empty());
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, cx| {
        explorer.navigate(first.clone(), None, cx);
    }).unwrap();
    app.run_until_parked();
    for mode in [Mode::Light, Mode::Dark] {
        handle.update(&mut app, |explorer, _, cx| {
            explorer.mode = mode;
            explorer.modal = Modal::Errors(vec!["Example failure".into()]);
            cx.notify();
        }).unwrap();
        app.run_until_parked();
        app.update_window(handle.into(), |_, window, cx| { let _ = window.draw(cx); }).unwrap();
        let screenshot = app.capture_screenshot(handle.into()).unwrap();
        assert!(screenshot.width() >= 1000);
        assert!(screenshot.height() >= 640);
        app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
        handle.update(&mut app, |explorer, _, _| assert!(matches!(explorer.modal, Modal::None))).unwrap();
    }
    let destination = second.join("missing");
    handle.update(&mut app, |explorer, _, cx| {
        explorer.paste_paths(vec![first.join("small")], destination.clone(), Op::Copy, cx);
        assert_eq!(explorer.jobs.busy.len(), 1);
        // Varias operaciones pueden ir a la vez: crear una carpeta no espera a la copia.
        assert!(explorer.can_start_job());
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    handle.update(&mut app, |explorer, _, _| {
        assert!(matches!(explorer.modal, Modal::Errors(_)));
        assert!(explorer.jobs.retry_paste.is_some());
    }).unwrap();
    std::fs::create_dir(&destination).unwrap();
    handle.update(&mut app, |explorer, _, cx| {
        explorer.modal = Modal::None;
        let retry = explorer.jobs.retry_paste.take().unwrap();
        explorer.paste_paths(retry.sources, retry.destination, retry.operation, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(destination.join("small")).unwrap(), "x");
    handle.update(&mut app, |explorer, _, cx| {
        assert!(explorer.jobs.busy.is_empty());
        assert!(matches!(explorer.modal, Modal::None));
        explorer.undo_last(cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!destination.join("small").exists());
    assert_eq!(std::fs::read_to_string(first.join("small")).unwrap(), "x");

}

fn open(app: &mut HeadlessAppContext, dir: std::path::PathBuf) -> gpui::WindowHandle<Explorer> {
    let handle = app
        .open_window(size(px(1000.), px(640.)), move |window, cx| {
            let view = cx.new(|cx| Explorer::new(dir, window, cx));
            window.focus(&view.read(cx).focus.clone(), cx);
            view
        })
        .unwrap();
    app.run_until_parked();
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
    })
    .unwrap();
    handle
}

/// Guarda una captura si `FEX_SCREENSHOT_DIR` está definido (revisión visual manual).
fn screenshot(app: &mut HeadlessAppContext, handle: gpui::WindowHandle<Explorer>, name: &str) {
    app.run_until_parked();
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
    })
    .unwrap();
    let image = app.capture_screenshot(handle.into()).unwrap();
    if let Some(dir) = std::env::var_os("FEX_SCREENSHOT_DIR") {
        image.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn commands_drive_keyboard_palette_and_menus() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    for name in ["alpha.txt", "beta.rs", "gamma.png"] {
        std::fs::write(root.join(name), name).unwrap();
    }
    std::fs::create_dir(root.join("docs")).unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, root.clone());
    handle.update(&mut app, |e, _, cx| {
        e.mode = Mode::Dark;
        cx.notify();
    }).unwrap();
    screenshot(&mut app, handle, "list");

    // Teclado → registro: el cursor baja y Shift amplía la selección.
    app.update_window(handle.into(), |_, window, cx| {
        key(window, cx, "down");
        key(window, cx, "shift-down");
    })
    .unwrap();
    handle.update(&mut app, |e, _, _| {
        assert_eq!(e.selection.cursor, 2);
        assert_eq!(e.target_names().len(), 2);
    }).unwrap();

    // Menú contextual: solo comandos disponibles, sin separadores colgando.
    handle.update(&mut app, |e, _, cx| {
        e.menu = Some(crate::app::Menu { pos: gpui::point(px(400.), px(200.)), on_item: true });
        let items = crate::app::commands::resolve_menu(crate::app::commands::ITEM_MENU, e);
        assert!(items.first().unwrap().is_some() && items.last().unwrap().is_some());
        let ids: Vec<_> = items.iter().flatten().map(|c| c.id).collect();
        assert!(ids.contains(&"file.copy") && !ids.contains(&"file.rename") && !ids.contains(&"file.download"));
        cx.notify();
    }).unwrap();
    screenshot(&mut app, handle, "menu");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
    handle.update(&mut app, |e, _, _| {
        assert!(e.menu.is_none());
        assert_eq!(e.target_names().len(), 2, "Esc con menú abierto solo cierra el menú");
    }).unwrap();

    // Paleta: Ctrl+K, filtrar, Enter ejecuta.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-k")).unwrap();
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::Palette(_)))).unwrap();
    for ch in ["n", "e", "w", " ", "f"] {
        app.update_window(handle.into(), |_, window, cx| {
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke { key_char: Some(ch.into()), ..Keystroke::parse(if ch == " " { "space" } else { ch }).unwrap() },
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            )
        })
        .unwrap();
    }
    handle.update(&mut app, |e, _, cx| {
        e.lang = crate::i18n::Lang::En;
        let Modal::Palette(p) = &e.modal else { panic!("la paleta debería seguir abierta") };
        let query = p.input.text.clone();
        assert_eq!(query, "new f");
        assert_eq!(e.palette_matches(&query)[0].id, "file.new_folder");
        cx.notify();
    }).unwrap();
    screenshot(&mut app, handle, "palette");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert!(matches!(e.modal, Modal::Rename(_)), "la carpeta nueva entra en modo renombrar");
    }).unwrap();
    assert!(root.join("New Folder").is_dir());
    screenshot(&mut app, handle, "rename");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();

    // Borrado permanente: el diálogo de confirmación se pinta (y Esc lo cierra sin borrar).
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "shift-delete")).unwrap();
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::ConfirmDelete(_)))).unwrap();
    screenshot(&mut app, handle, "confirm-delete");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::None))).unwrap();
    assert!(root.join("New Folder").is_dir(), "Esc no borra");

    // Deshacer desde el teclado.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-z")).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!root.join("New Folder").exists());

    // Con un trabajo en marcha se puede seguir escribiendo, y se ofrece cancelarlo.
    handle.update(&mut app, |e, _, cx| {
        let sources = vec![root.join("alpha.txt")];
        e.paste_paths(sources, root.join("docs"), Op::Copy, cx);
        assert!(e.is_busy());
        assert!((crate::app::commands::find("file.paste").when)(e));
        assert!((crate::app::commands::find("job.cancel").when)(e));
        e.cancel_job(cx);
        assert!(!(crate::app::commands::find("job.cancel").when)(e), "ya se pidió parar");
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    handle.update(&mut app, |e, _, _| assert!(!e.is_busy())).unwrap();
}

#[test]
fn user_config_keymap_and_s3_connections_end_to_end() {
    let config = tempfile::tempdir().unwrap();
    std::fs::write(
        config.path().join(crate::app::bindings::FILE_NAME),
        "file.new_folder = n\nview.theme =\nbogus.command = x\n",
    )
    .unwrap();
    // Su propio keymap; los pins también van al directorio temporal.
    let _config = crate::config::test_lock();
    crate::config::set_test_dir(Some(config.path().to_path_buf()));
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::config::set_test_dir(None);
        }
    }
    let _reset = Reset;
    let folder = tempfile::tempdir().unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, folder.path().to_path_buf());
    handle.update(&mut app, |e, _, _| {
        let new_folder = crate::app::commands::find("file.new_folder");
        e.lang = crate::i18n::Lang::En;
        assert_eq!(e.shortcut(new_folder), "N");
        assert_eq!(e.shortcut(crate::app::commands::find("view.theme")), "");
    }).unwrap();
    let mode = handle.update(&mut app, |e, _, _| e.mode).unwrap();
    app.update_window(handle.into(), |_, window, cx| {
        key(window, cx, "t");
        key(window, cx, "n");
    })
    .unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert!(e.mode == mode, "`t` ya no cambia el tema");
        assert!(matches!(e.modal, Modal::Rename(_)));
    }).unwrap();
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1, "`n` crea la carpeta");
    // Ctrl+Fin / Ctrl+Inicio llevan el cursor al final / principio del nombre.
    let rename_cursor = |app: &mut HeadlessAppContext| {
        handle.update(app, |e, _, _| {
            let Modal::Rename(r) = &e.modal else { panic!("debería seguir renombrando") };
            (r.input.cursor, r.input.sel.clone(), r.input.text.len())
        }).unwrap()
    };
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-end")).unwrap();
    let (cursor, sel, len) = rename_cursor(&mut app);
    assert_eq!((cursor, sel), (len, None), "Ctrl+Fin va al final");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-home")).unwrap();
    assert_eq!(rename_cursor(&mut app).0, 0, "Ctrl+Inicio va al principio");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();

    // ---- conexiones S3: sin fichero hay una con las credenciales del sistema
    handle.update(&mut app, |e, _, _| {
        assert_eq!(e.s3_connections.len(), 1);
        assert_eq!(e.s3_connections[0].name, crate::s3::connection::DEFAULT_NAME);
    }).unwrap();

    // Añadir una con host, claves y CA desde el teclado.
    let type_text = |app: &mut HeadlessAppContext, text: &str| {
        handle.update(app, |e, _, cx| {
            let Modal::Connection(form) = &mut e.modal else { panic!("el formulario debería estar abierto") };
            form.select_all();
            form.insert(text);
            cx.notify();
        }).unwrap();
    };
    let tab = |app: &mut HeadlessAppContext| app.update_window(handle.into(), |_, window, cx| key(window, cx, "tab")).unwrap();
    handle.update(&mut app, |e, _, cx| crate::app::commands::run(e, crate::app::commands::find("s3.add"), cx)).unwrap();
    type_text(&mut app, "Emulador");
    tab(&mut app);
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "space")).unwrap();
    tab(&mut app);
    type_text(&mut app, "AKIAEMULATOR");
    tab(&mut app);
    type_text(&mut app, "secreto");
    tab(&mut app);
    tab(&mut app);
    type_text(&mut app, "127.0.0.1:9297");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    handle.update(&mut app, |e, _, _| {
        let Modal::Connection(form) = &e.modal else { panic!("un host sin esquema no se guarda") };
        assert!(form.error.is_some());
    }).unwrap();
    type_text(&mut app, "https://127.0.0.1:9297");
    handle.update(&mut app, |e, _, cx| {
        let Modal::Connection(form) = &mut e.modal else { unreachable!() };
        form.toggle(crate::app::connection_form::Row::PathStyle);
        form.focus_row(crate::app::connection_form::Row::Text(crate::app::connection_form::Field::CaFile));
        cx.notify();
    }).unwrap();
    type_text(&mut app, "/tmp/ca.pem");
    screenshot(&mut app, handle, "s3-connection");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert!(matches!(e.modal, Modal::None));
        assert_eq!(e.s3_connections.len(), 2);
        // Guardar una conexión nueva la abre.
        assert!(matches!(&e.source, crate::backend::Location::S3(l) if l.connection() == "Emulador"));
    }).unwrap();
    screenshot(&mut app, handle, "s3-sidebar");
    let file = config.path().join(crate::s3::connection::FILE_NAME);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("[Emulador]") && saved.contains("endpoint = https://127.0.0.1:9297"), "{saved}");
    assert!(saved.contains("access_key = AKIAEMULATOR") && saved.contains("path_style = true"), "{saved}");
    // La clave secreta va al llavero, nunca al fichero (en memoria sigue para usarla).
    assert!(!saved.contains("secreto") && !saved.contains("secret_key"), "{saved}");
    handle.update(&mut app, |e, _, _| {
        let emulator = e.s3_connections.iter().find(|c| c.name == "Emulador").unwrap();
        assert!(matches!(&emulator.credentials, crate::s3::connection::Credentials::Keys { secret_key, .. } if secret_key == "secreto"));
    }).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

    // Un fichero de una versión anterior, con la clave en claro: al cargarlo, la clave pasa al
    // llavero y desaparece del fichero.
    std::fs::write(&file, "[Antigua]\naccess_key = AKIAOLD\nsecret_key = viejo-secreto\n").unwrap();
    handle.update(&mut app, |e, _, cx| e.load_s3_connections(cx)).unwrap();
    app.run_until_parked();
    let migrated = std::fs::read_to_string(&file).unwrap();
    assert!(migrated.contains("access_key = AKIAOLD") && !migrated.contains("viejo-secreto"), "{migrated}");
    handle.update(&mut app, |e, _, _| {
        let old = e.s3_connections.iter().find(|c| c.name == "Antigua").unwrap();
        assert!(matches!(&old.credentials, crate::s3::connection::Credentials::Keys { secret_key, .. } if secret_key == "viejo-secreto"));
    }).unwrap();
    // Volver al estado de antes para lo que sigue.
    std::fs::write(&file, saved.as_str()).unwrap();
    handle.update(&mut app, |e, _, cx| e.load_s3_connections(cx)).unwrap();
    app.run_until_parked();

    // Editar y eliminar: vuelve a local.
    handle.update(&mut app, |e, _, cx| {
        e.edit_current_connection(cx);
        e.delete_connection(cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert_eq!(e.s3_connections.len(), 1);
        assert!(e.source.is_local());
    }).unwrap();
}

/// Escribe texto en el campo abierto, carácter a carácter, como el teclado.
fn type_text(app: &mut HeadlessAppContext, handle: gpui::WindowHandle<Explorer>, text: &str) {
    for ch in text.chars() {
        let ch = ch.to_string();
        let keystroke = Keystroke { modifiers: Default::default(), key: ch.clone(), key_char: Some(ch) };
        app.update_window(handle.into(), move |_, window, cx| {
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            )
        })
        .unwrap();
    }
}

fn cursor_name(app: &mut HeadlessAppContext, handle: gpui::WindowHandle<Explorer>) -> String {
    handle.update(app, |e, _, _| e.cursor_entry().unwrap().name.to_string_lossy().into_owned()).unwrap()
}

#[test]
fn history_find_new_file_duplicate_and_properties() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    std::fs::create_dir_all(root.join("docs/inner")).unwrap();
    std::fs::write(root.join("docs/inner/a.txt"), "12345").unwrap();
    for name in ["alpha.txt", "bread.txt", "readme.md"] {
        std::fs::write(root.join(name), name).unwrap();
    }
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, root.clone());
    handle.update(&mut app, |e, _, _| e.lang = crate::i18n::Lang::En).unwrap();
    // Orden: docs, alpha.txt, bread.txt, readme.md.
    assert_eq!(cursor_name(&mut app, handle), "docs");

    // Atrás y Adelante, con la fila de la que se salió seleccionada.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| assert_eq!(e.cwd, root.join("docs"))).unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "alt-left")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| assert_eq!(e.cwd, root)).unwrap();
    assert_eq!(cursor_name(&mut app, handle), "docs");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "alt-right")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert_eq!(e.cwd, root.join("docs"));
        assert!(!e.history.can_go_forward());
    })
    .unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "alt-left")).unwrap();
    app.run_until_parked();

    // Buscar: salta a la primera que empieza por lo escrito; ↓ a la siguiente; Esc vuelve.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-f")).unwrap();
    type_text(&mut app, handle, "rea");
    assert_eq!(cursor_name(&mut app, handle), "readme.md");
    screenshot(&mut app, handle, "find");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "down")).unwrap();
    assert_eq!(cursor_name(&mut app, handle), "bread.txt");
    type_text(&mut app, handle, "zz");
    handle.update(&mut app, |e, _, _| assert!(matches!(&e.modal, Modal::Find(f) if f.missing))).unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
    assert_eq!(cursor_name(&mut app, handle), "docs");
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::None))).unwrap();

    // Nuevo archivo: entra en modo renombrar; crear y nombrar se deshacen de una vez.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-alt-n")).unwrap();
    app.run_until_parked();
    assert!(root.join("New File").is_file());
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::Rename(_)))).unwrap();
    type_text(&mut app, handle, "notes");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    app.run_until_parked();
    assert!(root.join("notes").is_file() && !root.join("New File").exists());
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-z")).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!root.join("notes").exists());

    // Duplicar.
    handle.update(&mut app, |e, _, _| {
        e.selection.select_only(e.entries.iter().position(|entry| entry.name == "alpha.txt").unwrap());
    })
    .unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-shift-d")).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(root.join("alpha (copy).txt")).unwrap(), "alpha.txt");

    // Propiedades de una carpeta: el recorrido cuenta lo de dentro.
    handle.update(&mut app, |e, _, _| e.selection.select_only(0)).unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-i")).unwrap();
    let mut totals = None;
    for _ in 0..500 {
        app.run_until_parked();
        totals = handle
            .update(&mut app, |e, _, _| match &e.modal {
                Modal::Properties(p) => p.totals,
                _ => panic!("Ctrl+I abre Propiedades"),
            })
            .unwrap();
        if totals.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let totals = totals.expect("el recorrido termina");
    assert_eq!((totals.files, totals.folders, totals.bytes), (1, 1, 5));
    screenshot(&mut app, handle, "properties");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::None))).unwrap();

    // Menú de zona vacía: "Copiar ruta" copia la carpeta actual, no la fila con el cursor.
    handle
        .update(&mut app, |e, _, cx| {
            e.menu = Some(crate::app::Menu { pos: gpui::point(px(400.), px(500.)), on_item: false });
            crate::app::commands::run(e, crate::app::commands::find("file.copy_path"), cx);
            assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), root.to_str());
        })
        .unwrap();
}

#[test]
fn conflicts_redo_drop_and_search() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    let (src, dst) = (folder.path().join("src"), folder.path().join("dst"));
    std::fs::create_dir_all(src.join("deep/er")).unwrap();
    std::fs::create_dir(&dst).unwrap();
    std::fs::write(src.join("a.txt"), "new").unwrap();
    std::fs::write(src.join("deep/er/needle.md"), "").unwrap();
    std::fs::write(dst.join("a.txt"), "old").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, dst.clone());

    // Pegar sobre un nombre ocupado pregunta; Enter = mantener ambos.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.paste_paths(vec![src.join("a.txt")], dst.clone(), Op::Copy, cx);
        assert!(matches!(explorer.modal, Modal::Conflict(_)));
        assert!(explorer.jobs.busy.is_empty());
    }).unwrap();
    screenshot(&mut app, handle, "conflict");
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
        key(window, cx, "enter");
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(dst.join("a (2).txt")).unwrap(), "new");

    // Omitir no toca nada.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.paste_paths(vec![src.join("a.txt")], dst.clone(), Op::Copy, cx);
        explorer.resolve_conflict(crate::ops::Resolution::Skip, cx);
        assert!(explorer.jobs.busy.is_empty() && matches!(explorer.modal, Modal::None));
    }).unwrap();

    // Reemplazar manda lo viejo a la papelera; deshacer lo devuelve.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.paste_paths(vec![src.join("a.txt")], dst.clone(), Op::Copy, cx);
        explorer.resolve_conflict(crate::ops::Resolution::Replace, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "new");
    handle.update(&mut app, |explorer, _, cx| explorer.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");

    // Mover, deshacer y rehacer.
    std::fs::write(src.join("m.txt"), "m").unwrap();
    handle.update(&mut app, |explorer, _, cx| {
        explorer.paste_paths(vec![src.join("m.txt")], dst.clone(), Op::Move, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    handle.update(&mut app, |explorer, _, cx| explorer.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(src.join("m.txt").exists() && !dst.join("m.txt").exists());
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-shift-z")).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!src.join("m.txt").exists() && dst.join("m.txt").exists());
    handle.update(&mut app, |explorer, _, _| {
        assert!(explorer.jobs.redo.is_empty());
        assert!(!explorer.jobs.undo.is_empty());
    }).unwrap();

    // Soltar archivos de otra aplicación en la lista: mismo disco = mover.
    std::fs::write(src.join("dropped.txt"), "d").unwrap();
    handle.update(&mut app, |explorer, _, cx| {
        let paths = gpui::ExternalPaths(vec![src.join("dropped.txt")].into());
        explorer.drop_external(&paths, explorer.source.clone(), &gpui::Modifiers::default(), cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(dst.join("dropped.txt").exists() && !src.join("dropped.txt").exists());

    // Buscar en subcarpetas y saltar al resultado.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.navigate(src.clone(), None, cx);
    }).unwrap();
    app.run_until_parked();
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
        key(window, cx, "ctrl-shift-f");
    }).unwrap();
    // Escribe como lo haría el IME del sistema: "ne" en composición y después confirmado.
    handle.update(&mut app, |explorer, window, cx| {
        use gpui::EntityInputHandler;
        explorer.replace_and_mark_text_in_range(None, "ne", None, window, cx);
        assert_eq!(explorer.marked_text_range(window, cx), Some(0..2));
        explorer.replace_text_in_range(None, "need", window, cx);
        assert_eq!(explorer.marked_text_range(window, cx), None);
    }).unwrap();
    // La búsqueda espera 150 ms tras la última tecla (reloj simulado en los tests).
    app.advance_clock(std::time::Duration::from_millis(200));
    for _ in 0..300 {
        app.run_until_parked();
        let done = handle
            .update(&mut app, |explorer, _, _| matches!(&explorer.modal, Modal::Search(s) if !s.running && !s.hits.is_empty()))
            .unwrap();
        if done {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    handle.update(&mut app, |explorer, _, _| {
        let Modal::Search(search) = &explorer.modal else { panic!("Ctrl+Shift+F debe abrir la búsqueda") };
        assert_eq!(search.input.text, "need");
        assert!(!search.running, "la búsqueda no terminó");
        assert_eq!(search.hits.len(), 1);
    }).unwrap();
    screenshot(&mut app, handle, "search");
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
        key(window, cx, "enter");
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, _| {
        assert_eq!(explorer.cwd, src.join("deep/er"));
        assert_eq!(explorer.target_paths(), [src.join("deep/er/needle.md")]);
    }).unwrap();
}

#[test]
fn mouse_selects_text_in_fields_and_free_space_is_shown() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("foto de niño.jpg"), "").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, folder.path().to_path_buf());
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, _| {
        let (free, total) = explorer.free_space.expect("espacio libre tras listar");
        assert!(total > 0 && free <= total);
    }).unwrap();

    app.update_window(handle.into(), |_, window, cx| {
        key(window, cx, "f2");
        let _ = window.draw(cx);
    }).unwrap();
    let at = |app: &mut HeadlessAppContext, index: usize| {
        handle
            .update(app, |explorer, _, _| {
                let layout = explorer.field.as_ref().expect("el campo se maquetó");
                gpui::point(layout.x_for_index(index) + px(0.5), layout.bounds.center().y)
            })
            .unwrap()
    };
    let parts = |app: &mut HeadlessAppContext| {
        handle
            .update(app, |explorer, _, _| {
                let Modal::Rename(rename) = &explorer.modal else { panic!("debería estar renombrando") };
                let (a, b, c) = rename.input.parts();
                (a.to_owned(), b.to_owned(), c.to_owned())
            })
            .unwrap()
    };
    // Clic y arrastrar.
    let (from, to) = (at(&mut app, 2), at(&mut app, 7));
    handle.update(&mut app, |explorer, _, cx| {
        explorer.field_mouse_down(from, 1, false, cx);
        explorer.field_mouse_drag(to, cx);
        explorer.field_drag = None;
    }).unwrap();
    assert_eq!(parts(&mut app), ("fo".into(), "to de".into(), " niño.jpg".into()));
    // Shift+clic amplía desde el mismo ancla.
    let further = at(&mut app, "foto de niño".len());
    handle.update(&mut app, |explorer, _, cx| explorer.field_mouse_down(further, 1, true, cx)).unwrap();
    assert_eq!(parts(&mut app), ("fo".into(), "to de niño".into(), ".jpg".into()));
    // Doble clic: la palabra; triple: todo.
    let word = at(&mut app, 9);
    handle.update(&mut app, |explorer, _, cx| explorer.field_mouse_down(word, 2, false, cx)).unwrap();
    assert_eq!(parts(&mut app), ("foto de ".into(), "niño".into(), ".jpg".into()));
    handle.update(&mut app, |explorer, _, cx| explorer.field_mouse_down(word, 3, false, cx)).unwrap();
    assert_eq!(parts(&mut app).1, "foto de niño.jpg");
    // El IME coloca sus candidatos bajo el texto, no en la esquina del campo.
    handle.update(&mut app, |explorer, window, cx| {
        use gpui::EntityInputHandler;
        let layout_left = explorer.field.as_ref().unwrap().bounds.left();
        let bounds = explorer.bounds_for_range(5..7, gpui::Bounds::default(), window, cx).unwrap();
        assert!(bounds.left() > layout_left);
        assert_eq!(explorer.character_index_for_point(at_point(bounds.left()), window, cx), Some(5));
    }).unwrap();
    screenshot(&mut app, handle, "rename-selection");
}

fn at_point(x: gpui::Pixels) -> gpui::Point<gpui::Pixels> {
    gpui::point(x + px(0.5), px(0.))
}

#[test]
fn compress_extract_and_undo_from_the_app() {
    let _config = crate::config::test_lock();
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().to_path_buf();
    std::fs::create_dir(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs/a.txt"), "a").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, dir.clone());
    app.run_until_parked();

    // Comprimir la carpeta seleccionada desde el registro de comandos.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.selection.cursor = explorer.entries.iter().position(|e| e.name == "docs").unwrap();
        crate::app::commands::run(explorer, crate::app::commands::find("file.compress"), cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(dir.join("docs.zip").exists());
    handle.update(&mut app, |explorer, _, _| {
        assert_eq!(explorer.target_paths(), [dir.join("docs.zip")], "el zip queda seleccionado");
    }).unwrap();

    // Extraer: "docs" está ocupado, así que sale "docs (2)".
    handle.update(&mut app, |explorer, _, cx| {
        let extract = crate::app::commands::find("file.extract");
        assert!((extract.when)(explorer));
        crate::app::commands::run(explorer, extract, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(dir.join("docs (2)/a.txt")).unwrap(), "a");

    // Deshacer extraer y comprimir; rehacer vuelve a traer el zip de la papelera.
    handle.update(&mut app, |explorer, _, cx| explorer.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!dir.join("docs (2)").exists());
    handle.update(&mut app, |explorer, _, cx| explorer.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!dir.join("docs.zip").exists());
    handle.update(&mut app, |explorer, _, cx| explorer.redo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(dir.join("docs.zip").exists());
}

#[test]
fn servers_browse_upload_and_prompts() {
    use crate::remote::{Prompt, fake};
    let _config = crate::config::test_lock();
    let local = tempfile::tempdir().unwrap();
    std::fs::write(local.path().join("subir.txt"), "s").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, local.path().to_path_buf());
    // Después de arrancar: al cargar sus servidores la app sustituye la lista.
    app.run_until_parked();
    let tree = fake::server("ui-srv");
    fake::mkdir(&tree, "/home/fotos");
    fake::write(&tree, "/home/leeme.txt", b"hola");
    let wait_for = |app: &mut HeadlessAppContext, done: &dyn Fn(&Explorer) -> bool| {
        for _ in 0..300 {
            app.run_until_parked();
            if handle.update(app, |explorer, _, _| done(explorer)).unwrap() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no llegó a tiempo");
    };

    // Abrir el servidor desde la barra lateral: entra en su carpeta inicial.
    handle.update(&mut app, |explorer, _, cx| {
        explorer.servers = vec![crate::remote::find_connection("ui-srv").unwrap()];
        explorer.open_server("ui-srv".into(), cx);
    }).unwrap();
    wait_for(&mut app, &|e| !e.loading && e.entries.len() == 2 && matches!(&e.source, crate::backend::Location::Remote(_)));
    handle.update(&mut app, |explorer, _, _| {
        let crate::backend::Location::Remote(location) = &explorer.source else { unreachable!() };
        assert_eq!(location.path, "/home");
        assert!(explorer.entries[0].kind.is_dir(), "carpetas primero");
        assert!(explorer.caps().write && !explorer.caps().trash);
    }).unwrap();
    screenshot(&mut app, handle, "server-browse");

    // Pegar un fichero local en el servidor, y deshacerlo.
    handle.update(&mut app, |explorer, _, cx| {
        let dest = explorer.source.clone();
        explorer.paste_items(vec![crate::backend::Item::Local(local.path().join("subir.txt"))], dest, Op::Copy, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(fake::read(&tree, "/home/subir.txt").unwrap(), b"s");
    handle.update(&mut app, |explorer, _, _| {
        assert!(explorer.entries.iter().any(|e| e.name == "subir.txt"), "el listado se refresca");
    }).unwrap();
    handle.update(&mut app, |explorer, _, cx| explorer.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(!fake::exists(&tree, "/home/subir.txt"));

    // Servidor desconocido: se pregunta la huella; Esc cierra sin fiarse.
    handle.update(&mut app, |explorer, _, cx| {
        let prompt = Prompt::UnknownHost {
            connection: "ui-srv".into(),
            host: "nas.local".into(),
            port: 22,
            fingerprint: "SHA256:abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG".into(),
            key: String::new(),
        };
        explorer.remote_error(&prompt.into(), crate::app::servers_retry_reload(), cx);
        assert!(matches!(explorer.modal, Modal::HostKey(_)));
    }).unwrap();
    screenshot(&mut app, handle, "server-hostkey");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "escape")).unwrap();
    handle.update(&mut app, |explorer, _, _| assert!(matches!(explorer.modal, Modal::None))).unwrap();

    // Contraseña: si el llavero no la tiene, se pide; al confirmarla se usa y se repite.
    handle.update(&mut app, |explorer, _, cx| {
        let prompt = Prompt::Password { connection: "ui-srv".into(), retry: false };
        explorer.remote_error(&prompt.into(), crate::app::servers_retry_reload(), cx);
    }).unwrap();
    wait_for(&mut app, &|e| matches!(e.modal, Modal::ServerPassword(_)));
    handle.update(&mut app, |explorer, window, cx| {
        use gpui::EntityInputHandler;
        explorer.replace_text_in_range(None, "secreto", window, cx);
    }).unwrap();
    screenshot(&mut app, handle, "server-password");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    handle.update(&mut app, |explorer, _, _| assert!(matches!(explorer.modal, Modal::None))).unwrap();
    assert!(crate::remote::has_secret("ui-srv"));
    crate::remote::set_secret("ui-srv", None);

    // Formulario de un servidor nuevo.
    handle.update(&mut app, |explorer, _, cx| explorer.add_server(cx)).unwrap();
    screenshot(&mut app, handle, "server-form");
}

#[test]
fn preferences_survive_a_restart() {
    let _config = crate::config::test_lock();
    let config = tempfile::tempdir().unwrap();
    crate::config::set_test_dir(Some(config.path().to_path_buf()));
    let folder = tempfile::tempdir().unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let first = open(&mut app, folder.path().to_path_buf());
    first.update(&mut app, |explorer, _, _| {
        assert!(!explorer.show_hidden && explorer.sort_column == SortColumn::Name, "sin fichero: por defecto");
    }).unwrap();
    first.update(&mut app, |explorer, _, cx| {
        explorer.toggle_hidden(cx);
        explorer.change_sort(SortColumn::Size, cx);
        explorer.change_sort(SortColumn::Size, cx); // segunda vez: descendente
        explorer.cycle_theme(cx); // Auto → Claro
        explorer.cycle_lang(cx);
    }).unwrap();
    let file = config.path().join(crate::prefs::FILE_NAME);
    for _ in 0..300 {
        app.run_until_parked();
        let saved = crate::prefs::Prefs::parse(&std::fs::read_to_string(&file).unwrap_or_default());
        if saved.lang.is_some() && saved.show_hidden == Some(true) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let saved = crate::prefs::Prefs::parse(&std::fs::read_to_string(&file).unwrap());
    assert_eq!(saved.show_hidden, Some(true));
    assert_eq!((saved.sort, saved.descending), (Some(SortColumn::Size), Some(true)));
    assert_eq!(saved.theme, Some(Mode::Light));

    // Una ventana nueva arranca como se dejó.
    let second = open(&mut app, folder.path().to_path_buf());
    second.update(&mut app, |explorer, _, _| {
        assert!(explorer.show_hidden);
        assert_eq!((explorer.sort_column, explorer.sort_descending), (SortColumn::Size, true));
        assert_eq!(explorer.mode, Mode::Light);
        assert_eq!(Some(explorer.lang), saved.lang);
    }).unwrap();
    crate::config::set_test_dir(None);
}

#[test]
fn navigation_stays_in_the_home_folder() {
    use crate::app::jobs::Notice;
    let _config = crate::config::test_lock();
    let config = tempfile::tempdir().unwrap();
    crate::config::set_test_dir(Some(config.path().to_path_buf()));
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, outside) = (root.join("home"), root.join("fuera"));
    std::fs::create_dir_all(home.join("docs")).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, home.join("fuga")).unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, home.join("docs"));
    let outside_home = |explorer: &Explorer| matches!(explorer.jobs.notice, Some(Notice::Info(text)) if text == explorer.lang.t().outside_home);
    handle.update(&mut app, |explorer, _, cx| {
        assert!(explorer.scope.is_none(), "en los tests, sin preferencia no hay límite");
        explorer.home = Some(home.clone());
        explorer.scope = Some(crate::scope::Scope::new(vec![home.clone()]));
        explorer.navigate(outside.clone(), None, cx);
        assert_eq!(explorer.cwd, home.join("docs"), "una ruta fuera no se abre");
        assert!(outside_home(explorer));
        explorer.navigate(home.join("docs/../../fuera"), None, cx);
        assert_eq!(explorer.cwd, home.join("docs"), "`..` tampoco sirve para salir");
        explorer.go_up(cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, cx| {
        assert_eq!(explorer.cwd, home);
        assert_eq!(explorer.crumbs().len(), 1, "las migas empiezan en la carpeta personal");
        explorer.go_up(cx);
        assert_eq!(explorer.cwd, home, "subir se para en el límite");
        explorer.navigate(home.join("fuga"), None, cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, cx| {
        assert_eq!(explorer.error.as_deref(), Some(explorer.lang.t().outside_home), "un enlace que sale no se lista");
        assert!(explorer.entries.is_empty());
        // Desde la paleta: sin límite se puede salir, y queda guardado.
        explorer.toggle_home_only(cx);
        assert!(explorer.scope.is_none());
        assert_eq!(explorer.prefs.home_only, Some(false));
        explorer.navigate(outside.clone(), None, cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |explorer, _, _| {
        assert_eq!(explorer.cwd, outside);
        assert!(explorer.error.is_none());
    }).unwrap();

    // Con el límite guardado, arrancar fuera abre la carpeta personal (la de verdad: `HOME`).
    std::fs::write(config.path().join(crate::prefs::FILE_NAME), "home_only = true\n").unwrap();
    let started_outside = open(&mut app, outside.clone());
    started_outside.update(&mut app, |explorer, _, _| {
        assert!(explorer.scope.is_some());
        assert_eq!(Some(&explorer.cwd), explorer.home.as_ref());
        assert!(outside_home(explorer));
    }).unwrap();
    crate::config::set_test_dir(None);
}

#[test]
fn settings_dialog_changes_and_saves_preferences() {
    use crate::app::settings::Row;
    let _config = crate::config::test_lock();
    let config = tempfile::tempdir().unwrap();
    crate::config::set_test_dir(Some(config.path().to_path_buf()));
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join(".oculto"), "x").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, folder.path().to_path_buf());
    let press = |app: &mut HeadlessAppContext, keys: &[&'static str]| {
        for k in keys {
            app.update_window(handle.into(), |_, window, cx| key(window, cx, k)).unwrap();
        }
        app.run_until_parked();
    };
    press(&mut app, &["ctrl-,"]);
    screenshot(&mut app, handle, "settings");
    handle.update(&mut app, |explorer, _, _| {
        let Modal::Settings(settings) = &explorer.modal else { panic!("Ctrl+, abre los ajustes") };
        assert_eq!(settings.focused(), Row::Theme);
        assert_eq!(explorer.mode, Mode::System);
    }).unwrap();
    // Tema: → pasa a Claro. Idioma: → del sistema a Español. Vista: → iconos.
    press(&mut app, &["right", "down", "right", "down", "right"]);
    // Ocultos: Espacio. Orden: → Tamaño. Descendente: Espacio. Límite: → lo enciende.
    press(&mut app, &["down", "space", "down", "right", "down", "space", "down", "right"]);
    handle.update(&mut app, |explorer, _, _| {
        assert_eq!(explorer.mode, Mode::Light);
        assert_eq!(explorer.prefs.lang, Some(crate::i18n::Lang::Es));
        assert!(explorer.grid);
        assert!(explorer.show_hidden);
        assert_eq!((explorer.sort_column, explorer.sort_descending), (SortColumn::Size, true));
        assert!(explorer.scope.is_some());
    }).unwrap();
    // Idioma de vuelta al del sistema: ya no queda guardado.
    handle.update(&mut app, |explorer, _, cx| explorer.set_settings_choice(Row::Lang, 0, cx)).unwrap();
    let file = config.path().join(crate::prefs::FILE_NAME);
    let mut saved = crate::prefs::Prefs::default();
    for _ in 0..300 {
        app.run_until_parked();
        saved = crate::prefs::Prefs::parse(&std::fs::read_to_string(&file).unwrap_or_default());
        if saved.home_only == Some(true) && saved.lang.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(saved.theme, Some(Mode::Light));
    assert_eq!(saved.lang, None);
    assert_eq!((saved.grid, saved.show_hidden), (Some(true), Some(true)));
    assert_eq!((saved.sort, saved.descending), (Some(SortColumn::Size), Some(true)));
    assert_eq!(saved.home_only, Some(true));
    press(&mut app, &["escape"]);
    handle.update(&mut app, |explorer, _, _| assert!(matches!(explorer.modal, Modal::None))).unwrap();
    crate::config::set_test_dir(None);
}

#[test]
fn tabs_split_panes_and_concurrent_jobs() {
    let _config = crate::config::test_lock();
    let root = tempfile::tempdir().unwrap();
    let (a, b) = (root.path().join("a"), root.path().join("b"));
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::create_dir(&b).unwrap();
    std::fs::write(a.join("one.txt"), "1").unwrap();
    std::fs::write(a.join("two.txt"), "2").unwrap();
    std::fs::write(b.join("in-b.txt"), "b").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, a.clone());
    let names = |app: &mut HeadlessAppContext| {
        handle
            .update(app, |e, _, _| e.entries.iter().map(|e| e.name.to_string_lossy().into_owned()).collect::<Vec<_>>())
            .unwrap()
    };

    // Ctrl+T: pestaña nueva en el mismo sitio; navegar en ella no toca la otra.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-t")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, cx| {
        assert_eq!((e.tab_count(), e.active_tab), (2, 1));
        e.navigate(b.clone(), None, cx);
    }).unwrap();
    app.run_until_parked();
    assert_eq!(names(&mut app), ["in-b.txt"]);
    handle.update(&mut app, |e, _, _| assert_eq!(e.tab_labels(), ["a", "b"])).unwrap();
    screenshot(&mut app, handle, "tabs");
    // Ctrl+Tab vuelve a la primera con su listado.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-tab")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| assert_eq!((e.active_tab, e.cwd.clone()), (0, a.clone()))).unwrap();
    assert!(names(&mut app).contains(&"one.txt".to_owned()));
    // Cerrar la activa deja la otra.
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "ctrl-w")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| assert_eq!((e.tab_count(), e.cwd.clone()), (1, b.clone()))).unwrap();

    // F3: dos paneles. Tab pasa el teclado al otro.
    handle.update(&mut app, |e, _, cx| e.navigate(a.clone(), None, cx)).unwrap();
    app.run_until_parked();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "f3")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, cx| {
        assert!(e.other.is_some());
        e.focus_other_pane(cx);
        e.navigate(b.clone(), None, cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| {
        assert!(!e.active_left, "el teclado está en el panel derecho");
        assert_eq!(e.other.as_ref().unwrap().source, crate::backend::Location::Local(a.clone()));
    }).unwrap();
    screenshot(&mut app, handle, "split");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "tab")).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, _| assert_eq!(e.cwd, a)).unwrap();

    // Copiar al otro panel (Mayús+F5) y, a la vez, otra operación.
    handle.update(&mut app, |e, _, cx| {
        e.selection.cursor = e.entries.iter().position(|x| x.name == "one.txt").unwrap();
        e.paste_into_other_pane(Op::Copy, cx);
        assert_eq!(e.jobs.busy.len(), 1);
        e.selection.cursor = e.entries.iter().position(|x| x.name == "two.txt").unwrap();
        e.duplicate(cx);
        assert_eq!(e.jobs.busy.len(), 2, "dos operaciones a la vez");
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(b.join("one.txt")).unwrap(), "1");
    assert!(std::fs::read_dir(&a).unwrap().count() >= 4, "el duplicado también se hizo");
    // El otro panel se refrescó solo.
    for _ in 0..100 {
        app.run_until_parked();
        let seen = handle
            .update(&mut app, |e, _, _| e.other.as_ref().unwrap().entries.iter().any(|x| x.name == "one.txt"))
            .unwrap();
        if seen {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    handle.update(&mut app, |e, _, _| {
        assert!(e.other.as_ref().unwrap().entries.iter().any(|x| x.name == "one.txt"), "el panel de destino se refresca");
    }).unwrap();
}

#[test]
fn quick_look_grid_view_thumbnails_and_tar_extraction() {
    let _config = crate::config::test_lock();
    let config = tempfile::tempdir().unwrap();
    crate::config::set_test_dir(Some(config.path().to_path_buf()));
    let dir = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(300, 200, image::Rgb([20, 120, 220])).save(dir.path().join("foto.png")).unwrap();
    std::fs::write(dir.path().join("leeme.txt"), "primera línea\nsegunda").unwrap();
    // Un .tar.gz con una carpeta dentro.
    {
        let file = std::fs::File::create(dir.path().join("datos.tar.gz")).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "datos/x.txt", &b"xyz"[..]).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, dir.path().to_path_buf());
    app.run_until_parked();
    let select = |app: &mut HeadlessAppContext, name: &'static str| {
        handle
            .update(app, |e, _, _| e.selection.select_only(e.entries.iter().position(|x| x.name == name).unwrap()))
            .unwrap();
    };

    // Espacio: vista previa de texto; ↓ pasa a la siguiente entrada; Espacio cierra.
    select(&mut app, "leeme.txt");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "space")).unwrap();
    for _ in 0..200 {
        app.run_until_parked();
        let ready = handle
            .update(&mut app, |e, _, _| matches!(&e.modal, Modal::Preview(p) if matches!(p.content, crate::app::preview::PreviewContent::Text(_))))
            .unwrap();
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    handle.update(&mut app, |e, _, _| {
        let Modal::Preview(preview) = &e.modal else { panic!("vista previa abierta") };
        assert!(matches!(&preview.content, crate::app::preview::PreviewContent::Text(t) if t.starts_with("primera")));
    }).unwrap();
    screenshot(&mut app, handle, "preview-text");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "space")).unwrap();
    handle.update(&mut app, |e, _, _| assert!(matches!(e.modal, Modal::None))).unwrap();

    // Ctrl+2: vista de iconos; la miniatura se hace en segundo plano.
    app.update_window(handle.into(), |_, window, cx| {
        key(window, cx, "ctrl-2");
        let _ = window.draw(cx);
    }).unwrap();
    let picture = dir.path().join("foto.png");
    for _ in 0..300 {
        app.run_until_parked();
        app.update_window(handle.into(), |_, window, cx| {
            let _ = window.draw(cx);
        })
        .unwrap();
        let ready = handle
            .update(&mut app, |e, _, _| matches!(e.thumbs.map.get(&picture), Some(crate::app::preview::Thumb::Ready(_))))
            .unwrap();
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    handle.update(&mut app, |e, _, _| {
        assert!(e.grid);
        assert!(matches!(e.thumbs.map.get(&picture), Some(crate::app::preview::Thumb::Ready(_))), "miniatura hecha");
        assert!(e.grid_cols.get() >= 2);
    }).unwrap();
    screenshot(&mut app, handle, "grid");
    // En la cuadrícula ↓ salta una fila entera.
    handle.update(&mut app, |e, _, cx| {
        e.selection.select_only(0);
        let cols = e.grid_cols.get();
        e.move_cursor(e.vertical_step(), false, cx);
        assert_eq!(e.selection.cursor, cols.min(e.entries.len() - 1));
    }).unwrap();

    // Extraer el .tar.gz desde la app.
    select(&mut app, "datos.tar.gz");
    handle.update(&mut app, |e, _, cx| {
        let extract = crate::app::commands::find("file.extract");
        assert!((extract.when)(e), "un .tar.gz se puede extraer");
        crate::app::commands::run(e, extract, cx);
    }).unwrap();
    wait_for_jobs(&mut app, handle);
    assert_eq!(std::fs::read_to_string(dir.path().join("datos/x.txt")).unwrap(), "xyz");
    crate::config::set_test_dir(None);
}

#[test]
fn batch_rename_with_undo_and_permission_toggles() {
    use std::os::unix::fs::PermissionsExt;
    let _config = crate::config::test_lock();
    let dir = tempfile::tempdir().unwrap();
    for name in ["IMG_1.jpg", "IMG_2.jpg", "otro.txt"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    let handle = open(&mut app, dir.path().to_path_buf());
    app.run_until_parked();

    // Dos seleccionados + F2: renombrar en lote.
    handle.update(&mut app, |e, _, cx| {
        let a = e.entries.iter().position(|x| x.name == "IMG_1.jpg").unwrap();
        let b = e.entries.iter().position(|x| x.name == "IMG_2.jpg").unwrap();
        e.selection.select_only(a);
        e.selection.toggle(b, &e.entries);
        cx.notify();
    }).unwrap();
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "f2")).unwrap();
    handle.update(&mut app, |e, _, _| {
        let Modal::BatchRename(batch) = &mut e.modal else { panic!("F2 con varios abre el renombrado en lote") };
        batch.set_mode(crate::app::batch::Mode::Template);
    }).unwrap();
    screenshot(&mut app, handle, "batch-rename");
    app.update_window(handle.into(), |_, window, cx| key(window, cx, "enter")).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(dir.path().join("File 1.jpg").exists() || dir.path().join("Archivo 1.jpg").exists());
    assert!(!dir.path().join("IMG_1.jpg").exists());
    // Un solo deshacer los devuelve todos.
    handle.update(&mut app, |e, _, cx| e.undo_last(cx)).unwrap();
    wait_for_jobs(&mut app, handle);
    assert!(dir.path().join("IMG_1.jpg").exists() && dir.path().join("IMG_2.jpg").exists());

    // Propiedades: quitar la escritura al grupo y dar ejecución al propietario.
    let file = dir.path().join("otro.txt");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o664)).unwrap();
    handle.update(&mut app, |e, _, cx| {
        e.selection.select_only(e.entries.iter().position(|x| x.name == "otro.txt").unwrap());
        e.show_properties(cx);
    }).unwrap();
    app.run_until_parked();
    handle.update(&mut app, |e, _, cx| {
        e.toggle_permission(0o020, cx);
        e.toggle_permission(0o100, cx);
    }).unwrap();
    screenshot(&mut app, handle, "permissions");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o744);
}
