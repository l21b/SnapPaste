use crate::hotkey::HotkeyRuntime;
use crate::{MainWindow, UiPalette};
use global_hotkey::hotkey::HotKey;
use slint::ComponentHandle;
use snappaste_lib::models::{Settings, Theme};

pub fn theme_token(theme: &Theme) -> &'static str {
    match theme {
        Theme::System => "system",
        Theme::Light => "light",
        Theme::Dark => "dark",
    }
}

pub fn apply_theme(ui: &MainWindow, theme: &Theme) {
    let dark_mode = match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => snappaste_lib::slint_support::shell::system_uses_dark_theme(),
    };
    let palette = ui.global::<UiPalette>();
    if palette.get_dark_mode() != dark_mode {
        palette.set_dark_mode(dark_mode);
    }
}

pub fn load_settings_into_ui(ui: &MainWindow) -> Result<Settings, String> {
    let settings = snappaste_lib::db::get_settings().map_err(|error| error.to_string())?;
    ui.set_settings_hotkey(settings.hotkey.clone().into());
    let (modifier, key) = settings
        .hotkey
        .rsplit_once('+')
        .unwrap_or(("", &settings.hotkey));
    ui.set_settings_modifier(modifier.into());
    ui.set_settings_key(key.into());
    ui.set_settings_theme(theme_token(&settings.theme).into());
    ui.set_settings_keep_days(settings.keep_days.to_string().into());
    ui.set_settings_max_records(settings.max_records.to_string().into());
    ui.set_settings_auto_start(settings.auto_start);
    apply_theme(ui, &settings.theme);
    Ok(settings)
}

pub fn parse_settings_draft(
    hotkey: &str,
    theme: &str,
    keep_days: &str,
    max_records: &str,
    auto_start: bool,
) -> Result<Settings, String> {
    let hotkey = hotkey.trim();
    if hotkey.is_empty() {
        return Err("主快捷键不能为空".to_string());
    }
    hotkey
        .parse::<HotKey>()
        .map_err(|error| format!("无效快捷键 {hotkey}：{error}"))?;

    let keep_days = keep_days
        .trim()
        .parse::<i32>()
        .map_err(|_| "记录保留天数必须是整数".to_string())?;
    let max_records = max_records
        .trim()
        .parse::<i32>()
        .map_err(|_| "最大记录数必须是整数".to_string())?;
    if !(0..=3650).contains(&keep_days) {
        return Err("记录保留天数必须在 0 到 3650 之间".to_string());
    }
    if !(0..=100_000).contains(&max_records) {
        return Err("最大记录数必须在 0 到 100000 之间".to_string());
    }
    let theme = match theme {
        "system" => Theme::System,
        "light" => Theme::Light,
        "dark" => Theme::Dark,
        _ => return Err("未知的主题设置".to_string()),
    };

    Ok(Settings {
        hotkey: hotkey.to_string(),
        theme,
        keep_days,
        max_records,
        auto_start,
    })
}

pub fn apply_settings_transaction(
    runtime: &mut HotkeyRuntime,
    previous: &Settings,
    updated: &Settings,
) -> Result<(), String> {
    runtime.update(&updated.hotkey)?;
    if let Err(error) = snappaste_lib::slint_support::autostart::sync(updated.auto_start) {
        let _ = runtime.update(&previous.hotkey);
        return Err(error);
    }
    if let Err(error) = snappaste_lib::db::save_settings(updated) {
        let _ = runtime.update(&previous.hotkey);
        if let Err(rollback_error) =
            snappaste_lib::slint_support::autostart::sync(previous.auto_start)
        {
            eprintln!("[Settings] failed to restore autostart state: {rollback_error}");
        }
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_draft_updates_visible_fields() {
        let updated = parse_settings_draft("Ctrl+Shift+V", "dark", "0", "1000", true)
            .expect("valid settings should parse");

        assert_eq!(updated.hotkey, "Ctrl+Shift+V");
        assert_eq!(updated.theme, Theme::Dark);
        assert_eq!(updated.keep_days, 0);
        assert_eq!(updated.max_records, 1000);
        assert!(updated.auto_start);
    }

    #[test]
    fn settings_draft_rejects_invalid_limits() {
        assert!(
            parse_settings_draft("Alt+Z", "system", "-1", "100", false)
                .unwrap_err()
                .contains("记录保留天数")
        );
        assert!(
            parse_settings_draft("Alt+Z", "system", "1", "100001", false)
                .unwrap_err()
                .contains("最大记录数")
        );
    }

    #[test]
    fn settings_draft_rejects_invalid_hotkey_and_theme() {
        assert!(parse_settings_draft("", "system", "1", "100", false).is_err());
        assert!(parse_settings_draft("Alt+Z", "sepia", "1", "100", false).is_err());
    }
}
