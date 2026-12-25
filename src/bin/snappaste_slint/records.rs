use crate::{ClipboardItemData, MainWindow};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak};
use snappaste_lib::models::{ClipboardRecord, ContentType, Theme};
use std::sync::{Arc, Mutex, MutexGuard};

const PAGE_SIZE: i32 = 200;
const THUMBNAIL_WIDTH: usize = 120;
const THUMBNAIL_HEIGHT: usize = 82;

pub struct ViewState {
    pub keyword: String,
    pub favorites_only: bool,
    pub theme: Theme,
    pub loaded_count: i32,
    pub has_more: bool,
    pub records_dirty: bool,
    #[cfg(target_os = "windows")]
    pub paste_target: Option<isize>,
    #[cfg(target_os = "windows")]
    pub last_hotkey_cursor: Option<(i32, i32)>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            keyword: String::new(),
            favorites_only: false,
            theme: Theme::System,
            loaded_count: 0,
            has_more: false,
            records_dirty: false,
            #[cfg(target_os = "windows")]
            paste_target: None,
            #[cfg(target_os = "windows")]
            last_hotkey_cursor: None,
        }
    }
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
    const MAX_CHARS: usize = 100;
    const MAX_LINES: usize = 3;

    let normalized = record.content.replace("\r\n", "\n");
    let trimmed = normalized.trim_matches('\n');
    let mut lines = trimmed.split('\n');
    let mut kept_lines = Vec::with_capacity(MAX_LINES);
    for _ in 0..MAX_LINES {
        if let Some(line) = lines.next() {
            kept_lines.push(line);
        } else {
            break;
        }
    }
    let truncated_lines = lines.next().is_some();
    let mut text = kept_lines.join("\n");
    let truncated_chars = text.chars().count() > MAX_CHARS;
    if truncated_chars {
        text = text.chars().take(MAX_CHARS).collect::<String>();
    }
    if truncated_chars || truncated_lines {
        text.push('…');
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

fn query_page(
    favorites_only: bool,
    keyword: &str,
    offset: i32,
) -> Result<(Vec<ClipboardRecord>, bool), String> {
    let keyword = keyword.trim();
    let fetch_limit = PAGE_SIZE + 1;
    let mut records = match (favorites_only, keyword.is_empty()) {
        (false, true) => snappaste_lib::db::get_history(fetch_limit, offset)?,
        (false, false) => snappaste_lib::db::search_history(keyword, fetch_limit, offset)?,
        (true, true) => snappaste_lib::db::get_favorites(fetch_limit, offset)?,
        (true, false) => snappaste_lib::db::search_favorites(keyword, fetch_limit, offset)?,
    };
    let has_more = records.len() > PAGE_SIZE as usize;
    if has_more {
        records.truncate(PAGE_SIZE as usize);
    }
    Ok((records, has_more))
}

pub fn refresh_records(ui: &Weak<MainWindow>, state: &Arc<Mutex<ViewState>>) {
    let Some(ui) = ui.upgrade() else {
        return;
    };
    let (favorites_only, keyword) = {
        let state = lock_view_state(state);
        (state.favorites_only, state.keyword.clone())
    };

    match query_page(favorites_only, &keyword, 0) {
        Ok((records, has_more)) => {
            let loaded_count = records.len() as i32;
            {
                let mut state = lock_view_state(state);
                state.loaded_count = loaded_count;
                state.has_more = has_more;
                state.records_dirty = false;
            }
            let model = VecModel::from(records.into_iter().map(to_ui_record).collect::<Vec<_>>());
            ui.set_records(ModelRc::new(model));
            ui.set_favorites_only(favorites_only);
            ui.set_has_more(has_more);
            ui.set_status_text("".into());
        }
        Err(error) => ui.set_status_text(format!("加载失败：{error}").into()),
    }
}

pub fn load_more_records(ui: &Weak<MainWindow>, state: &Arc<Mutex<ViewState>>) {
    let Some(ui) = ui.upgrade() else {
        return;
    };
    let (favorites_only, keyword, offset, has_more) = {
        let state = lock_view_state(state);
        (
            state.favorites_only,
            state.keyword.clone(),
            state.loaded_count,
            state.has_more,
        )
    };
    if !has_more {
        return;
    }

    match query_page(favorites_only, &keyword, offset) {
        Ok((records, next_has_more)) => {
            let added = records.len() as i32;
            {
                let mut state = lock_view_state(state);
                state.loaded_count = offset.saturating_add(added);
                state.has_more = next_has_more;
            }
            let new_items = records.into_iter().map(to_ui_record);
            let existing = ui.get_records();
            if let Some(vec_model) = existing
                .as_any()
                .downcast_ref::<VecModel<ClipboardItemData>>()
            {
                for item in new_items {
                    vec_model.push(item);
                }
            } else {
                let mut combined: Vec<ClipboardItemData> = existing.iter().collect();
                combined.extend(new_items);
                ui.set_records(ModelRc::new(VecModel::from(combined)));
            }
            ui.set_has_more(next_has_more);
        }
        Err(error) => ui.set_status_text(format!("加载更多失败：{error}").into()),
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
            snappaste_lib::clipboard::processor::sync_image_signature(width, height, &rgba);
            snappaste_lib::clipboard::access::write_image(width, height, rgba)
                .map_err(|error| error.to_string())?;
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            Ok(())
        }
        _ => {
            snappaste_lib::clipboard::monitor::mark_ignore_next_change();
            snappaste_lib::clipboard::processor::sync_text_signature(&record.content);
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
        record.content = "\n\nline1\r\nline2\r\nline3\r\nline4\n".into();
        assert_eq!(display_content(&record), "line1\nline2\nline3…");
    }
}
