use crate::{emit, main_window, quit, window};
use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tokio::sync::oneshot;

pub fn tray(app: &tauri::App) {
    if let Err(e) = build_tray(app) {
        riff_core::logger::log("warn", &format!("Tray creation failed: {e}"));
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[&item("toggle", "Show/Hide")?, &item("play", "Play/Pause")?, &PredefinedMenuItem::separator(app)?, &item("quit", "Quit")?],
    )?;
    TrayIconBuilder::with_id("riff")
        .icon(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Riff")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|_, event| match event.id().as_ref() {
            "toggle" => window::toggle_visible(),
            "play" => emit("media-command", &json!("toggle")),
            "quit" => quit(),
            _ => {}
        })
        .on_tray_icon_event(|_, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                window::toggle_visible();
            }
        })
        .build(app)?;
    window::tray_ready();
    Ok(())
}

#[cfg(target_os = "linux")]
pub async fn playlist(sort: String) -> Value {
    use gtk::gdk;
    use gtk::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    let (tx, rx) = oneshot::channel::<Option<&'static str>>();
    let Some(window) = main_window() else { return Value::Null };
    let owner = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(parent) = owner.gtk_window() else { return };
        let reply = Rc::new(RefCell::new(Some(tx)));
        let menu = gtk::Menu::new();
        let add = |menu: &gtk::Menu, item: &gtk::MenuItem, id: &'static str| {
            let reply = reply.clone();
            item.connect_activate(move |_| {
                if let Some(tx) = reply.borrow_mut().take() {
                    let _ = tx.send(Some(id));
                }
            });
            menu.append(item);
        };
        let orders = gtk::Menu::new();
        let first = gtk::RadioMenuItem::with_label("Manual order");
        let newest = gtk::RadioMenuItem::with_label_from_widget(&first, Some("Date added (newest)"));
        let oldest = gtk::RadioMenuItem::with_label_from_widget(&first, Some("Date added (oldest)"));
        match sort.as_str() {
            "added-desc" => newest.set_active(true),
            "added-asc" => oldest.set_active(true),
            _ => first.set_active(true),
        }
        add(&orders, first.upcast_ref(), "sort-manual");
        add(&orders, newest.upcast_ref(), "sort-added-desc");
        add(&orders, oldest.upcast_ref(), "sort-added-asc");
        let sorting = gtk::MenuItem::with_label("Sort");
        sorting.set_submenu(Some(&orders));
        menu.append(&sorting);
        menu.append(&gtk::SeparatorMenuItem::new());
        add(&menu, &gtk::MenuItem::with_label("Download all"), "download");
        add(&menu, &gtk::MenuItem::with_label("Export as JSON"), "export");
        menu.append(&gtk::SeparatorMenuItem::new());
        add(&menu, &gtk::MenuItem::with_label("Delete playlist"), "delete");
        menu.connect_deactivate(move |_| {
            let reply = reply.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
                if let Some(tx) = reply.borrow_mut().take() {
                    let _ = tx.send(None);
                }
            });
        });
        menu.show_all();
        let Some(surface) = parent.window() else { return };
        let pointer = surface.display().default_seat().and_then(|s| s.pointer());
        let (_, x, y, _) = pointer.map_or((None, 0, 0, gdk::ModifierType::empty()), |p| surface.device_position(&p));
        let mut event = gdk::Event::new(gdk::EventType::ButtonPress);
        event.set_device(surface.display().default_seat().and_then(|s| s.pointer()).as_ref());
        let corner = gdk::Gravity::NorthWest;
        menu.set_property("attach-widget", &parent);
        menu.popup_at_rect(&surface, &gdk::Rectangle::new(x, y, 0, 0), corner, corner, Some(&event));
    });
    rx.await.ok().flatten().map_or(Value::Null, |id| json!(id))
}

#[cfg(not(target_os = "linux"))]
pub async fn playlist(sort: String) -> Value {
    use std::sync::Mutex;
    use tauri::menu::{CheckMenuItem, Submenu};

    type Reply = oneshot::Sender<String>;
    static WAITING: Mutex<Option<Reply>> = Mutex::new(None);
    let Some(window) = main_window() else { return Value::Null };
    let (tx, rx) = oneshot::channel();
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let show = || -> tauri::Result<()> {
        let order = |id: &str, text: &str, key: &str| CheckMenuItem::with_id(&window, id, text, true, sort == key, None::<&str>);
        let item = |id: &str, text: &str| MenuItem::with_id(&window, id, text, true, None::<&str>);
        let orders = Submenu::with_items(&window, "Sort", true, &[
            &order("sort-manual", "Manual order", "manual")?,
            &order("sort-added-desc", "Date added (newest)", "added-desc")?,
            &order("sort-added-asc", "Date added (oldest)", "added-asc")?,
        ])?;
        let menu = Menu::with_items(&window, &[
            &orders,
            &PredefinedMenuItem::separator(&window)?,
            &item("download", "Download all")?,
            &item("export", "Export as JSON")?,
            &PredefinedMenuItem::separator(&window)?,
            &item("delete", "Delete playlist")?,
        ])?;
        window.on_menu_event(|_, event| {
            if let Some(tx) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(event.id().as_ref().to_string());
            }
        });
        window.popup_menu(&menu)
    };
    if show().is_err() {
        return Value::Null;
    }
    rx.await.map_or(Value::Null, |id| json!(id))
}
