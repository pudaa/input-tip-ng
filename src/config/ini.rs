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
