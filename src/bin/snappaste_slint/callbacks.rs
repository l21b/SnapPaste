use crate::hotkey::{HotkeyRuntime, with_main_thread_hotkeys};
use crate::records::{
    ViewState, copy_record_to_clipboard, load_more_records, lock_view_state, parse_id,
    refresh_records,
};
use crate::settings::{
    apply_settings_transaction, apply_theme, load_settings_into_ui, parse_settings_draft,
    theme_token,
};
use crate::window::{cancel_pointer_capture, show_main_window, start_window_drag};
#[cfg(target_os = "windows")]
use crate::window::{paste_into_target, show_window};
use crate::{AppTray, MainWindow};
use slint::{ComponentHandle, Timer, TimerMode};
use snappaste_lib::models::Settings;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROJECT_URL: &str = "https://github.com/l21b/SnapPaste";
const SEARCH_DEBOUNCE_MS: u64 = 120;

struct AtomicFlagGuard {
    flag: Arc<AtomicBool>,
}

impl AtomicFlagGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self { flag: flag.clone() })
    }
}

impl Drop for AtomicFlagGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

fn finish_import_on_ui_thread(
    ui: &MainWindow,
    state: &Arc<Mutex<ViewState>>,
    previous: &Settings,
    result: Result<(i32, bool), String>,
) {
    match result {
        Ok((count, settings_imported)) => {
            if settings_imported {
                let runtime_result = (|| {
                    let imported =
                        snappaste_lib::db::get_settings().map_err(|error| error.to_string())?;
                    let validated = parse_settings_draft(
                        &imported.hotkey,
                        theme_token(&imported.theme),
                        &imported.keep_days.to_string(),
                        &imported.max_records.to_string(),
                        imported.auto_start,
                    )?;
                    with_main_thread_hotkeys(|runtime| {
                        apply_settings_transaction(runtime, previous, &validated)
                    })?;
                    apply_theme(ui, &validated.theme);
                    lock_view_state(state).theme = validated.theme;
                    Ok::<(), String>(())
                })();
                if let Err(error) = runtime_result {
                    let _ = snappaste_lib::db::save_settings(previous);
                    let _ = with_main_thread_hotkeys(|runtime| runtime.update(&previous.hotkey));
                    let _ = snappaste_lib::slint_support::autostart::sync(previous.auto_start);
                    ui.set_status_text(
                        format!("已导入 {count} 条收藏，但设置应用失败：{error}").into(),
                    );
                    refresh_records(&ui.as_weak(), state);
                    return;
                }
                let _ = load_settings_into_ui(ui);
            }
            refresh_records(&ui.as_weak(), state);
            ui.set_status_text(
                format!(
                    "已导入 {count} 条收藏{}",
                    if settings_imported { "和设置" } else { "" }
                )
                .into(),
            );
        }
        Err(error) => ui.set_status_text(format!("导入失败：{error}").into()),
    }
}

