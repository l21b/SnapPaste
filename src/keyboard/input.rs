use std::thread;
use std::time::Duration;

const KEY_STEP_MS: u64 = 18;

/// 粘贴快捷键策略：绝大多数应用使用 Ctrl+V，少数经典终端仅接受 Shift+Insert。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteShortcut {
    CtrlV,
    ShiftInsert,
}

/// 根据目标窗口进程名或类名选择合适的粘贴快捷键。
pub fn select_paste_shortcut(
    process_name: Option<&str>,
    class_name: Option<&str>,
) -> PasteShortcut {
    if let Some(name) = process_name {
        let lower = name.trim().to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
        if matches!(
            stem,
            "mintty" | "putty" | "puttyng" | "xshell" | "mobaxterm"
        ) {
            return PasteShortcut::ShiftInsert;
        }
    }
    if let Some(class) = class_name {
        let lower = class.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "mintty" | "putty") {
            return PasteShortcut::ShiftInsert;
        }
    }
    PasteShortcut::CtrlV
}

/// 模拟按下系统粘贴快捷键（默认 Ctrl+V / Cmd+V）。
pub fn simulate_paste(delay_ms: u64) -> Result<(), String> {
    simulate_paste_with_shortcut(delay_ms, PasteShortcut::CtrlV)
}

/// 按指定快捷键策略模拟粘贴。
pub fn simulate_paste_with_shortcut(delay_ms: u64, shortcut: PasteShortcut) -> Result<(), String> {
    if delay_ms > 0 {
        thread::sleep(Duration::from_millis(delay_ms));
    }
    platform::simulate_paste(shortcut)
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{KEY_STEP_MS, PasteShortcut};
    use std::thread;
    use std::time::Duration;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VK_INSERT, VK_LCONTROL,
        VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
    };

    const MODIFIER_RELEASE_SETTLE_MS: u64 = 10;

    fn send_single_key(vk: u16, key_up: bool, extended: bool) -> Result<(), String> {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
        let mut flags = 0u32;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }

        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };

        let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err("系统拦截了模拟按键输入，内容已复制，请手动粘贴".to_string());
        }
        Ok(())
    }

    /// 仅释放当前确实处于按下状态的修饰键，避免凭空发送 Alt/Win 抬起导致目标窗口误触菜单栏。
    fn release_pressed_modifiers() -> Result<(), String> {
        const MODIFIERS: [(u16, bool); 8] = [
            (VK_LCONTROL, false),
            (VK_RCONTROL, true),
            (VK_LSHIFT, false),
            (VK_RSHIFT, true),
            (VK_LMENU, false),
            (VK_RMENU, true),
            (VK_LWIN, true),
            (VK_RWIN, true),
        ];

        let mut released_any = false;
        let mut first_error = None;
        for (vk, extended) in MODIFIERS {
            let pressed = unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
            if pressed {
                released_any = true;
                if let Err(error) = send_single_key(vk, true, extended)
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
            }
        }

        if released_any {
            thread::sleep(Duration::from_millis(MODIFIER_RELEASE_SETTLE_MS));
        }
        first_error.map_or(Ok(()), Err)
    }

    fn send_chord(modifier_vk: u16, key_vk: u16, key_extended: bool) -> Result<(), String> {
        send_single_key(modifier_vk, false, false)?;
        thread::sleep(Duration::from_millis(KEY_STEP_MS));

        let down_result = send_single_key(key_vk, false, key_extended);
        thread::sleep(Duration::from_millis(KEY_STEP_MS));
        let up_result = if down_result.is_ok() {
            send_single_key(key_vk, true, key_extended)
        } else {
            Ok(())
        };
        thread::sleep(Duration::from_millis(KEY_STEP_MS));
        let release_result = send_single_key(modifier_vk, true, false);

        down_result?;
        up_result?;
        release_result
    }

    pub fn simulate_paste(shortcut: PasteShortcut) -> Result<(), String> {
        release_pressed_modifiers()?;
        match shortcut {
            PasteShortcut::CtrlV => send_chord(VK_LCONTROL, VK_V, false),
            PasteShortcut::ShiftInsert => send_chord(VK_LSHIFT, VK_INSERT, true),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{KEY_STEP_MS, PasteShortcut};
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    use std::thread;
    use std::time::Duration;

    fn send_key(
        enigo: &mut Enigo,
        key: Key,
        direction: Direction,
        action: &str,
    ) -> Result<(), String> {
        enigo
            .key(key, direction)
            .map_err(|error| format!("{action}失败: {error}"))
    }

    pub fn simulate_paste(shortcut: PasteShortcut) -> Result<(), String> {
        let mut enigo =
            Enigo::new(&Settings::default()).map_err(|e| format!("无法初始化键盘系统: {e}"))?;

        let (modifier, key) = match shortcut {
            PasteShortcut::ShiftInsert => (Key::Shift, Key::Unicode('v')),
            PasteShortcut::CtrlV => {
                #[cfg(target_os = "macos")]
                {
                    (Key::Meta, Key::Unicode('v'))
                }
                #[cfg(not(target_os = "macos"))]
                {
                    (Key::Control, Key::Unicode('v'))
                }
            }
        };

        send_key(&mut enigo, modifier, Direction::Press, "按下修饰键")?;
        thread::sleep(Duration::from_millis(KEY_STEP_MS));
        let down_result = send_key(&mut enigo, key, Direction::Press, "按下粘贴键");
        thread::sleep(Duration::from_millis(KEY_STEP_MS));
        let up_result = if down_result.is_ok() {
            send_key(&mut enigo, key, Direction::Release, "释放粘贴键")
        } else {
            Ok(())
        };
        thread::sleep(Duration::from_millis(KEY_STEP_MS));
        let release_result = send_key(&mut enigo, modifier, Direction::Release, "释放修饰键");

        down_result?;
        up_result?;
        release_result
    }
}

#[cfg(test)]
mod tests {
    use super::{PasteShortcut, select_paste_shortcut};

    #[test]
    fn selects_shift_insert_for_classic_terminals() {
        assert_eq!(
            select_paste_shortcut(Some("mintty.exe"), None),
            PasteShortcut::ShiftInsert
        );
        assert_eq!(
            select_paste_shortcut(Some("PUTTY.EXE"), None),
            PasteShortcut::ShiftInsert
        );
        assert_eq!(
            select_paste_shortcut(None, Some("PuTTY")),
            PasteShortcut::ShiftInsert
        );
        assert_eq!(
            select_paste_shortcut(Some("Xshell.exe"), None),
            PasteShortcut::ShiftInsert
        );
    }

    #[test]
    fn defaults_to_ctrl_v_for_standard_apps_and_modern_terminals() {
        assert_eq!(
            select_paste_shortcut(Some("chrome.exe"), Some("Chrome_WidgetWin_1")),
            PasteShortcut::CtrlV
        );
        assert_eq!(
            select_paste_shortcut(
                Some("WindowsTerminal.exe"),
                Some("CASCADIA_HOSTING_WINDOW_CLASS")
            ),
            PasteShortcut::CtrlV
        );
        assert_eq!(select_paste_shortcut(None, None), PasteShortcut::CtrlV);
    }
}
