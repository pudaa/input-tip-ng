//! 输入状态定义与配色/文字的固定映射。
//!
//! 六个状态与旧版一致：CN 中文、EN 英文、Caps 大写锁定、US 英文键盘、JP 日文、KR 韩文。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    Cn,
    En,
    Caps,
    Us,
    Jp,
    Kr,
}

/// 固定顺序的六个状态：托盘提示、设置页、诊断输出都按这个顺序走
pub const ALL: [InputState; 6] = [
    InputState::Cn,
    InputState::En,
    InputState::Caps,
    InputState::Us,
    InputState::Jp,
    InputState::Kr,
];

impl InputState {
    /// 配置键与日志里使用的短名
    pub fn key(self) -> &'static str {
        match self {
            InputState::Cn => "CN",
            InputState::En => "EN",
            InputState::Caps => "CAPS",
            InputState::Us => "US",
            InputState::Jp => "JP",
            InputState::Kr => "KR",
        }
    }

    pub fn from_key(key: &str) -> Option<InputState> {
        match key.to_ascii_uppercase().as_str() {
            "CN" => Some(InputState::Cn),
            "EN" => Some(InputState::En),
            "CAPS" => Some(InputState::Caps),
            "US" => Some(InputState::Us),
            "JP" => Some(InputState::Jp),
            "KR" => Some(InputState::Kr),
            _ => None,
        }
    }

    /// 按 [`ALL`] 的下标取状态（窗口消息里只传一个整数的场合用）
    pub fn from_index(index: usize) -> Option<InputState> {
        ALL.get(index).copied()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_round_trips_for_every_state() {
        for s in ALL {
            assert_eq!(InputState::from_key(s.key()), Some(s), "key() 应能被 from_key 解回: {}", s.key());
        }
    }

    #[test]
    fn from_key_ignores_case() {
        assert_eq!(InputState::from_key("cn"), Some(InputState::Cn));
        assert_eq!(InputState::from_key("Caps"), Some(InputState::Caps));
    }

    #[test]
    fn unknown_key_is_none() {
        assert_eq!(InputState::from_key("XX"), None);
        assert_eq!(InputState::from_key(""), None);
        // from_key 只做大小写归一，不裁空白
        assert_eq!(InputState::from_key(" kr "), None);
    }

    #[test]
    fn from_index_matches_all() {
        for (i, s) in ALL.iter().enumerate() {
            assert_eq!(InputState::from_index(i), Some(*s));
        }
        assert_eq!(InputState::from_index(ALL.len()), None);
    }
}
