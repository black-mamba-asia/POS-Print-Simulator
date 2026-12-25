//! System tray icon and menu. Events are forwarded to the app as
//! [`Cmd`]s and wake the UI thread with `request_repaint`, so the app
//! sleeps while nothing happens.

use std::sync::mpsc::Sender;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::Cmd;

pub struct Tray {
    _icon: TrayIcon,
    pub pin: CheckMenuItem,
}

pub fn build(tx: Sender<Cmd>, ctx: eframe::egui::Context, pinned: bool) -> Result<Tray, String> {
    let show = MenuItem::new("Show / hide window", true, None);
    let pin = CheckMenuItem::new("Stay on top", true, pinned, None);
    let test = MenuItem::new("Test print", true, None);
    let about = MenuItem::new("About…", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    menu.append_items(&[&show, &pin, &test, &PredefinedMenuItem::separator(), &about, &quit]).map_err(|e| e.to_string())?;

    let icon = tray_icon::Icon::from_rgba(crate::icon::rgba(), crate::icon::SIZE, crate::icon::SIZE).map_err(|e| e.to_string())?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("POS Print Simulator")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())?;

    let ids = (show.id().clone(), pin.id().clone(), test.id().clone(), quit.id().clone(), about.id().clone());
    {
        let (tx, ctx) = (tx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let cmd = if e.id == ids.0 {
                Cmd::ToggleWindow
            } else if e.id == ids.1 {
                Cmd::TogglePin
            } else if e.id == ids.2 {
                Cmd::TestPrint
            } else if e.id == ids.3 {
                Cmd::Quit
            } else if e.id == ids.4 {
                Cmd::About
            } else {
                return;
            };
            let _ = tx.send(cmd);
            ctx.request_repaint();
        })));
    }
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            let _ = tx.send(Cmd::ToggleWindow);
            ctx.request_repaint();
        }
    }));
    Ok(Tray { _icon: tray, pin })
}
