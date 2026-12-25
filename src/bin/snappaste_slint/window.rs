use crate::MainWindow;
use crate::records::ViewState;
#[cfg(target_os = "windows")]
use crate::records::lock_view_state;
#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    WM_NCLBUTTONDOWN, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// Restore input state and request a frame. The Windows software backend presents
/// full frames, including subsequent redraws after native window movement.
pub fn show_window(ui: &MainWindow) -> Result<(), slint::PlatformError> {
    ui.show()?;
    cancel_pointer_capture(ui.window());
    ui.window().request_redraw();
    Ok(())
}

/// Cancel a press without synthesizing a click. Native move loops consume the
/// mouse release, so Slint must not retain the title-bar TouchArea's grab.
pub fn cancel_pointer_capture(window: &slint::Window) {
    window.dispatch_event(slint::platform::WindowEvent::PointerExited);
}

#[cfg(target_os = "windows")]
pub fn paste_into_target(ui: &MainWindow, target: isize) -> Result<(), String> {
    ui.hide().map_err(|error| error.to_string())?;
    let hwnd = target as HWND;
    // Search takes focus; restore the original target before sending any keys.
    unsafe {
        SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            return Err("无法恢复原窗口焦点，内容已复制，请手动粘贴".into());
        }
    }
    snappaste_lib::clipboard::monitor::with_paste_in_progress(|| {
        snappaste_lib::keyboard::input::simulate_paste(20)
    })
}

#[cfg(target_os = "windows")]
fn main_window_hwnd(ui: &MainWindow) -> Result<HWND, String> {
    let handle = ui.window().window_handle();
    let handle = handle.window_handle().map_err(|error| error.to_string())?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(handle.hwnd.get() as HWND),
        _ => Err("当前窗口不是 Win32 窗口".to_string()),
    }
}

#[cfg(target_os = "windows")]
fn configure_tool_window(ui: &MainWindow) -> Result<(), String> {
    let hwnd = main_window_hwnd(ui)?;
    unsafe {
        let current_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next_style = (current_style & !(WS_EX_NOACTIVATE as isize)) | WS_EX_TOOLWINDOW as isize;
        if next_style == current_style {
            return Ok(());
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_style);

        if SetWindowPos(
            hwnd,
            HWND_NOTOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn start_window_drag(ui: &MainWindow) -> Result<(), String> {
    let hwnd = main_window_hwnd(ui)?;
    unsafe {
        ReleaseCapture();
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn start_window_drag(_ui: &MainWindow) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
fn position_near_cursor(ui: &MainWindow) -> Result<(), String> {
    let hwnd = main_window_hwnd(ui)?;
    unsafe {
        let mut cursor: POINT = std::mem::zeroed();
        if GetCursorPos(&mut cursor) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }

        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return Err("无法找到鼠标所在显示器".to_string());
        }

        let mut monitor_info: MONITORINFO = std::mem::zeroed();
        monitor_info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut monitor_info) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }

        let mut window_rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut window_rect) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }

        let width = window_rect.right - window_rect.left;
        let height = window_rect.bottom - window_rect.top;
        let work = monitor_info.rcWork;
        let margin = 8;
        let mut x = cursor.x + 12;
        let mut y = cursor.y + 16;

        if x + width > work.right - margin {
            x = (work.right - width - margin).max(work.left + margin);
        }
        if y + height > work.bottom - margin {
            y = (cursor.y - height - 12).max(work.top + margin);
        }
        x = x.max(work.left + margin);
        y = y.max(work.top + margin);

        if SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

// Use the normal search callback so the query state and visible model reset together.
// Skip it for an already-empty search to keep ordinary reopening inexpensive.
pub fn reset_search_for_reopen(ui: &MainWindow) {
    if !ui.get_search_text().is_empty() {
        ui.set_search_text("".into());
        ui.invoke_search_changed("".into());
    }
}

pub fn show_main_window(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    #[cfg(target_os = "windows")]
    {
        lock_view_state(state).paste_target = None;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = state;

    ui.set_active_panel("main".into());
    reset_search_for_reopen(ui);
    // Reuse the current model when there was no search to clear.
    if let Err(error) = show_window(ui) {
        ui.set_status_text(format!("窗口显示失败：{error}").into());
        return;
    }
    #[cfg(target_os = "windows")]
    if let Err(error) = configure_tool_window(ui) {
        ui.set_status_text(format!("窗口模式恢复失败：{error}").into());
    }
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = main_window_hwnd(ui) {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    ui.invoke_focus_search();
}

pub fn show_main_window_from_hotkey(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    #[cfg(target_os = "windows")]
    {
        // Capture the destination before activating our own window.
        lock_view_state(state).paste_target =
            Some(unsafe { GetForegroundWindow() } as isize).filter(|hwnd| *hwnd != 0);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = state;

    ui.set_active_panel("main".into());
    reset_search_for_reopen(ui);
    // Reuse the current model when there was no search to clear.

    if let Err(error) = show_window(ui) {
        ui.set_status_text(format!("窗口显示失败：{error}").into());
        return;
    }
    #[cfg(target_os = "windows")]
    if let Err(error) = configure_tool_window(ui) {
        ui.set_status_text(format!("窗口模式恢复失败：{error}").into());
    }
    #[cfg(target_os = "windows")]
    if let Err(error) = position_near_cursor(ui) {
        ui.set_status_text(format!("窗口定位失败：{error}").into());
    }
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = main_window_hwnd(ui) {
        unsafe {
            SetForegroundWindow(hwnd);
        }
    }
    ui.invoke_focus_search();
}

pub fn handle_window_focus(ui: &MainWindow, focused: bool) {
    if focused || !ui.window().is_visible() {
        return;
    }
    // These panels own file pickers/dropdowns or links and intentionally stay open.
    if matches!(ui.get_active_panel().as_str(), "settings" | "about") {
        return;
    }
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = main_window_hwnd(ui) {
        let foreground = unsafe { GetForegroundWindow() };
        // Ignore stale loss events from a rapid hide/show, and focus transferred
        // to one of our own native popups rather than an external application.
        if foreground == hwnd
            || (!foreground.is_null() && unsafe { GetAncestor(foreground, GA_ROOTOWNER) } == hwnd)
        {
            return;
        }
    }
    cancel_pointer_capture(ui.window());
    if let Err(error) = ui.hide() {
        ui.set_status_text(format!("窗口隐藏失败：{error}").into());
    }
}

pub fn install_auto_hide(ui: &MainWindow) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        if let winit::event::WindowEvent::Focused(focused) = event
            && let Some(ui) = weak.upgrade()
        {
            handle_window_focus(&ui, *focused);
        }
        EventResult::Propagate
    });
}
