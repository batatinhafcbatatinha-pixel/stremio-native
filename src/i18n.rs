//! Interface language: Portuguese (the text as written) or English, from
//! the system's language or the setting. The interface's text is translated
//! by Slint (@tr, translations bundled at build time); the app's own
//! messages use the same file through `tr`.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

const ENGLISH_PO: &str = include_str!("../translations/en/LC_MESSAGES/stremio-native.po");
static ENGLISH: AtomicBool = AtomicBool::new(false);

static TABLE: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse_po(ENGLISH_PO));

/// msgid → msgstr of a gettext file (only what this app writes: no plurals, no contexts).
pub fn parse_po(text: &str) -> HashMap<String, String> {
    let unquote = |line: &str| -> String {
        let inner = line.trim().trim_start_matches('"').trim_end_matches('"');
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    let mut table = HashMap::new();
    let (mut id, mut value, mut in_id, mut in_value) = (String::new(), String::new(), false, false);
    let mut flush = |id: &mut String, value: &mut String| {
        if !id.is_empty() && !value.is_empty() {
            table.insert(std::mem::take(id), std::mem::take(value));
        }
        id.clear();
        value.clear();
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("msgid ") {
            flush(&mut id, &mut value);
            id = unquote(rest);
            (in_id, in_value) = (true, false);
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            value = unquote(rest);
            (in_id, in_value) = (false, true);
        } else if line.starts_with('"') {
            if in_id {
                id.push_str(&unquote(line));
            } else if in_value {
                value.push_str(&unquote(line));
            }
        } else {
            in_id = false;
            in_value = false;
        }
    }
    flush(&mut id, &mut value);
    table
}

/// "pt" or "en": the setting, or else the system's language (Portuguese
/// for Portuguese systems, English for every other).
pub fn chosen(setting: &str) -> &'static str {
    match setting {
        "pt" => "pt",
        "en" => "en",
        _ => {
            let system = sys_locale::get_locale().unwrap_or_default().to_lowercase();
            if system.starts_with("pt") {
                "pt"
            } else {
                "en"
            }
        }
    }
}

/// Applies the language to the interface (also when changed in Settings).
pub fn apply(setting: &str) {
    let english = chosen(setting) == "en";
    ENGLISH.store(english, Ordering::Relaxed);
    let _ = slint::select_bundled_translation(if english { "en" } else { "" });
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// The app's message in the interface's language.
pub fn tr(text: &str) -> String {
    if english() {
        if let Some(found) = TABLE.get(text) {
            return found.clone();
        }
    }
    text.to_owned()
}

/// `tr` with "{}" filled in order.
pub fn trf(text: &str, values: &[&str]) -> String {
    let mut out = tr(text);
    for value in values {
        if let Some(at) = out.find("{}") {
            out.replace_range(at..at + 2, value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn po_files() {
        let table = super::parse_po("msgid \"\"\nmsgstr \"\"\n\"Language: en\\n\"\n\nmsgid \"Olá\"\nmsgstr \"Hello\"\n\nmsgid \"Linha\"\n\"s\"\nmsgstr \"Line\"\n\"s\"\n");
        assert_eq!(table.get("Olá").map(String::as_str), Some("Hello"));
        assert_eq!(table.get("Linhas").map(String::as_str), Some("Lines"));
        assert!(!table.contains_key(""));
    }
}
