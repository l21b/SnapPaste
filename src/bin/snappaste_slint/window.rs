use crate::MainWindow;
use crate::records::{ViewState, lock_view_state, refresh_records};
use crate::settings::apply_theme;
#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use snappaste_lib::models::Theme;
#[cfg(target_os = "windows")]
use std::sync::OnceLock;
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use std::thread;
#[cfg(target_os = "windows")]
use std::time::{Duration, Instant};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, HWND, POINT, RECT,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EVENT_SYSTEM_FOREGROUND, GA_ROOTOWNER, GWL_EXSTYLE,
    GWL_STYLE, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic,
    IsWindow, OBJID_WINDOW, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_NCLBUTTONDOWN, WS_BORDER, WS_CAPTION,
    WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_STATICEDGE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

#[cfg(target_os = "windows")]
const FOCUS_RESTORE_TIMEOUT_MS: u64 = 200;
#[cfg(target_os = "windows")]
const FOCUS_POLL_INTERVAL_MS: u64 = 10;
#[cfg(target_os = "windows")]
const FOCUS_RETRY_AFTER_MS: u64 = 40;
#[cfg(target_os = "windows")]
const POST_FOCUS_SETTLE_MS: u64 = 45;

#[cfg(target_os = "windows")]
static LAST_EXTERNAL_TARGET: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static OWN_PROCESS_ELEVATED: OnceLock<bool> = OnceLock::new();

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_ignorable_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "TaskListThumbnailWnd"
            | "Progman"
            | "WorkerW"
    )
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn extract_process_name(image_path: &str) -> Option<&str> {
    let name = image_path.rsplit(['\\', '/']).next()?.trim();
    if name.is_empty() { None } else { Some(name) }
}

/// 持续跟踪最近一个非 SnapPaste、非任务栏的前台窗口，让快捷键与托盘呼出都能准确贴回原应用。
pub struct ForegroundTracker {
    #[cfg(target_os = "windows")]
    hook: HWINEVENTHOOK,
}

#[cfg(target_os = "windows")]
impl Drop for ForegroundTracker {
    fn drop(&mut self) {
        if !self.hook.is_null() {
            unsafe {
                UnhookWinEvent(self.hook);
            }
            self.hook = std::ptr::null_mut();
        }
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn on_foreground_changed(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND || id_object != OBJID_WINDOW || id_child != 0 {
        return;
    }
    record_external_target(hwnd);
}

#[cfg(target_os = "windows")]
fn window_class_name(hwnd: HWND) -> Option<String> {
    let mut buffer = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

#[cfg(target_os = "windows")]
fn window_process_name(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut buffer = [0u16; 512];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(process);
    }
    if ok == 0 || len == 0 {
        return None;
    }
    let full_path = String::from_utf16_lossy(&buffer[..len as usize]);
    extract_process_name(&full_path).map(ToOwned::to_owned)
}

#[cfg(target_os = "windows")]
fn is_valid_paste_target(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    if let Some(class_name) = window_class_name(hwnd)
        && is_ignorable_window_class(&class_name)
    {
        return false;
    }
    true
}

#[cfg(target_os = "windows")]
fn record_external_target(hwnd: HWND) {
    if is_valid_paste_target(hwnd) {
        LAST_EXTERNAL_TARGET.store(hwnd as isize, Ordering::SeqCst);
    }
}

#[cfg(target_os = "windows")]
fn resolve_paste_target() -> Option<isize> {
    let foreground = unsafe { GetForegroundWindow() };
    if is_valid_paste_target(foreground) {
        let target = foreground as isize;
        LAST_EXTERNAL_TARGET.store(target, Ordering::SeqCst);
        return Some(target);
    }

    let tracked = LAST_EXTERNAL_TARGET.load(Ordering::SeqCst);
    if tracked != 0 && is_valid_paste_target(tracked as HWND) {
        return Some(tracked);
    }
    None
}

#[cfg(target_os = "windows")]
fn token_is_elevated(process: HANDLE) -> Result<bool, u32> {
    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(unsafe { GetLastError() });
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut return_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
    };
    let error = if ok == 0 {
        unsafe { GetLastError() }
    } else {
        0
    };
    unsafe {
        CloseHandle(token);
    }
    if ok == 0 {
        Err(error)
    } else {
        Ok(elevation.TokenIsElevated != 0)
    }
}

#[cfg(target_os = "windows")]
fn is_current_process_elevated() -> bool {
    *OWN_PROCESS_ELEVATED
        .get_or_init(|| token_is_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false))
}

