use arboard::{Clipboard, Error, ImageData};
use std::borrow::Cow;
use std::thread;
use std::time::Duration;

const CLIPBOARD_RETRY_ATTEMPTS: usize = 6;
const CLIPBOARD_RETRY_DELAY_MS: u64 = 20;

fn is_retryable_clipboard_error(error: &Error) -> bool {
    matches!(error, Error::ClipboardOccupied | Error::Unknown { .. })
}

fn retry_clipboard_op_with<T>(
    attempts: usize,
    delay: Duration,
    mut op: impl FnMut() -> Result<T, Error>,
) -> Result<T, Error> {
    let attempts = attempts.max(1);
    let mut attempt = 0;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(error) => {
                attempt += 1;
                if attempt >= attempts || !is_retryable_clipboard_error(&error) {
                    return Err(error);
                }
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
            }
        }
    }
}

fn retry_clipboard_op<T>(op: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    retry_clipboard_op_with(
        CLIPBOARD_RETRY_ATTEMPTS,
        Duration::from_millis(CLIPBOARD_RETRY_DELAY_MS),
        op,
    )
}

// ==========================================
// 数据结构定义 (隔离底层依赖)
// ==========================================

/// 纯净的图像数据结构，对上层业务屏蔽 `arboard::ImageData` 和 `Cow` 生命周期
#[derive(Debug, Clone)]
pub struct ClipboardImage {
    pub width: usize,
    pub height: usize,
    pub bytes: Vec<u8>,
}

// ==========================================
// Context 抽象 (重用剪贴板连接)
// ==========================================

/// 剪贴板上下文，封装底层句柄以支持高效的连续操作
pub struct ClipboardContext(Clipboard);

impl ClipboardContext {
    /// 创建一个新的剪贴板上下文
    pub fn new() -> Result<Self, Error> {
        retry_clipboard_op(Clipboard::new).map(Self)
    }

    /// 读取纯文本（剪贴板被其他进程短暂占用时自动重试）
    pub fn read_text(&mut self) -> Result<String, Error> {
        retry_clipboard_op(|| self.0.get_text())
    }

    /// 读取图像数据（剪贴板被其他进程短暂占用时自动重试）
    pub fn read_image(&mut self) -> Result<ClipboardImage, Error> {
        let image = retry_clipboard_op(|| self.0.get_image())?;
        Ok(ClipboardImage {
            width: image.width,
            height: image.height,
            bytes: image.bytes.into_owned(),
        })
    }

    /// 写入纯文本（剪贴板被其他进程短暂占用时自动重试）
    pub fn write_text(&mut self, text: &str) -> Result<(), Error> {
        retry_clipboard_op(|| self.0.set_text(text))
    }

    /// 写入图像数据（剪贴板被其他进程短暂占用时自动重试）
    pub fn write_image(
        &mut self,
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        retry_clipboard_op(|| {
            self.0.set_image(ImageData {
                width,
                height,
                bytes: Cow::Borrowed(bytes.as_slice()),
            })
        })
    }
}

// ==========================================
// 便捷原子操作 (向后兼容/简单调用)
// ==========================================

pub fn write_text(text: &str) -> Result<(), Error> {
    ClipboardContext::new()?.write_text(text)
}

pub fn write_image(width: usize, height: usize, bytes: Vec<u8>) -> Result<(), Error> {
    ClipboardContext::new()?.write_image(width, height, bytes)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn can_include_dword_excludes(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0
}

/// 检测剪贴板是否带有密码管理器或系统隐私排除标记（如 Bitwarden / 1Password / KeePass）。
#[cfg(target_os = "windows")]
pub fn should_ignore_sensitive_clipboard() -> bool {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    fn register_format(name: &str) -> u32 {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
    }

    static EXCLUDE_MONITOR: OnceLock<u32> = OnceLock::new();
    static VIEWER_IGNORE: OnceLock<u32> = OnceLock::new();
    static CAN_INCLUDE_HISTORY: OnceLock<u32> = OnceLock::new();

    let exclude_fmt = *EXCLUDE_MONITOR
        .get_or_init(|| register_format("ExcludeClipboardContentFromMonitorProcessing"));
    if exclude_fmt != 0 && unsafe { IsClipboardFormatAvailable(exclude_fmt) } != 0 {
        return true;
    }

    let viewer_ignore_fmt =
        *VIEWER_IGNORE.get_or_init(|| register_format("Clipboard Viewer Ignore"));
    if viewer_ignore_fmt != 0 && unsafe { IsClipboardFormatAvailable(viewer_ignore_fmt) } != 0 {
        return true;
    }

    let can_include_fmt =
        *CAN_INCLUDE_HISTORY.get_or_init(|| register_format("CanIncludeInClipboardHistory"));
    if can_include_fmt == 0 || unsafe { IsClipboardFormatAvailable(can_include_fmt) } == 0 {
        return false;
    }

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    let mut opened = false;
    for _ in 0..3 {
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !opened {
        // 无法读取 CanIncludeInClipboardHistory 的具体值时，保守起见不记录疑似敏感内容。
        return true;
    }
    let _guard = ClipboardGuard;

    let handle = unsafe { GetClipboardData(can_include_fmt) };
    if handle.is_null() {
        return false;
    }
    let size = unsafe { GlobalSize(handle) };
    if size < 4 {
        return false;
    }
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), 4) };
    let excluded = can_include_dword_excludes(bytes);
    unsafe {
        GlobalUnlock(handle);
    }
    excluded
}

#[cfg(not(target_os = "windows"))]
pub fn should_ignore_sensitive_clipboard() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_transient_occupied_errors_until_success() {
        let mut attempts = 0;
        let result = retry_clipboard_op_with(4, Duration::ZERO, || {
            attempts += 1;
            if attempts < 3 {
                Err(Error::ClipboardOccupied)
            } else {
                Ok("ok")
            }
        });
        assert_eq!(result.expect("should succeed on third try"), "ok");
        assert_eq!(attempts, 3);
    }

    #[test]
    fn does_not_retry_non_retryable_errors() {
        let mut attempts = 0;
        let result: Result<(), Error> = retry_clipboard_op_with(4, Duration::ZERO, || {
            attempts += 1;
            Err(Error::ContentNotAvailable)
        });
        assert!(matches!(result, Err(Error::ContentNotAvailable)));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn can_include_dword_zero_excludes_clipboard_history() {
        assert!(can_include_dword_excludes(&0u32.to_ne_bytes()));
        assert!(!can_include_dword_excludes(&1u32.to_ne_bytes()));
        assert!(!can_include_dword_excludes(&[0, 0]));
    }
}
