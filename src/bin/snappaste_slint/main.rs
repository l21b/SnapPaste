#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod callbacks;
mod hotkey;
mod preview;
mod records;
mod settings;
mod window;

use callbacks::{bind_callbacks, bind_tray, start_clipboard_monitor, start_single_instance_timer};
use global_hotkey::GlobalHotKeyEvent;
use hotkey::{HotkeyRuntime, install_hotkey_handler, install_main_thread_hotkeys};
use preview::preview_ui;
use records::{ViewState, refresh_records};
use settings::{apply_theme, load_settings_into_ui};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use window::{install_auto_hide, install_foreground_tracker, show_main_window};

#[cfg(test)]
use slint::{ModelRc, VecModel};
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use window::{cancel_pointer_capture, handle_window_focus, reset_search_for_reopen, show_window};

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = std::env::args().collect::<Vec<_>>();
    if arguments.iter().any(|arg| arg == "--preview") {
        return preview_ui(&arguments);
    }
    let Some(instance) = snappaste_lib::slint_support::single_instance::SingleInstance::acquire()?
    else {
        return Ok(());
    };
    let instance = Rc::new(instance);

    snappaste_lib::db::init_database()?;
    let settings = snappaste_lib::db::get_settings()?;
    if let Err(error) = snappaste_lib::slint_support::autostart::sync(settings.auto_start) {
        eprintln!("[Autostart] startup sync failed: {error}");
    }

    let ui = MainWindow::new()?;
    let tray = AppTray::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    apply_theme(&ui, &settings.theme);
    let _ = load_settings_into_ui(&ui);

    let state = Arc::new(Mutex::new(ViewState {
        theme: settings.theme.clone(),
        ..ViewState::default()
    }));
    let active_hotkey_id = Arc::new(AtomicU32::new(0));
    let hotkeys = Rc::new(RefCell::new(HotkeyRuntime::new(active_hotkey_id.clone())?));
    let _hotkeys_guard = install_main_thread_hotkeys(hotkeys.clone());
    if let Err(error) = hotkeys.borrow_mut().update(&settings.hotkey) {
        ui.set_status_text(format!("快捷键不可用：{error}").into());
    }
    install_hotkey_handler(&ui, state.clone(), active_hotkey_id);

    bind_callbacks(&ui, state.clone(), hotkeys);
    bind_tray(&tray, &ui, state.clone());
    refresh_records(&ui.as_weak(), &state);
    start_clipboard_monitor(&ui, state.clone());

    ui.window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    let _instance_timer = start_single_instance_timer(&ui, state.clone(), instance);
    let _foreground_tracker = install_foreground_tracker();
    install_auto_hide(&ui);

    tray.show()?;
    let show_on_start = arguments.iter().any(|argument| argument == "--show")
        || (cfg!(debug_assertions) && !arguments.iter().any(|argument| argument == "--autostart"));
    if show_on_start {
        let weak = ui.as_weak();
        let state = state.clone();
        slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                show_main_window(&ui, &state);
            }
        })?;
    }
    slint::run_event_loop()?;
    GlobalHotKeyEvent::set_event_handler(None::<fn(GlobalHotKeyEvent)>);
    Ok(())
}

#[cfg(test)]
mod ui_interaction_tests;
