mod config;
mod forward;
mod forwards_dialog;
mod keychain;
mod keys;
mod menu;
mod profile_editor;
mod profiles;
mod proxy;
mod rdp_client;
mod remote;
mod script;
mod serial;
mod session;
mod settings;
mod settings_dialog;
mod sftp_panel;
mod sidebar;
mod ssh;
mod ssh_config;
#[cfg(test)]
mod ssh_tests;
mod state;
mod telnet;
mod terminal_view;
mod text_input;
mod theme;
mod vnc_client;
mod workspace;
mod x11;
mod zmodem;

use gpui::*;
use workspace::{CloseActive, NewTab, NewWindow, OpenSettings, Quit, SplitDown, SplitRight, ToggleSftp, ToggleSidebar};

fn main() {
    settings::load();
    Application::new().run(|cx: &mut App| {
        workspace::bind_keys(cx);
        cx.set_menus(vec![
            Menu {
                name: "Rusty".into(),
                items: vec![
                    MenuItem::action("Ajustes…", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::action("Salir de Rusty", Quit),
                ],
            },
            Menu {
                name: "Archivo".into(),
                items: vec![
                    MenuItem::action("Nueva pestaña", NewTab),
                    MenuItem::action("Nueva ventana", NewWindow),
                    MenuItem::separator(),
                    MenuItem::action("Dividir a la derecha", SplitRight),
                    MenuItem::action("Dividir abajo", SplitDown),
                    MenuItem::separator(),
                    MenuItem::action("Cerrar", CloseActive),
                ],
            },
            Menu {
                name: "Ver".into(),
                items: vec![
                    MenuItem::action("Barra lateral", ToggleSidebar),
                    MenuItem::action("Archivos (SFTP)", ToggleSftp),
                ],
            },
        ]);
        // ⌘N also works with no window open.
        cx.on_action(|_: &NewWindow, cx| workspace::open_window(workspace::Initial::Default, cx));
        cx.on_action(|_: &Quit, cx| {
            workspace::save_session(cx);
            cx.quit();
        });
        workspace::open_initial_windows(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
