#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const VALUE_NAME: &str = "SnapPaste";

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn needs_registry_update(
    existing: Option<&str>,
    desired_enabled: bool,
    desired_command: &str,
) -> bool {
    if desired_enabled {
        existing != Some(desired_command)
    } else {
        existing.is_some()
    }
}

#[cfg(target_os = "windows")]
fn command_value() -> Result<String, String> {
    let executable =
        std::env::current_exe().map_err(|error| format!("无法获取程序路径：{error}"))?;
    Ok(format!("\"{}\" --autostart", executable.display()))
}

#[cfg(target_os = "windows")]
fn current_value() -> Result<Option<String>, String> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let run_key = match current_user.open_subkey_with_flags(RUN_KEY, KEY_READ) {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("无法读取开机启动配置：{error}")),
    };
    match run_key.get_value::<String, _>(VALUE_NAME) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取开机启动路径：{error}")),
    }
}

#[cfg(target_os = "windows")]
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = current_user
        .create_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE)
        .map_err(|error| format!("无法打开开机启动配置：{error}"))?;

    if enabled {
        run_key
            .set_value(VALUE_NAME, &command_value()?)
            .map_err(|error| format!("无法启用开机启动：{error}"))
    } else {
        match run_key.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("无法禁用开机启动：{error}")),
        }
    }
}

#[cfg(target_os = "windows")]
pub fn is_enabled() -> Result<bool, String> {
    Ok(current_value()?.is_some())
}

#[cfg(not(target_os = "windows"))]
pub fn set_enabled(_enabled: bool) -> Result<(), String> {
    Err("当前平台暂不支持开机启动设置".to_string())
}

#[cfg(not(target_os = "windows"))]
pub fn is_enabled() -> Result<bool, String> {
    Ok(false)
}

#[cfg(target_os = "windows")]
pub fn sync(enabled: bool) -> Result<(), String> {
    let existing = current_value()?;
    let desired = if enabled {
        command_value()?
    } else {
        String::new()
    };
    if !needs_registry_update(existing.as_deref(), enabled, &desired) {
        return Ok(());
    }
    set_enabled(enabled)
}

#[cfg(not(target_os = "windows"))]
pub fn sync(enabled: bool) -> Result<(), String> {
    if is_enabled()? == enabled {
        return Ok(());
    }
    set_enabled(enabled)
}

#[cfg(test)]
mod tests {
    use super::needs_registry_update;

    #[test]
    fn updates_registry_when_autostart_path_changes() {
        let current = r#""C:\Apps\SnapPaste.exe" --autostart"#;
        let stale = r#""D:\Old\SnapPaste.exe" --autostart"#;

        assert!(needs_registry_update(None, true, current));
        assert!(needs_registry_update(Some(stale), true, current));
        assert!(!needs_registry_update(Some(current), true, current));
        assert!(needs_registry_update(Some(current), false, ""));
        assert!(!needs_registry_update(None, false, ""));
    }
}
