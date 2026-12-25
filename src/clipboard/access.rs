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
}