pub fn bind_callbacks(
    ui: &MainWindow,
    state: Arc<Mutex<ViewState>>,
    hotkeys: Rc<RefCell<HotkeyRuntime>>,
) {
    let file_dialog_open = Arc::new(AtomicBool::new(false));

    let weak = ui.as_weak();
    ui.on_window_drag_requested(move || {
        // Let Slint finish installing the grab for this press before cancelling it.
        // Entering the Windows move loop inside pointer-event is re-entrant.
        let weak = weak.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade() {
                cancel_pointer_capture(ui.window());
                if let Err(error) = start_window_drag(&ui) {
                    eprintln!("[Window] failed to begin drag: {error}");
                }
                cancel_pointer_capture(ui.window());
            }
        });
    });

    let weak = ui.as_weak();
    let search_state = state.clone();
    let search_timer = Rc::new(Timer::default());
    ui.on_search_changed(move |keyword| {
        let trimmed_empty = keyword.trim().is_empty();
        lock_view_state(&search_state).keyword = keyword.to_string();
        search_timer.stop();
        if trimmed_empty {
            refresh_records(&weak, &search_state);
            return;
        }
        let weak = weak.clone();
        let state = search_state.clone();
        search_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(SEARCH_DEBOUNCE_MS),
            move || refresh_records(&weak, &state),
        );
    });

    let weak = ui.as_weak();
    let refresh_state = state.clone();
    ui.on_refresh_requested(move || refresh_records(&weak, &refresh_state));

    let weak = ui.as_weak();
    let load_more_state = state.clone();
    ui.on_load_more_requested(move || load_more_records(&weak, &load_more_state));

    let weak = ui.as_weak();
    let favorites_state = state.clone();
    ui.on_favorites_toggled(move || {
        let mut state = lock_view_state(&favorites_state);
        state.favorites_only = !state.favorites_only;
        drop(state);
        refresh_records(&weak, &favorites_state);
    });

    let weak = ui.as_weak();
    #[cfg(target_os = "windows")]
    let activate_state = state.clone();
    ui.on_record_activated(move |id| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let result = parse_id(id.as_str()).and_then(copy_record_to_clipboard);
        match result {
            Ok(()) => {
                #[cfg(target_os = "windows")]
                if let Some(target) = lock_view_state(&activate_state).paste_target {
                    if let Err(error) = paste_into_target(&ui, target) {
                        ui.set_status_text(error.into());
                        let _ = show_window(&ui);
                    }
                    return;
                }
                ui.set_status_text("已复制到剪贴板".into());
            }
            Err(error) => ui.set_status_text(format!("复制失败：{error}").into()),
        }
    });

    let weak = ui.as_weak();
    let delete_state = state.clone();
    ui.on_record_removed(move |id| {
        let result =
            parse_id(id.as_str()).and_then(|id| snappaste_lib::db::delete_item(id).map(|_| ()));
        if let Some(ui) = weak.upgrade()
            && let Err(error) = result
        {
            ui.set_status_text(format!("删除失败：{error}").into());
            return;
        }
        refresh_records(&weak, &delete_state);
    });

    let weak = ui.as_weak();
    let favorite_state = state.clone();
    ui.on_favorite_changed(move |id, favorite| {
        let result =
            parse_id(id.as_str()).and_then(|id| snappaste_lib::db::toggle_favorite(id, favorite));
        if let Some(ui) = weak.upgrade()
            && let Err(error) = result
        {
            ui.set_status_text(format!("更新收藏失败：{error}").into());
            return;
        }
        refresh_records(&weak, &favorite_state);
    });

    let weak = ui.as_weak();
    let pinned_state = state.clone();
    ui.on_pinned_changed(move |id, pinned| {
        let result =
            parse_id(id.as_str()).and_then(|id| snappaste_lib::db::toggle_pinned(id, pinned));
        if let Some(ui) = weak.upgrade()
            && let Err(error) = result
        {
            ui.set_status_text(format!("更新置顶失败：{error}").into());
            return;
        }
        refresh_records(&weak, &pinned_state);
    });

    let weak = ui.as_weak();
    let add_state = state.clone();
    ui.on_add_favorite_requested(move |content| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        match snappaste_lib::db::add_custom_favorite_record_logic(content.to_string()) {
            Ok(_) => {
                ui.set_active_panel("main".into());
                ui.set_favorite_draft("".into());
                refresh_records(&ui.as_weak(), &add_state);
                ui.set_status_text("收藏已添加".into());
            }
            Err(error) => ui.set_status_text(format!("添加收藏失败：{error}").into()),
        }
    });

    let weak = ui.as_weak();
    let clear_state = state.clone();
    ui.on_clear_confirmed(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let favorites_only = lock_view_state(&clear_state).favorites_only;
        let result = if favorites_only {
            snappaste_lib::db::clear_favorite_records()
        } else {
            snappaste_lib::db::clear_history_records()
        };
        match result {
            Ok(count) => {
                ui.set_active_panel("main".into());
                refresh_records(&ui.as_weak(), &clear_state);
                ui.set_status_text(format!("已清除 {count} 条记录").into());
            }
            Err(error) => ui.set_status_text(format!("清空失败：{error}").into()),
        }
    });

    let weak = ui.as_weak();
    let settings_state = state.clone();
    ui.on_settings_requested(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        show_main_window(&ui, &settings_state);
        match load_settings_into_ui(&ui) {
            Ok(_) => ui.set_active_panel("settings".into()),
            Err(error) => ui.set_status_text(format!("读取设置失败：{error}").into()),
        }
    });

    let weak = ui.as_weak();
    let save_state = state.clone();
    ui.on_settings_save_requested(move |hotkey, theme, keep_days, max_records, auto_start| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let result = (|| {
            let previous = snappaste_lib::db::get_settings().map_err(|error| error.to_string())?;
            let updated = parse_settings_draft(
                hotkey.as_str(),
                theme.as_str(),
                keep_days.as_str(),
                max_records.as_str(),
                auto_start,
            )?;
            apply_settings_transaction(&mut hotkeys.borrow_mut(), &previous, &updated)?;
            Ok::<Settings, String>(updated)
        })();

        match result {
            Ok(updated) => {
                lock_view_state(&save_state).theme = updated.theme.clone();
                apply_theme(&ui, &updated.theme);
                ui.set_active_panel("main".into());
                refresh_records(&ui.as_weak(), &save_state);
                ui.set_status_text("".into());
            }
            Err(error) => ui.set_status_text(format!("保存设置失败：{error}").into()),
        }
    });

    let weak = ui.as_weak();
    let import_state = state.clone();
    let import_dialog_open = file_dialog_open.clone();
    ui.on_import_requested(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let Some(guard) = AtomicFlagGuard::try_acquire(&import_dialog_open) else {
            return;
        };
        let previous = match snappaste_lib::db::get_settings() {
            Ok(settings) => settings,
            Err(error) => {
                ui.set_status_text(format!("读取现有设置失败：{error}").into());
                return;
            }
        };
        let weak = weak.clone();
        let state = import_state.clone();
        std::thread::spawn(move || {
            let _guard = guard;
            let Some(path) = rfd::FileDialog::new()
                .set_title("导入 SnapPaste 收藏")
                .add_filter("JSON 文件", &["json"])
                .pick_file()
            else {
                return;
            };
            let result =
                snappaste_lib::db::import_favorites_from_path_sync(&path.to_string_lossy());
            if let Err(error) = weak.upgrade_in_event_loop(move |ui| {
                finish_import_on_ui_thread(&ui, &state, &previous, result);
            }) {
                eprintln!("[Slint] failed to deliver import result: {error}");
            }
        });
    });

    let weak = ui.as_weak();
    let export_dialog_open = file_dialog_open;
    ui.on_export_requested(move || {
        let Some(guard) = AtomicFlagGuard::try_acquire(&export_dialog_open) else {
            return;
        };
        let file_name = format!(
            "snappaste-favorites-{}.json",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let weak = weak.clone();
        std::thread::spawn(move || {
            let _guard = guard;
            let Some(path) = rfd::FileDialog::new()
                .set_title("导出 SnapPaste 收藏")
                .set_file_name(&file_name)
                .add_filter("JSON 文件", &["json"])
                .save_file()
            else {
                return;
            };
            let result =
                snappaste_lib::db::export_favorites_to_path_logic(path.to_string_lossy().into());
            if let Err(error) = weak.upgrade_in_event_loop(move |ui| match result {
                Ok(result) => ui.set_status_text(
                    format!("已导出 {} 条收藏到 {}", result.count, result.path).into(),
                ),
                Err(error) => ui.set_status_text(format!("导出失败：{error}").into()),
            }) {
                eprintln!("[Slint] failed to deliver export result: {error}");
            }
        });
    });

    let weak = ui.as_weak();
    let about_state = state;
    ui.on_about_requested(move || {
        if let Some(ui) = weak.upgrade() {
            show_main_window(&ui, &about_state);
            ui.set_active_panel("about".into());
        }
    });

    let weak = ui.as_weak();
    ui.on_project_requested(move || {
        if let Some(ui) = weak.upgrade()
            && let Err(error) = snappaste_lib::slint_support::shell::open_url(PROJECT_URL)
        {
            ui.set_status_text(format!("打开项目地址失败：{error}").into());
        }
    });

    let weak = ui.as_weak();
    ui.on_escape_requested(move || {
        if let Some(ui) = weak.upgrade()
            && let Err(error) = ui.hide()
        {
            ui.set_status_text(format!("窗口隐藏失败：{error}").into());
        }
    });
}