#[cfg(target_os = "windows")]
fn is_target_elevated_blocked(hwnd: HWND) -> bool {
    if is_current_process_elevated() {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return false;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return unsafe { GetLastError() == ERROR_ACCESS_DENIED };
    }
    let elevated = match token_is_elevated(process) {
        Ok(value) => value,
        Err(code) => code == ERROR_ACCESS_DENIED,
    };
    unsafe {
        CloseHandle(process);
    }
    elevated
}

#[cfg(target_os = "windows")]
pub fn install_foreground_tracker() -> ForegroundTracker {
    record_external_target(unsafe { GetForegroundWindow() });
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(on_foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_null() {
        eprintln!("[Window] failed to install foreground window hook");
    }
    ForegroundTracker { hook }
}

#[cfg(not(target_os = "windows"))]
pub fn install_foreground_tracker() -> ForegroundTracker {
    ForegroundTracker {}
}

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
fn try_activate_target(hwnd: HWND) {
    let mut target_pid = 0u32;
    let target_thread = unsafe { GetWindowThreadProcessId(hwnd, &mut target_pid) };
    let current_thread = unsafe { GetCurrentThreadId() };

    unsafe {
        if target_pid != 0 {
            let _ = AllowSetForegroundWindow(target_pid);
        }
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() == hwnd {
            return;
        }
    }

    if target_thread != 0 && target_thread != current_thread {
        let attached = unsafe { AttachThreadInput(current_thread, target_thread, 1) } != 0;
        unsafe {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        if attached {
            unsafe {
                let _ = AttachThreadInput(current_thread, target_thread, 0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn paste_into_target(ui: &MainWindow, target: isize) -> Result<(), String> {
    let hwnd = target as HWND;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return Err("原窗口已关闭，内容已复制到剪贴板".into());
    }
    if is_target_elevated_blocked(hwnd) {
        return Err("目标窗口为管理员权限，内容已复制，请手动粘贴".into());
    }

    let process_name = window_process_name(hwnd);
    let class_name = window_class_name(hwnd);
    let shortcut = snappaste_lib::keyboard::input::select_paste_shortcut(
        process_name.as_deref(),
        class_name.as_deref(),
    );

    if unsafe { IsIconic(hwnd) } != 0 {
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
        }
    }

    // 趁 SnapPaste 仍是前台进程（持有前台切换授权）先把焦点交还目标窗口，再隐藏自身。
    try_activate_target(hwnd);
    ui.hide().map_err(|error| error.to_string())?;

    let deadline = Instant::now() + Duration::from_millis(FOCUS_RESTORE_TIMEOUT_MS);
    let retry_at = Instant::now() + Duration::from_millis(FOCUS_RETRY_AFTER_MS);
    let mut retried = false;
    while unsafe { GetForegroundWindow() } != hwnd {
        let now = Instant::now();
        if now >= deadline {
            return Err("无法恢复原窗口焦点，内容已复制，请手动粘贴".into());
        }
        if !retried && now >= retry_at {
            retried = true;
            try_activate_target(hwnd);
        }
        thread::sleep(Duration::from_millis(FOCUS_POLL_INTERVAL_MS));
    }

    // 等待目标应用处理完 WM_ACTIVATE / WM_SETFOCUS 并恢复内部输入框光标后再注入快捷键。
    snappaste_lib::clipboard::monitor::with_paste_in_progress(|| {
        snappaste_lib::keyboard::input::simulate_paste_with_shortcut(POST_FOCUS_SETTLE_MS, shortcut)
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
fn configure_tool_window(ui: &MainWindow, topmost: bool) -> Result<(), String> {
    let hwnd = main_window_hwnd(ui)?;
    unsafe {
        let frame_mask = WS_CAPTION
            | WS_THICKFRAME
            | WS_BORDER
            | WS_DLGFRAME
            | WS_SYSMENU
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX;
        let current_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let next_style = (current_style & !frame_mask) | WS_POPUP;

        let ex_frame_mask = WS_EX_WINDOWEDGE
            | WS_EX_CLIENTEDGE
            | WS_EX_DLGMODALFRAME
            | WS_EX_STATICEDGE
            | WS_EX_APPWINDOW
            | WS_EX_NOACTIVATE;
        let current_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let next_ex_style = (current_ex_style & !ex_frame_mask) | WS_EX_LAYERED | WS_EX_TOOLWINDOW;

        let mut style_changed = false;
        if next_style != current_style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, next_style as isize);
            style_changed = true;
        }
        if next_ex_style != current_ex_style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex_style as isize);
            style_changed = true;
        }

        if style_changed
            && SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            ) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }

        if !topmost
            && SetWindowPos(
                hwnd,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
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

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const HOTKEY_TOGGLE_TOLERANCE_PX: i32 = 24;

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn should_toggle_hide_on_hotkey(
    cursor: (i32, i32),
    window_rect: (i32, i32, i32, i32),
    last_hotkey_cursor: Option<(i32, i32)>,
) -> bool {
    let (cx, cy) = cursor;
    let (left, top, right, bottom) = window_rect;
    if (left..=right).contains(&cx) && (top..=bottom).contains(&cy) {
        return true;
    }
    if let Some((last_x, last_y)) = last_hotkey_cursor {
        return (cx - last_x).abs() <= HOTKEY_TOGGLE_TOLERANCE_PX
            && (cy - last_y).abs() <= HOTKEY_TOGGLE_TOLERANCE_PX;
    }
    false
}

#[cfg(target_os = "windows")]
fn position_near_cursor(ui: &MainWindow) -> Result<(i32, i32), String> {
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
        Ok((cursor.x, cursor.y))
    }
}

// Use the normal search callback so the query state and visible model reset together.
// Skip it for an already-empty search to keep ordinary reopening inexpensive.
pub fn reset_search_for_reopen(ui: &MainWindow) {
    if !ui.get_search_text().is_empty() {
        ui.set_search_text("".into());
        ui.invoke_search_changed("".into());
    }
}

fn sync_system_theme(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    if lock_view_state(state).theme == Theme::System {
        apply_theme(ui, &Theme::System);
    }
}

fn flush_dirty_records(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    if lock_view_state(state).records_dirty {
        refresh_records(&ui.as_weak(), state);
    }
}

#[cfg(target_os = "windows")]
fn should_hide_visible_window_on_hotkey(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) -> bool {
    if !ui.window().is_visible() || ui.get_active_panel().as_str() != "main" {
        return false;
    }
    let Ok(hwnd) = main_window_hwnd(ui) else {
        return false;
    };
    if unsafe { GetForegroundWindow() } != hwnd {
        return false;
    }
    let mut cursor: POINT = unsafe { std::mem::zeroed() };
    let mut window_rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetCursorPos(&mut cursor) } == 0
        || unsafe { GetWindowRect(hwnd, &mut window_rect) } == 0
    {
        return false;
    }
    let last_cursor = lock_view_state(state).last_hotkey_cursor;
    should_toggle_hide_on_hotkey(
        (cursor.x, cursor.y),
        (
            window_rect.left,
            window_rect.top,
            window_rect.right,
            window_rect.bottom,
        ),
        last_cursor,
    )
}

#[cfg(not(target_os = "windows"))]
fn should_hide_visible_window_on_hotkey(ui: &MainWindow, _state: &Arc<Mutex<ViewState>>) -> bool {
    ui.window().is_visible()
}

pub fn handle_hotkey_pressed(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    if should_hide_visible_window_on_hotkey(ui, state) {
        if let Err(error) = ui.hide() {
            ui.set_status_text(format!("窗口隐藏失败：{error}").into());
        }
        return;
    }
    show_main_window_from_hotkey(ui, state);
}

pub fn show_main_window(ui: &MainWindow, state: &Arc<Mutex<ViewState>>) {
    #[cfg(target_os = "windows")]
    {
        let mut view_state = lock_view_state(state);
        view_state.paste_target = resolve_paste_target();
        view_state.last_hotkey_cursor = None;
    }

    sync_system_theme(ui, state);
    ui.set_active_panel("main".into());
    reset_search_for_reopen(ui);
    flush_dirty_records(ui, state);
    // Reuse the current model when there was no search to clear and no background updates.
    if let Err(error) = show_window(ui) {
        ui.set_status_text(format!("窗口显示失败：{error}").into());
        return;
    }
    #[cfg(target_os = "windows")]
    if let Err(error) = configure_tool_window(ui, false) {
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
        lock_view_state(state).paste_target = resolve_paste_target();
        // Move an already-created hidden window near the cursor before revealing it.
        if !ui.window().is_visible() {
            let _ = position_near_cursor(ui);
        }
    }

    sync_system_theme(ui, state);
    ui.set_active_panel("main".into());
    reset_search_for_reopen(ui);
    flush_dirty_records(ui, state);
    // Reuse the current model when there was no search to clear and no background updates.

    if let Err(error) = show_window(ui) {
        ui.set_status_text(format!("窗口显示失败：{error}").into());
        return;
    }
    #[cfg(target_os = "windows")]
    if let Err(error) = configure_tool_window(ui, true) {
        ui.set_status_text(format!("窗口模式恢复失败：{error}").into());
    }
    #[cfg(target_os = "windows")]
    match position_near_cursor(ui) {
        Ok(cursor) => lock_view_state(state).last_hotkey_cursor = Some(cursor),
        Err(error) => ui.set_status_text(format!("窗口定位失败：{error}").into()),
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
        let mut foreground_pid = 0u32;
        if !foreground.is_null() {
            unsafe {
                GetWindowThreadProcessId(foreground, &mut foreground_pid);
            }
        }
        // Ignore stale loss events from a rapid hide/show, and focus transferred
        // to one of our own native popups rather than an external application.
        if foreground == hwnd
            || foreground_pid == unsafe { GetCurrentProcessId() }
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

#[cfg(test)]
mod tests {
    use super::{extract_process_name, is_ignorable_window_class, should_toggle_hide_on_hotkey};

    #[test]
    fn ignores_windows_shell_tray_and_desktop_classes() {
        assert!(is_ignorable_window_class("Shell_TrayWnd"));
        assert!(is_ignorable_window_class("Shell_SecondaryTrayWnd"));
        assert!(is_ignorable_window_class("NotifyIconOverflowWindow"));
        assert!(is_ignorable_window_class("Progman"));
        assert!(!is_ignorable_window_class("Chrome_WidgetWin_1"));
        assert!(!is_ignorable_window_class("Notepad"));
    }

    #[test]
    fn extracts_executable_name_from_windows_or_unix_paths() {
        assert_eq!(
            extract_process_name(r"C:\Program Files\Git\usr\bin\mintty.exe"),
            Some("mintty.exe")
        );
        assert_eq!(extract_process_name("/usr/bin/code"), Some("code"));
        assert_eq!(extract_process_name("   "), None);
    }

    #[test]
    fn repeat_hotkey_hides_only_near_same_spot_or_inside_window() {
        let popup_rect = (512, 516, 776, 937);
        let last_cursor = Some((500, 500));

        // Same cursor or minor hand tremor toggles hide.
        assert!(should_toggle_hide_on_hotkey(
            (500, 500),
            popup_rect,
            last_cursor
        ));
        assert!(should_toggle_hide_on_hotkey(
            (510, 508),
            popup_rect,
            last_cursor
        ));
        // Cursor inside the popup window also toggles hide.
        assert!(should_toggle_hide_on_hotkey(
            (600, 700),
            popup_rect,
            last_cursor
        ));
        // Cursor moved to another spot outside the popup reopens at the new position.
        assert!(!should_toggle_hide_on_hotkey(
            (900, 400),
            popup_rect,
            last_cursor
        ));
        assert!(!should_toggle_hide_on_hotkey(
            (400, 500),
            popup_rect,
            last_cursor
        ));
        // Opened via tray (no prior hotkey cursor): outside popup moves to cursor.
        assert!(!should_toggle_hide_on_hotkey((200, 200), popup_rect, None));
    }
}
