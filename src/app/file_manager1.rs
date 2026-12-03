//! `org.freedesktop.FileManager1` por D-Bus (Linux): lo que usan Firefox, Chromium y muchos
//! otros para "Mostrar en la carpeta". Cada petición abre una ventana de fex.
//!
//! Solo se ocupa el nombre si está libre: si ya hay otro explorador (Nautilus, Dolphin…)
//! sirviéndolo, no se le quita. Funciona mientras fex esté abierto.

use futures::{StreamExt, channel::mpsc};
use gpui::{App, AppContext};

use crate::integration::{Target, group_items, uri_to_path};

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";

struct Service {
    requests: mpsc::UnboundedSender<Vec<Target>>,
}

/// Ventanas como mucho por petición: cualquier programa de la sesión (también una app en
/// Flatpak con permiso para este nombre) puede llamar, y no debe poder inundar el escritorio.
const MAX_WINDOWS: usize = 8;

fn send(requests: &mpsc::UnboundedSender<Vec<Target>>, mut targets: Vec<Target>) {
    targets.truncate(MAX_WINDOWS);
    let _ = requests.unbounded_send(targets);
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl Service {
    async fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        let targets = uris.iter().filter_map(|uri| uri_to_path(uri)).map(Target::Folder).collect();
        send(&self.requests, targets);
    }

    async fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        send(&self.requests, group_items(&uris));
    }

    /// Las propiedades se ven desde la ventana: basta con mostrar el elemento.
    async fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        send(&self.requests, group_items(&uris));
    }
}

/// Conecta (al bus de sesión o a `address`), publica el objeto y pide el nombre sin quitárselo
/// a nadie: `DoNotQueue` y sin `ReplaceExisting`.
async fn start(
    address: Option<&str>,
    requests: mpsc::UnboundedSender<Vec<Target>>,
) -> zbus::Result<(zbus::Connection, zbus::fdo::RequestNameReply)> {
    let builder = match address {
        Some(address) => zbus::connection::Builder::address(address)?,
        None => zbus::connection::Builder::session()?,
    };
    let connection = builder.serve_at(PATH, Service { requests })?.build().await?;
    // zbus convierte la respuesta "Exists" en el error NameTaken: es el caso normal, no un fallo.
    let reply = match connection.request_name_with_flags(NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into()).await {
        Err(zbus::Error::NameTaken) => zbus::fdo::RequestNameReply::Exists,
        other => other?,
    };
    Ok((connection, reply))
}

/// Empieza a servir el nombre en el bus de sesión. Sin bus, o con el nombre ocupado, no hace nada.
pub fn serve(cx: &mut App) {
    let (requests, mut incoming) = mpsc::unbounded::<Vec<Target>>();
    cx.background_spawn(async move {
        match start(None, requests).await {
            Ok((connection, zbus::fdo::RequestNameReply::PrimaryOwner)) => {
                eprintln!("[fex] sirviendo {NAME}");
                // Mantener la conexión viva mientras dure la app.
                let _keep = connection;
                std::future::pending::<()>().await;
            }
            Ok(_) => eprintln!("[fex] {NAME} ya lo sirve otro explorador"),
            Err(error) => eprintln!("[fex] sin D-Bus para {NAME}: {error}"),
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(targets) = incoming.next().await {
            cx.update(|cx| {
                for target in targets {
                    super::tabs::open_target(cx, target);
                }
            });
        }
    })
    .detach();
}

/// Contra un `dbus-daemon` propio del test (no toca el bus de sesión del usuario).
#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};

    use super::*;

    /// Cierra el `dbus-daemon` del test pase lo que pase (también si el test falla).
    struct Daemon(std::process::Child);

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Espera el siguiente mensaje, como mucho 5 s (si no, el test falla en vez de colgarse).
    fn next_within(incoming: &mut mpsc::UnboundedReceiver<Vec<Target>>) -> Vec<Target> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(targets) = incoming.try_recv() {
                return targets;
            }
            assert!(std::time::Instant::now() < deadline, "sin respuesta por D-Bus");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn serves_show_items_and_never_steals_the_name() {
        let Ok(child) = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            eprintln!("sin dbus-daemon: se omite");
            return;
        };
        let mut daemon = Daemon(child);
        let mut address = String::new();
        BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        let (requests, mut incoming) = mpsc::unbounded();
        let (_service, reply) = futures::executor::block_on(start(Some(&address), requests)).unwrap();
        assert_eq!(reply, zbus::fdo::RequestNameReply::PrimaryOwner);

        // Lo que hace Firefox con "Mostrar en la carpeta".
        let client = futures::executor::block_on(zbus::connection::Builder::address(address.as_str()).unwrap().build()).unwrap();
        let uris = vec!["file:///tmp/a/x%20y.txt".to_owned(), "file:///tmp/a/z".to_owned()];
        futures::executor::block_on(client.call_method(Some(NAME), PATH, Some(NAME), "ShowItems", &(uris, ""))).unwrap();
        assert_eq!(next_within(&mut incoming), [Target::Item { dir: "/tmp/a".into(), name: "x y.txt".into() }]);
        let folders = vec!["file:///tmp".to_owned()];
        futures::executor::block_on(client.call_method(Some(NAME), PATH, Some(NAME), "ShowFolders", &(folders, ""))).unwrap();
        assert_eq!(next_within(&mut incoming), [Target::Folder("/tmp".into())]);

        // Otro fex (u otro explorador) no le quita el nombre al primero.
        let (second, _rx) = mpsc::unbounded();
        let (_other, reply) = futures::executor::block_on(start(Some(&address), second)).unwrap();
        assert_ne!(reply, zbus::fdo::RequestNameReply::PrimaryOwner);
    }
}
