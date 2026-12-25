use serde::{Deserialize, Serialize};

/// 主题类型枚举
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    System,
}

/// 应用设置结构
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: String,   // 全局快捷键
    pub theme: Theme,     // 主题 (强类型)
    pub keep_days: i32,   // 保留天数
    pub max_records: i32, // 最大记录数
    pub auto_start: bool, // 是否开机自启
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Z".to_string(),
            theme: Theme::System,
            keep_days: 1,
            max_records: 500,
            auto_start: false,
        }
    }
}
