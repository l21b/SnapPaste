use crate::MainWindow;
use crate::records::ViewState;
use crate::window::show_main_window_from_hotkey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

thread_local! {
    static MAIN_THREAD_HOTKEYS: RefCell<Option<Rc<RefCell<HotkeyRuntime>>>> = const { RefCell::new(None) };
}

pub struct MainThreadHotkeysGuard;

impl Drop for MainThreadHotkeysGuard {
    fn drop(&mut self) {
        MAIN_THREAD_HOTKEYS.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

pub fn install_main_thread_hotkeys(hotkeys: Rc<RefCell<HotkeyRuntime>>) -> MainThreadHotkeysGuard {
    MAIN_THREAD_HOTKEYS.with(|slot| {
        *slot.borrow_mut() = Some(hotkeys);
    });
    MainThreadHotkeysGuard
}

pub fn with_main_thread_hotkeys<R>(
    f: impl FnOnce(&mut HotkeyRuntime) -> Result<R, String>,
) -> Result<R, String> {
    let runtime = MAIN_THREAD_HOTKEYS.with(|slot| slot.borrow().clone());
    let runtime = runtime.ok_or_else(|| "快捷键管理器未初始化".to_string())?;
    let mut runtime = runtime.borrow_mut();
    f(&mut runtime)
}

pub struct HotkeyRuntime {
    manager: GlobalHotKeyManager,
    current: Option<HotKey>,
    active_id: Arc<AtomicU32>,
}

impl HotkeyRuntime {
    pub fn new(active_id: Arc<AtomicU32>) -> Result<Self, String> {
        Ok(Self {
            manager: GlobalHotKeyManager::new().map_err(|error| error.to_string())?,
            current: None,
            active_id,
        })
    }

    pub fn update(&mut self, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value.is_empty() {
            return Err("主快捷键不能为空".to_string());
        }
        let next = value
            .parse::<HotKey>()
            .map_err(|error| format!("无效快捷键 {value}：{error}"))?;
        if self.current == Some(next) {
            return Ok(());
        }

        let previous = self.current;
        if let Some(previous) = previous {
            self.manager
                .unregister(previous)
                .map_err(|error| format!("无法注销旧快捷键：{error}"))?;
        }

        if let Err(error) = self.manager.register(next) {
            if let Some(previous) = previous
                && let Err(restore_error) = self.manager.register(previous)
            {
                eprintln!("[Hotkey] failed to restore previous hotkey: {restore_error}");
            }
            return Err(format!("注册快捷键 {value} 失败：{error}"));
        }

        self.current = Some(next);
        self.active_id.store(next.id(), Ordering::SeqCst);
        Ok(())
    }
}

pub fn install_hotkey_handler(
    ui: &MainWindow,
    state: Arc<Mutex<ViewState>>,
    active_id: Arc<AtomicU32>,
) {
    let weak = ui.as_weak();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        let expected_id = active_id.load(Ordering::SeqCst);
        if expected_id == 0 || event.id != expected_id || event.state != HotKeyState::Pressed {
            return;
        }

        let state = state.clone();
        if let Err(error) = weak.upgrade_in_event_loop(move |ui| {
            if ui.window().is_visible() {
                if let Err(error) = ui.hide() {
                    ui.set_status_text(format!("窗口隐藏失败：{error}").into());
                }
            } else {
                show_main_window_from_hotkey(&ui, &state);
            }
        }) {
            eprintln!("[Slint] failed to queue hotkey event: {error}");
        }
    }));
}
