mod config;
mod forward;
mod forwards_dialog;
mod gateway;
mod gateway_dialog;
mod gradients;
mod icons;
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
mod term_options;
mod terminal_view;
mod text_input;
mod theme;
mod ui;
mod vmd;
mod vnc_client;
mod workspace;
mod x11;
mod zmodem;

use gpui::*;
use terminal_view::{ClearBuffer, Copy, Find, Paste, SelectAll, SendBreak};
use workspace::{
    About, CloseActive, Hide, HideOthers, Minimize, NewTab, NewWindow, NextTab, OpenSettings, PrevTab, QuickConnect,
    Quit, ShowAll, SplitDown, SplitRight, ToggleSftp, ToggleSidebar, Zoom,
};

fn load_system_mono_fonts(cx: &App) {
    let mut fonts = Vec::new();
    for path in [
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/SFNSMonoItalic.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.push(std::borrow::Cow::Owned(bytes));
        }
    }
    if !fonts.is_empty() {
        let _ = cx.text_system().add_fonts(fonts);
    }
}

fn main() {
    settings::load();
    // `rusty --vmd`: the background process that owns the gateway micro-VM.
    if std::env::args().nth(1).as_deref() == Some("--vmd") {
        vmd::run_daemon();
    }
    Application::new().with_assets(icons::Assets).run(|cx: &mut App| {
        load_system_mono_fonts(cx);
        workspace::bind_keys(cx);
        menu::install_keyboard(cx);
        cx.set_menus(vec![
            Menu {
                name: "Rusty".into(),
                items: vec![
                    MenuItem::action("Acerca de Rusty", About),
                    MenuItem::separator(),
                    MenuItem::action("Ajustes…", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::os_submenu("Servicios", SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action("Ocultar Rusty", Hide),
                    MenuItem::action("Ocultar otros", HideOthers),
                    MenuItem::action("Mostrar todo", ShowAll),
                    MenuItem::separator(),
                    MenuItem::action("Salir de Rusty", Quit),
                ],
            },
            Menu {
                name: "Archivo".into(),
                items: vec![
                    MenuItem::action("Nueva pestaña", NewTab),
                    MenuItem::action("Nueva ventana", NewWindow),
                    MenuItem::action("Conexión rápida", QuickConnect),
                    MenuItem::separator(),
                    MenuItem::action("Dividir a la derecha", SplitRight),
                    MenuItem::action("Dividir abajo", SplitDown),
                    MenuItem::separator(),
                    MenuItem::action("Cerrar", CloseActive),
                ],
            },
            Menu {
                name: "Edición".into(),
                items: vec![
                    MenuItem::os_action("Copiar", Copy, OsAction::Copy),
                    MenuItem::os_action("Pegar", Paste, OsAction::Paste),
                    MenuItem::os_action("Seleccionar todo", SelectAll, OsAction::SelectAll),
                    MenuItem::separator(),
                    MenuItem::action("Buscar…", Find),
                    MenuItem::action("Limpiar", ClearBuffer),
                    MenuItem::separator(),
                    MenuItem::action("Enviar BREAK (serie)", SendBreak),
                ],
            },
            Menu {
                name: "Ver".into(),
                items: vec![
                    MenuItem::action("Barra lateral", ToggleSidebar),
                    MenuItem::action("Archivos (SFTP)", ToggleSftp),
                ],
            },
            Menu {
                name: "Ventana".into(),
                items: vec![
                    MenuItem::action("Minimizar", Minimize),
                    MenuItem::action("Zoom", Zoom),
                    MenuItem::separator(),
                    MenuItem::action("Pestaña siguiente", NextTab),
                    MenuItem::action("Pestaña anterior", PrevTab),
                ],
            },
        ]);
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        // ⌘N also works with no window open (standard macOS terminal behavior).
        cx.on_action(|_: &NewWindow, cx| workspace::open_window(workspace::Initial::Default, cx));
        cx.on_action(|_: &Quit, cx| {
            workspace::save_session(cx);
            cx.quit();
        });
        workspace::open_initial_windows(cx);
        cx.activate(true);
    });
}
