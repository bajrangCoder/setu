//! Bulk key-value text format for editing headers, params, form fields,
//! and environment variables as plain text instead of a table.
//!
//! Format (Java-properties / Postman style):
//! - One entry per line: `key: value` (or `key=value`)
//! - Disabled entries are commented with `#`: `# key: value`
//! - Empty lines are ignored
//! - Legacy `// key: value` disabled lines are still accepted when parsing

use std::sync::Once;

use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};

/// Language name registered with gpui-component's highlighter.
/// Uses the tree-sitter-properties grammar (key / separator / value / comments).
pub const BULK_KV_LANGUAGE: &str = "kv";

/// Hint text shown above the bulk editor.
pub const BULK_KV_HINT: &str = "key: value · Prefix with # to disable";

static REGISTER_LANGUAGE: Once = Once::new();

/// Register the bulk key-value tree-sitter grammar once at app startup.
pub fn register_bulk_kv_language() {
    REGISTER_LANGUAGE.call_once(|| {
        LanguageRegistry::singleton().register(
            BULK_KV_LANGUAGE,
            &LanguageConfig::new(
                BULK_KV_LANGUAGE,
                tree_sitter_properties::LANGUAGE.into(),
                vec![],
                tree_sitter_properties::HIGHLIGHTS_QUERY,
                "",
                "",
            ),
        );
    });
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BulkKvEntry {
    pub key: String,
    pub value: String,
    pub enabled: bool,
}

/// Serialize entries to bulk-edit text (`key: value`).
pub fn serialize_bulk_kv<'a>(entries: impl IntoIterator<Item = &'a BulkKvEntry>) -> String {
    entries
        .into_iter()
        .map(|entry| {
            let line = format_kv_line(&entry.key, &entry.value);
            if entry.enabled {
                line
            } else {
                format!("# {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse bulk-edit text into entries.
///
/// Empty keys are kept so users can stage incomplete lines while editing;
/// callers may filter them when applying to the underlying model.
pub fn parse_bulk_kv(text: &str) -> Vec<BulkKvEntry> {
    text.lines()
        .filter_map(|raw| {
            let line = raw.trim();
            if line.is_empty() {
                return None;
            }

            let (enabled, content) = strip_disabled_prefix(line)?;
            let (key, value) = split_key_value(content);
            Some(BulkKvEntry {
                key,
                value,
                enabled,
            })
        })
        .collect()
}

/// Upsert a single key/value into bulk text without re-serializing the buffer.
///
/// Preserves blank lines and comment-only lines. When a matching key is found
/// (optionally case-insensitive), that line is replaced with an **enabled**
/// `key: value` entry. If no match exists, a new line is appended.
pub fn upsert_bulk_kv_line(text: &str, key: &str, value: &str, case_insensitive: bool) -> String {
    let has_trailing_newline = text.ends_with('\n');
    let mut lines: Vec<String> = if text.is_empty() {
        Vec::new()
    } else {
        text.lines().map(|line| line.to_string()).collect()
    };

    let mut found = false;
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((_enabled, content)) = strip_disabled_prefix(trimmed) else {
            // Bare `#` / `//` comment line — leave untouched.
            continue;
        };
        let (parsed_key, _) = split_key_value(content);
        if keys_equal(&parsed_key, key, case_insensitive) {
            *line = format_kv_line(key, value);
            found = true;
            break;
        }
    }

    if !found {
        lines.push(format_kv_line(key, value));
    }

    let mut out = lines.join("\n");
    if has_trailing_newline && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn keys_equal(a: &str, b: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Returns `(enabled, content)` or `None` if the line is a bare comment.
fn strip_disabled_prefix(line: &str) -> Option<(bool, &str)> {
    if let Some(rest) = line.strip_prefix('#') {
        let rest = rest.trim();
        if rest.is_empty() {
            return None;
        }
        // Properties also uses `!` for comments; `# key: value` is our disabled form.
        return Some((false, rest));
    }

    if let Some(rest) = line.strip_prefix('!') {
        let rest = rest.trim();
        if rest.is_empty() {
            return None;
        }
        return Some((false, rest));
    }

    if let Some(rest) = line.strip_prefix("//") {
        let rest = rest.trim();
        if rest.is_empty() {
            return None;
        }
        return Some((false, rest));
    }

    Some((true, line))
}

fn format_kv_line(key: &str, value: &str) -> String {
    if value.is_empty() {
        format!("{key}:")
    } else {
        format!("{key}: {value}")
    }
}

fn split_key_value(content: &str) -> (String, String) {
    // Prefer `:` (Postman / properties style). Fall back to `=` so both work.
    // For URLs after `=`, prefer `=` when present; for `key: https://…` keep first `:`.
    let separator_index = if let Some(idx) = content.find(':') {
        // If the first colon is part of a scheme after `=`, prefer `=`.
        if let Some(eq) = content.find('=') {
            if eq < idx {
                Some((eq, 1))
            } else {
                Some((idx, 1))
            }
        } else {
            Some((idx, 1))
        }
    } else {
        content.find('=').map(|i| (i, 1))
    };

    match separator_index {
        Some((idx, sep_len)) => {
            let key = content[..idx].trim().to_string();
            let value = unquote_value(content[idx + sep_len..].trim());
            (key, value)
        }
        None => (content.trim().to_string(), String::new()),
    }
}

fn unquote_value(value: &str) -> String {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            return value[1..value.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
                .replace("\\'", "'");
        }
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, value: &str, enabled: bool) -> BulkKvEntry {
        BulkKvEntry {
            key: key.to_string(),
            value: value.to_string(),
            enabled,
        }
    }

    #[test]
    fn serializes_enabled_and_disabled() {
        let entries = vec![
            entry("Accept", "application/json", true),
            entry("Authorization", "Bearer token", false),
        ];
        let text = serialize_bulk_kv(&entries);
        assert_eq!(
            text,
            "Accept: application/json\n# Authorization: Bearer token"
        );
    }

    #[test]
    fn parses_colon_equals_and_comment_styles() {
        let text = "foo: bar\nbaz=qux\n# off: 1\n! bang: 2\n// legacy: 3\n\n#\nonly-key\n";
        let entries = parse_bulk_kv(text);
        assert_eq!(
            entries,
            vec![
                entry("foo", "bar", true),
                entry("baz", "qux", true),
                entry("off", "1", false),
                entry("bang", "2", false),
                entry("legacy", "3", false),
                entry("only-key", "", true),
            ]
        );
    }

    #[test]
    fn round_trips() {
        let entries = vec![
            entry("Content-Type", "text/plain", true),
            entry("X-Disabled", "yes", false),
            entry("empty", "", true),
        ];
        let parsed = parse_bulk_kv(&serialize_bulk_kv(&entries));
        assert_eq!(parsed, entries);
    }

    #[test]
    fn keeps_colons_in_value() {
        let entries = parse_bulk_kv("url: https://example.com:8080/path");
        assert_eq!(
            entries,
            vec![entry("url", "https://example.com:8080/path", true)]
        );
    }

    #[test]
    fn equals_form_keeps_url_colons() {
        let entries = parse_bulk_kv("url=https://example.com:8080/path");
        assert_eq!(
            entries,
            vec![entry("url", "https://example.com:8080/path", true)]
        );
    }

    #[test]
    fn upsert_preserves_blank_and_comment_lines() {
        let text = "Accept: */*\n\n# keep this note\n\n# Content-Type: text/plain\nX-Custom: 1\n";
        let updated = upsert_bulk_kv_line(text, "Content-Type", "application/json", true);
        assert_eq!(
            updated,
            "Accept: */*\n\n# keep this note\n\nContent-Type: application/json\nX-Custom: 1\n"
        );
    }

    #[test]
    fn upsert_appends_when_missing() {
        let text = "Accept: */*\n\n# note\n";
        let updated = upsert_bulk_kv_line(text, "Content-Type", "application/json", true);
        assert_eq!(
            updated,
            "Accept: */*\n\n# note\nContent-Type: application/json\n"
        );
    }

    #[test]
    fn upsert_matches_case_insensitively() {
        let text = "content-type: text/plain\n";
        let updated = upsert_bulk_kv_line(text, "Content-Type", "application/json", true);
        assert_eq!(updated, "Content-Type: application/json\n");
    }
}
