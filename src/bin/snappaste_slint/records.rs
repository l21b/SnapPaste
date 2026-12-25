use crate::{ClipboardItemData, MainWindow};
use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak};
use snappaste_lib::models::{ClipboardRecord, ContentType};
use std::sync::{Arc, Mutex, MutexGuard};

const PAGE_SIZE: i32 = 200;
const THUMBNAIL_WIDTH: usize = 120;
const THUMBNAIL_HEIGHT: usize = 82;

#[derive(Default)]
pub struct ViewState {
    pub keyword: String,
    pub favorites_only: bool,
    #[cfg(target_os = "windows")]
    pub paste_target: Option<isize>,
}

pub fn lock_view_state(state: &Arc<Mutex<ViewState>>) -> MutexGuard<'_, ViewState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn content_type_label(content_type: &ContentType) -> &'static str {
    match content_type {
        ContentType::Text => "文本",
        ContentType::Image => "图片",
        ContentType::Html => "HTML",
        ContentType::Link => "链接",
    }
}

pub fn display_content(record: &ClipboardRecord) -> String {
    let mut text = record.content.clone();
    const MAX_CHARS: usize = 100;
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS).collect::<String>() + "…";
    }
    text
}

fn image_thumbnail(record_id: i64) -> Result<Image, String> {
    let record = snappaste_lib::db::get_record_by_id(record_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "图片记录不存在".to_string())?;
    let png = record
        .image_data
        .ok_or_else(|| "图片记录缺少数据".to_string())?;
    let (width, height, rgba) = snappaste_lib::utils::image::decode_png_rgba(&png)?;
    if width == 0 || height == 0 {
        return Err("图片尺寸无效".to_string());
    }

    let ratio = (width as f64 / THUMBNAIL_WIDTH as f64)
        .max(height as f64 / THUMBNAIL_HEIGHT as f64)
        .max(1.0);
    let target_width = ((width as f64 / ratio).round() as usize).max(1);
    let target_height = ((height as f64 / ratio).round() as usize).max(1);
    let thumbnail = if target_width == width && target_height == height {
        rgba
    } else {
        snappaste_lib::utils::image::downscale_rgba_nearest(
            width,
            height,
            &rgba,
            target_width,
            target_height,
        )
    };
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &thumbnail,
        target_width as u32,
        target_height as u32,
    );
    Ok(Image::from_rgba8(buffer))
}

fn to_ui_record(record: ClipboardRecord) -> ClipboardItemData {
    let has_image = record.content_type == ContentType::Image;
    let thumbnail = if has_image {
        image_thumbnail(record.id).unwrap_or_default()
    } else {
        Image::default()
    };
    ClipboardItemData {
        id: SharedString::from(record.id.to_string()),
        content: SharedString::from(display_content(&record)),
        type_label: SharedString::from(content_type_label(&record.content_type)),
        created_at: SharedString::from(record.created_at),
        favorite: record.is_favorite,
        pinned: record.is_pinned,
        has_image,
        thumbnail,
    }
}

fn query_records(state: &ViewState) -> Result<Vec<ClipboardRecord>, String> {
    let keyword = state.keyword.trim();
    match (state.favorites_only, keyword.is_empty()) {
        (false, true) => snappaste_lib::db::get_history(PAGE_SIZE, 0),
        (false, false) => snappaste_lib::db::search_history(keyword, PAGE_SIZE),
        (true, true) => snappaste_lib::db::get_favorites(PAGE_SIZE, 0),
        (true, false) => snappaste_lib::db::search_favorites(keyword, PAGE_SIZE),
    }
}

pub fn refresh_records(ui: &Weak<MainWindow>, state: &Arc<Mutex<ViewState>>) {
    let Some(ui) = ui.upgrade() else {
        return;
    };
    let (result, favorites_only) = {
        let state = lock_view_state(state);
        (query_records(&state), state.favorites_only)
    };

    match result {
        Ok(records) => {
            let model = VecModel::from(records.into_iter().map(to_ui_record).collect::<Vec<_>>());
            ui.set_records(ModelRc::new(model));
            ui.set_favorites_only(favorites_only);
            ui.set_status_text("".into());
        }
        Err(error) => ui.set_status_text(format!("加载失败：{error}").into()),
    }
}

pub fn parse_id(id: &str) -> Result<i64, String> {
    id.parse::<i64>()
        .map_err(|_| format!("无效的记录编号：{id}"))
}

pub fn copy_record_to_clipboard(id: i64) -> Result<(), String> {
    let record = snappaste_lib::db::get_record_by_id(id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "记录不存在或已被删除".to_string())?;

    match record.content_type {
        ContentType::Image => {
            let bytes = record
                .image_data
                .ok_or_else(|| "图片记录缺少数据".to_string())?;
            let (width, height, rgba) = snappaste_lib::utils::image::decode_png_rgba(&bytes)?;
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            snappaste_lib::clipboard::access::write_image(width, height, rgba)
                .map_err(|error| error.to_string())?;
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            Ok(())
        }
        _ => {
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            snappaste_lib::clipboard::access::write_text(&record.content)
                .map_err(|error| error.to_string())?;
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_lines_and_truncates_unicode_without_changing_content() {
        let mut record = ClipboardRecord {
            id: 1,
            content_type: ContentType::Text,
            content: "第一行\n第二行".into(),
            image_data: None,
            created_at: String::new(),
            is_favorite: false,
            is_pinned: false,
        };
        assert_eq!(display_content(&record), record.content);
        record.content = "文".repeat(101);
        assert_eq!(display_content(&record), format!("{}…", "文".repeat(100)));
        assert_eq!(record.content.chars().count(), 101);
    }
}
