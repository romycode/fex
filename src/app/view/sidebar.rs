use std::path::{Path, PathBuf};

use gpui::{ClickEvent, Context, Div, ExternalPaths, FontWeight, Role, SharedString, Stateful, div, prelude::*, px};

use super::{Explorer, SIDEBAR_W, heading, icon_button};
use crate::{
    app::{commands, dnd::DraggedItems},
    backend::Location,
    icons::Icon,
    theme::Theme,
};

impl Explorer {
    pub(super) fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.lang.t();
        let places = &self.places;
        let pins = places.pins.as_deref().unwrap_or_default();
        // La entrada activa es la más específica que contiene el directorio actual.
        let current = places
            .fixed
            .iter()
            .map(|place| ("place", &place.path))
            .chain(places.disks.iter().map(|path| ("disk", path)))
            .chain(pins.iter().map(|path| ("pin", path)))
            .filter(|(_, path)| self.cwd.starts_with(path) && (path.as_path() != Path::new("/") || &self.cwd == *path))
            .max_by_key(|(_, path)| path.as_os_str().len());

        let (highlight, text) = (t.selection, t.text);
        let row = |section, i, path: &PathBuf, label: SharedString, icon: Icon, cx: &mut Context<Self>| {
            let active = self.source.is_local() && current == Some((section, path));
            let target = path.clone();
            div()
                .id(SharedString::from(format!("{section}-{i}")))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_description(path.display().to_string())
                .h(px(34.))
                .flex_1()
                .min_w_0()
                .px_2()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded_lg()
                .cursor_pointer()
                .text_color(if active { t.text } else { t.muted })
                .when(active, |d| d.bg(t.selection).font_weight(FontWeight::MEDIUM))
                .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.navigate(target.clone(), None, cx);
                }))
                // Soltar archivos en un lugar, una carpeta fijada o un disco.
                .drag_over::<DraggedItems>({
                    let dest = Location::Local(path.clone());
                    move |style, value, _, _| {
                        if value.can_drop_into(&dest) { style.bg(highlight).text_color(text) } else { style }
                    }
                })
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(highlight).text_color(text))
                .on_drop(cx.listener({
                    let dest = Location::Local(path.clone());
                    move |this, value: &DraggedItems, window, cx| this.drop_items(value, dest.clone(), &window.modifiers(), cx)
                }))
                .on_drop(cx.listener({
                    let dest = Location::Local(path.clone());
                    move |this, paths: &ExternalPaths, window, cx| {
                        this.drop_external(paths, dest.clone(), &window.modifiers(), cx)
                    }
                }))
                .child(icon.el(15.).text_color(if active { t.accent } else { t.faint }))
                .child(div().min_w_0().truncate().child(label))
        };
        let path_label = |path: &Path| -> SharedString {
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned().into()
        };
        let empty = |label| div().px_2().py_1().text_xs().text_color(t.faint).child(label);

        let fixed = places
            .fixed
            .iter()
            .enumerate()
            .map(|(i, place)| row("place", i, &place.path, place.id.label(s).into(), place.icon, cx))
            .collect::<Vec<_>>();
        let trash_row = div()
            .id("trash")
            .role(Role::Button)
            .aria_label(s.show_trash)
            .h(px(34.))
            .px_2()
            .flex()
            .items_center()
            .gap_2p5()
            .rounded_lg()
            .cursor_pointer()
            .text_color(t.muted)
            .hover(|d| d.bg(t.hover))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_trash(cx)))
            .child(Icon::Trash.el(15.).text_color(t.faint))
            .child(div().min_w_0().truncate().child(s.trash_label));
        let pinned = pins
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let link = row("pin", i, path, path_label(path), Icon::Folder, cx);
                let target = path.clone();
                let remove = icon_button(SharedString::from(format!("unpin-{i}")), Icon::Close, s.unpin_folder, "", false, *t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_pinned(target.clone(), false, cx)));
                div().id(SharedString::from(format!("pin-row-{i}"))).flex().items_center().gap_0p5().child(link).child(remove)
            })
            .collect::<Vec<_>>();
        let disks = places
            .disks
            .iter()
            .filter(|path| self.allows(path))
            .enumerate()
            .map(|(i, path)| {
                let link = row("disk", i, path, path_label(path), Icon::System, cx);
                let target = path.clone();
                let busy = self.places.ejecting.as_ref() == Some(path);
                let eject = self.places.ejectable.contains(path).then(|| {
                    icon_button(SharedString::from(format!("eject-{i}")), Icon::Eject, s.eject_disk, "", busy, *t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.eject_disk(target.clone(), cx)))
                });
                div().id(SharedString::from(format!("disk-row-{i}"))).flex().items_center().gap_0p5().child(link).children(eject)
            })
            .collect::<Vec<_>>();

        let pin = commands::find("places.pin");
        let pin_button = (pin.when)(self).then(|| {
            let pinned = self.is_pinned();
            icon_button(
                "pin-current",
                Icon::Pin,
                if pinned { s.unpin_folder } else { s.pin_folder },
                self.shortcut(pin),
                pinned,
                *t,
            )
            .aria_toggled(if pinned { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, pin, cx)))
        });

        // Conexiones S3: clic para explorar, lápiz para editar, "+" para añadir.
        let browsing = match &self.source {
            Location::S3(location) => Some(location.connection()),
            Location::Local(_) | Location::Remote(_) => None,
        };
        let connections = self
            .s3_connections
            .iter()
            .enumerate()
            .map(|(i, connection)| {
                let active = browsing == Some(connection.name.as_str());
                let open = connection.name.clone();
                let edit = connection.name.clone();
                let link = div()
                    .id(SharedString::from(format!("s3-{i}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(connection.name.clone()))
                    .aria_description(connection.summary())
                    .h(px(34.))
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .rounded_lg()
                    .cursor_pointer()
                    .text_color(if active { t.text } else { t.muted })
                    .when(active, |d| d.bg(t.selection).font_weight(FontWeight::MEDIUM))
                    .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_connection(open.clone(), cx)))
                    .child(Icon::Globe.el(15.).text_color(if active { t.accent } else { t.faint }))
                    .child(div().min_w_0().truncate().child(SharedString::from(connection.name.clone())));
                let edit_button =
                    icon_button(SharedString::from(format!("s3-edit-{i}")), Icon::Pencil, s.s3_edit, "", false, *t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.edit_connection(&edit, cx)));
                div().id(SharedString::from(format!("s3-row-{i}"))).flex().items_center().gap_0p5().child(link).child(edit_button)
            })
            .collect::<Vec<_>>();
        // Servidores SFTP/FTP: clic para conectar, lápiz para editar, "+" para añadir.
        let browsing_server = match &self.source {
            Location::Remote(location) => Some(location.connection.as_str()),
            _ => None,
        };
        let servers = self
            .servers
            .iter()
            .enumerate()
            .map(|(i, server)| {
                let active = browsing_server == Some(server.name.as_str());
                let busy = self.connecting.as_deref() == Some(server.name.as_str());
                let open = server.name.clone();
                let edit = server.name.clone();
                let link = div()
                    .id(SharedString::from(format!("server-{i}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(server.name.clone()))
                    .aria_description(server.summary())
                    .h(px(34.))
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .rounded_lg()
                    .cursor_pointer()
                    .text_color(if active { t.text } else { t.muted })
                    .when(active, |d| d.bg(t.selection).font_weight(FontWeight::MEDIUM))
                    .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_server(open.clone(), cx)))
                    .child(Icon::Server.el(15.).text_color(if active || busy { t.accent } else { t.faint }))
                    .child(div().min_w_0().truncate().child(SharedString::from(server.name.clone())));
                let edit_button =
                    icon_button(SharedString::from(format!("server-edit-{i}")), Icon::Pencil, s.server_edit, "", false, *t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.edit_server(&edit, cx)));
                div().id(SharedString::from(format!("server-row-{i}"))).flex().items_center().gap_0p5().child(link).child(edit_button)
            })
            .collect::<Vec<_>>();
        let add_server = commands::find("servers.add");
        let add_server_button = icon_button("server-add", Icon::Plus, s.server_add, self.shortcut(add_server), false, *t)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, add_server, cx)));

        // Red y dispositivos (GVFS) o nubes (macOS). Lo montado se puede expulsar.
        let network = self
            .places
            .network
            .iter()
            .enumerate()
            .map(|(i, place)| {
                let active = self.source.is_local() && place.path.as_ref().is_some_and(|p| self.cwd.starts_with(p));
                let open = place.clone();
                let link = div()
                    .id(SharedString::from(format!("net-{i}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(place.name.clone()))
                    .h(px(34.))
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .rounded_lg()
                    .cursor_pointer()
                    .text_color(if active { t.text } else { t.muted })
                    .when(active, |d| d.bg(t.selection).font_weight(FontWeight::MEDIUM))
                    .when(!active, |d| d.hover(|d| d.bg(t.hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_network_place(open.clone(), cx)))
                    .child(Icon::Globe.el(15.).text_color(if place.path.is_some() { t.accent } else { t.faint }))
                    .child(div().min_w_0().truncate().child(SharedString::from(place.name.clone())));
                let eject = place.path.clone().filter(|_| cfg!(target_os = "linux")).map(|path| {
                    icon_button(SharedString::from(format!("net-eject-{i}")), Icon::Eject, s.eject_disk, "", false, *t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.eject_disk(path.clone(), cx)))
                });
                div().id(SharedString::from(format!("net-row-{i}"))).flex().items_center().gap_0p5().child(link).children(eject)
            })
            .collect::<Vec<_>>();

        let add = commands::find("s3.add");
        let add_button = icon_button("s3-add", Icon::Plus, s.s3_add, self.shortcut(add), false, *t)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| commands::run(this, add, cx)));

        div()
            .id("sidebar")
            .w(px(SIDEBAR_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .px_3()
            .py_3()
            .overflow_y_scroll()
            .child(div().flex_none().child(heading(s.places, t)).children(fixed).child(trash_row))
            .child(
                div()
                    .flex_none()
                    .child(heading("Amazon S3", t).child(add_button))
                    .when(connections.is_empty(), |d| d.child(empty(s.s3_no_connections)))
                    .children(connections),
            )
            .when(!network.is_empty(), |d| {
                d.child(div().flex_none().child(heading(s.network, t)).children(network))
            })
            .child(
                div()
                    .flex_none()
                    .child(heading(s.servers, t).child(add_server_button))
                    .when(servers.is_empty(), |d| d.child(empty(s.no_servers)))
                    .children(servers),
            )
            .child(
                div()
                    .flex_none()
                    .child(heading(s.pins, t).children(pin_button))
                    .when(pins.is_empty(), |d| d.child(empty(s.no_pins)))
                    .children(pinned),
            )
            .child(
                div()
                    .flex_none()
                    .child(heading(s.disks, t))
                    .when(disks.is_empty(), |d| d.child(empty(s.no_disks)))
                    .children(disks),
            )
    }
}