pub fn bind_tray(tray: &AppTray, ui: &MainWindow, state: Arc<Mutex<ViewState>>) {
    let weak = ui.as_weak();
    let click_state = state.clone();
    tray.on_tray_clicked(move || {
        if let Some(ui) = weak.upgrade() {
            show_main_window(&ui, &click_state);
        }
    });

    let weak = ui.as_weak();
    let settings_state = state.clone();
    tray.on_settings_requested(move || {
        if let Some(ui) = weak.upgrade() {
            show_main_window(&ui, &settings_state);
            match load_settings_into_ui(&ui) {
                Ok(_) => ui.set_active_panel("settings".into()),
                Err(error) => ui.set_status_text(format!("读取设置失败：{error}").into()),
            }
        }
    });

    let weak = ui.as_weak();
    tray.on_about_requested(move || {
        if let Some(ui) = weak.upgrade() {
            show_main_window(&ui, &state);
            ui.set_active_panel("about".into());
        }
    });

    tray.on_quit_requested(|| {
        if let Err(error) = slint::quit_event_loop() {
            eprintln!("[Slint] failed to quit event loop: {error}");
        }
    });
}

pub fn start_clipboard_monitor(ui: &MainWindow, state: Arc<Mutex<ViewState>>) {
    let weak = ui.as_weak();
    if let Err(error) =
        snappaste_lib::clipboard::monitor::start_monitoring_with_callback(move || {
            let state = state.clone();
            if let Err(error) = weak.upgrade_in_event_loop(move |ui| {
                if ui.window().is_visible() {
                    refresh_records(&ui.as_weak(), &state);
                } else {
                    lock_view_state(&state).records_dirty = true;
                }
            }) {
                eprintln!("[Slint] failed to queue clipboard refresh: {error}");
            }
        })
    {
        ui.set_status_text(format!("剪贴板监听启动失败：{error}").into());
    }
}

pub fn start_single_instance_timer(
    ui: &MainWindow,
    state: Arc<Mutex<ViewState>>,
    instance: Rc<snappaste_lib::slint_support::single_instance::SingleInstance>,
) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        if instance.take_show_request()
            && let Some(ui) = weak.upgrade()
        {
            show_main_window(&ui, &state);
        }
    });
    timer
}
