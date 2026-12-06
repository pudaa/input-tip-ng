//! INI 解析与渲染。
//!
//! 为什么继续用 INI 见 `config` 模块文档。这里只做文本层面的事，
//! 不解释任何键的语义 —— 语义在 `rules`。

use super::rules::DEFAULT_ENTRIES;

#[derive(Debug, Clone, Default)]
pub struct Section {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct Ini {
    sections: Vec<Section>,
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        let mut ini = Ini::default();
        let mut current: Option<usize> = None;

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = line[1..line.len() - 1].trim().to_string();
                ini.sections.push(Section { name, entries: Vec::new() });
                current = Some(ini.sections.len() - 1);
                continue;
            }
            let Some(idx) = current else { continue };
            let Some((k, v)) = line.split_once('=') else { continue };
            ini.sections[idx].entries.push((k.trim().to_string(), unquote(v.trim())));
        }
        ini
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.sections.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push('[');
            out.push_str(&s.name);
            out.push_str("]\n");
            for (k, v) in &s.entries {
                out.push_str(k);
                out.push('=');
                out.push_str(v);
                out.push('\n');
            }
        }
        out
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(section))
            .and_then(|s| {
                s.entries
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.as_str())
            })
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        if let Some(s) = self.sections.iter_mut().find(|s| s.name.eq_ignore_ascii_case(section)) {
            if let Some(entry) = s.entries.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                entry.1 = value.to_string();
            } else {
                s.entries.push((key.to_string(), value.to_string()));
            }
            return;
        }
        self.sections.push(Section {
            name: section.to_string(),
            entries: vec![(key.to_string(), value.to_string())],
        });
    }
}

fn unquote(v: &str) -> String {
    let b = v.as_bytes();
    if b.len() >= 2 && b[0] == b'"' && b[b.len() - 1] == b'"' {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

pub(super) fn default_ini() -> Ini {
    let mut ini = Ini::default();
    for (section, key, value) in DEFAULT_ENTRIES {
        ini.set(section, key, value);
    }
    ini
}
#[cfg(test)]
mod tests {
    use super::*;

    // 典型的 config.ini 片段：注释、空行、含空格的键、带引号的值、大小写混用
    const SAMPLE: &str = r#"
; 注释行（分号）
# 注释行（井号）
[app]
language=zh-CN
Poll_Ms = 20

[Symbol]
size="11"
sum=0x87CEFA
"#;

    #[test]
    fn parse_reads_sections_and_keys() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.sections().len(), 2);
        assert_eq!(ini.get("app", "language"), Some("zh-CN"));
        // 值两端的空白被裁掉
        assert_eq!(ini.get("app", "Poll_Ms"), Some("20"));
    }

    #[test]
    fn get_ignores_case_for_section_and_key() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.get("APP", "poll_ms"), Some("20"));
        assert_eq!(ini.get("symbol", "SIZE"), Some("11"));
    }

    #[test]
    fn missing_keys_are_none_not_empty() {
        let ini = Ini::parse(SAMPLE);
        // 调用方靠 None 区分「没配」与「配了空值」
        assert_eq!(ini.get("app", "nope"), None);
        assert_eq!(ini.get("nosuch", "language"), None);
    }

    #[test]
    fn quoted_values_are_unwrapped() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.get("symbol", "size"), Some("11"));
    }

    #[test]
    fn keys_before_any_section_are_ignored() {
        let ini = Ini::parse(r#"
orphan=1
[app]
language=zh-CN
"#);
        assert_eq!(ini.get("app", "language"), Some("zh-CN"));
        // 第一节之前没有归属，解析器直接丢弃
        assert_eq!(ini.sections().len(), 1);
    }

    #[test]
    fn render_round_trips_through_parse() {
        let ini = Ini::parse(SAMPLE);
        let again = Ini::parse(&ini.render());
        assert_eq!(again.get("app", "poll_ms"), Some("20"));
        assert_eq!(again.get("symbol", "sum"), Some("0x87CEFA"));
    }

    #[test]
    fn set_replaces_existing_key() {
        let mut ini = Ini::parse(SAMPLE);
        ini.set("app", "language", "en-US");
        assert_eq!(ini.get("app", "language"), Some("en-US"));
        // 旧键被替换，而不是重复追加一行
        assert_eq!(ini.render().matches("language=").count(), 1);
    }

    #[test]
    fn set_appends_key_and_creates_section() {
        let mut ini = Ini::parse(SAMPLE);
        ini.set("app", "anim", "6");
        assert_eq!(ini.get("app", "anim"), Some("6"));
        ini.set("rules", "hide", "a.exe,b.exe");
        assert_eq!(ini.get("rules", "hide"), Some("a.exe,b.exe"));
        assert_eq!(ini.sections().len(), 3);
    }
}
