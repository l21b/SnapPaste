use crate::{ClipboardItemData, MainWindow, UiPalette};
use slint::{ComponentHandle, ModelRc, Timer, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Preview fixtures never read or change the user's clipboard history or settings.
pub fn preview_ui(arguments: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let ui = MainWindow::new()?;
    ui.global::<UiPalette>()
        .set_dark_mode(arguments.iter().any(|arg| arg == "--dark"));
    if arguments.iter().any(|arg| arg == "--settings") {
        ui.set_active_panel("settings".into());
        // Exercise the longest modifier label in visual previews.
        ui.set_settings_modifier("Ctrl+Alt+Shift".into());
    } else if arguments.iter().any(|arg| arg == "--about") {
        ui.set_active_panel("about".into());
    }
    let records = vec![
        ClipboardItemData {
            id: "1".into(),
            content: "Tauri".into(),
            type_label: "文本".into(),
            pinned: true,
            ..Default::default()
        },
        ClipboardItemData {
            id: "2".into(),
            content: "Rust + Slint：长文本应该随内容自动换行，并完整展示多行预览。".into(),
            type_label: "文本".into(),
            ..Default::default()
        },
        ClipboardItemData {
            id: "3".into(),
            content: "第一行\n第二行\n第三行".into(),
            type_label: "文本".into(),
            ..Default::default()
        },
        ClipboardItemData {
            id: "4".into(),
            content: "https://github.com/l21b/SnapPaste".into(),
            type_label: "链接".into(),
            favorite: true,
            ..Default::default()
        },
    ];
    ui.set_records(ModelRc::new(VecModel::from(records)));
    let weak = ui.as_weak();
    ui.on_favorites_toggled(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_favorites_only(!ui.get_favorites_only());
        }
    });
    let weak = ui.as_weak();
    ui.on_escape_requested(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });
    if let Some(index) = arguments.iter().position(|arg| arg == "--snapshot") {
        let path = arguments
            .get(index + 1)
            .ok_or("--snapshot requires a PNG path")?
            .clone();
        let snapshot_error = Rc::new(RefCell::new(None));
        let result = snapshot_error.clone();
        let weak = ui.as_weak();
        // Let layout and native-widget theme notifications settle before capturing.
        Timer::single_shot(Duration::from_millis(100), move || {
            let capture = (|| -> Result<(), Box<dyn std::error::Error>> {
                let ui = weak.upgrade().ok_or("preview window was closed")?;
                let snapshot = ui.window().take_snapshot()?;
                image::save_buffer_with_format(
                    &path,
                    snapshot.as_bytes(),
                    snapshot.width(),
                    snapshot.height(),
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )?;
                Ok(())
            })();
            if let Err(error) = capture {
                *result.borrow_mut() = Some(error.to_string());
            }
            let _ = slint::quit_event_loop();
        });
        ui.run()?;
        if let Some(error) = snapshot_error.borrow_mut().take() {
            return Err(error.into());
        }
        return Ok(());
    }
    ui.run()?;
    Ok(())
}
