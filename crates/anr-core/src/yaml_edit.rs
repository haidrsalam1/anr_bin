//! Changes one string in a block-style YAML mapping and leaves all other bytes alone.
//!
//! Lutris and Bottles write with PyYAML. Writing the whole document from Rust could change how PyYAML reads some
//! scalars (a quoted date would come back as a timestamp), so only the lines concerned are edited. The result is parsed
//! and must equal the old document with exactly the requested change; anything we do not understand is an error.
use serde_yaml_ng::{Mapping, Value};
use std::ops::Range;

/// Parses a document. An empty one is an empty mapping.
pub fn parse(text: &str) -> Result<Value, String> {
    match serde_yaml_ng::from_str(text).map_err(|e| e.to_string())? {
        Value::Null => Ok(Value::Mapping(Mapping::new())),
        value @ Value::Mapping(_) => Ok(value),
        _ => Err("the document is not a mapping".into()),
    }
}

/// Value at `path`.
pub fn get<'a>(doc: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(doc, |value, key| value.as_mapping()?.iter().find(|(k, _)| key_text(k) == *key).map(|(_, v)| v))
}

/// Text of a key, which YAML may read as a number.
pub fn key_text(key: &Value) -> String {
    match key {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

struct Line {
    span: Range<usize>,
    indent: usize,
    key: String,
    /// Position of the text after `key:`.
    rest: Range<usize>,
}

/// The key at the start of a mapping line, and the offset behind its colon.
fn split_key(content: &str) -> Option<(String, usize)> {
    if let Some(quote) = content.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let close = content[1..].find(quote)? + 1;
        let raw = &content[1..close];
        let colon = content[close + 1..].starts_with(':');
        return (colon && !raw.contains('\\')).then(|| (raw.into(), close + 2));
    }
    let colon = content.find(": ").or_else(|| content.ends_with(':').then(|| content.len() - 1))?;
    Some((content[..colon].trim_end().into(), colon + 1))
}

/// The mapping lines directly inside the block that spans `range`.
fn children(text: &str, range: Range<usize>) -> Vec<Line> {
    let mut lines: Vec<Line> = vec![];
    let mut indent = None;
    let mut at = range.start;
    for raw in text[range].split_inclusive('\n') {
        let span = at..at + raw.len();
        at = span.end;
        let line = raw.trim_end_matches(['\n', '\r']);
        let content = line.trim_start_matches(' ');
        if content.is_empty() || content.starts_with('#') || line.starts_with("---") {
            continue;
        }
        let depth = line.len() - content.len();
        if depth == *indent.get_or_insert(depth)
            && !content.starts_with("- ")
            && let Some((key, offset)) = split_key(content)
        {
            let rest = span.start + depth + offset..span.start + line.len();
            lines.push(Line { span, indent: depth, key, rest });
            continue;
        }
        // Belongs to the value of the line before.
        if let Some(last) = lines.last_mut() {
            last.span.end = span.end;
        }
    }
    lines
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Sets (`Some`) or removes (`None`) the string at `path`. Mappings that removal leaves empty become `{}`.
pub fn edit(text: &str, path: &[&str], value: Option<&str>) -> Result<String, String> {
    if value.is_some_and(|v| v.contains(['\n', '\r'])) || path.iter().any(|k| k.contains(['\n', '\r'])) {
        return Err("line breaks are not supported".into());
    }
    let before = parse(text)?;
    let mut expected = before.clone();
    apply(&mut expected, path, value)?;
    if expected == before {
        return Ok(text.to_owned());
    }
    let result = edit_text(text, path, value)?;
    if parse(&result)? != expected {
        return Err("the file's layout is not supported".into());
    }
    Ok(result)
}

/// The same change on the parsed document, as the reference for the text edit.
fn apply(doc: &mut Value, path: &[&str], value: Option<&str>) -> Result<(), String> {
    let (last, parents) = path.split_last().ok_or("empty path")?;
    let mut current = doc;
    for key in parents {
        let map = current.as_mapping_mut().ok_or("a parent is not a mapping")?;
        let known = map.keys().find(|k| key_text(k) == *key).cloned();
        if known.is_none() && value.is_none() {
            return Ok(());
        }
        let key = known.unwrap_or_else(|| Value::String((*key).into()));
        current = map.entry(key).or_insert(Value::Null);
        if current.is_null() {
            if value.is_none() {
                return Ok(());
            }
            *current = Value::Mapping(Mapping::new());
        }
    }
    let map = current.as_mapping_mut().ok_or("the parent is not a mapping")?;
    match value {
        Some(value) => {
            let known = map.keys().find(|k| key_text(k) == *last).cloned();
            map.insert(known.unwrap_or_else(|| Value::String((*last).into())), Value::String(value.into()));
        }
        None => map.retain(|k, _| key_text(k) != *last),
    }
    Ok(())
}

fn edit_text(text: &str, path: &[&str], value: Option<&str>) -> Result<String, String> {
    let mut range = 0..text.len();
    let mut indent = 0;
    for (depth, key) in path.iter().enumerate() {
        let lines = children(text, range.clone());
        indent = lines.first().map_or(indent, |l| l.indent);
        let found = lines.iter().find(|l| l.key == *key);
        let is_last = depth + 1 == path.len();
        let Some(line) = found else {
            let value = value.ok_or("the key was not found")?;
            let mut result = text.to_owned();
            let missing = render(&path[depth..], indent, value);
            let end = range.end;
            let newline = if end > 0 && !text[..end].ends_with('\n') { "\n" } else { "" };
            result.insert_str(end, &format!("{newline}{missing}"));
            return Ok(result);
        };
        let rest = text[line.rest.clone()].trim();
        let mut result = text.to_owned();
        let body = text[line.span.start..line.rest.end].len() + line.span.start;
        if is_last {
            match value {
                Some(value) => {
                    let end = line.span.end - (text[..line.span.end].ends_with('\n') as usize);
                    result.replace_range(line.rest.start..end.max(line.rest.end), &format!(" {}", quote(value)));
                }
                None if lines.len() == 1 && depth > 0 => {
                    // The last child: its parent must stay a mapping.
                    let parent_end = text[..range.start].trim_end().len();
                    result.replace_range(parent_end..line.span.end, " {}\n");
                }
                None => result.replace_range(line.span.clone(), ""),
            }
            return Ok(result);
        }
        if matches!(rest, "{}" | "null" | "~") || (rest.is_empty() && text[body..line.span.end].trim().is_empty()) {
            let value = value.ok_or("the key was not found")?;
            let tail = if text[..line.span.end].ends_with('\n') { "" } else { "\n" };
            result.insert_str(line.span.end, &format!("{tail}{}", render(&path[depth + 1..], line.indent + 2, value)));
            result.replace_range(line.rest.clone(), "");
            return Ok(result);
        }
        if !rest.is_empty() {
            return Err(format!("{key:?} is written in a style that is not supported"));
        }
        indent = line.indent + 2;
        range = text[..line.span.end][line.rest.end..].find('\n').map_or(line.span.end, |n| line.rest.end + n + 1)
            ..line.span.end;
    }
    Err("empty path".into())
}

fn render(path: &[&str], indent: usize, value: &str) -> String {
    let mut out = String::new();
    for (n, key) in path.iter().enumerate() {
        let plain = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let key = if plain && key.parse::<f64>().is_err() { (*key).to_owned() } else { quote(key) };
        out += &format!("{}{key}:", " ".repeat(indent + 2 * n));
        out += &if n + 1 == path.len() { format!(" {}\n", quote(value)) } else { "\n".into() };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str, path: &[&str], value: &str) -> String {
        edit(text, path, Some(value)).unwrap()
    }

    #[test]
    fn creates_missing_levels() {
        assert_eq!(
            set("game:\n  exe: /a b/x.exe\n", &["wine", "overrides", "dxgi"], "n,b"),
            "game:\n  exe: /a b/x.exe\nwine:\n  overrides:\n    dxgi: 'n,b'\n"
        );
        assert_eq!(set("", &["a", "b"], "1"), "a:\n  b: '1'\n");
        assert_eq!(set("wine:\n  esync: true", &["wine", "v"], "x"), "wine:\n  esync: true\n  v: 'x'\n");
    }

    #[test]
    fn fills_empty_mappings_and_keeps_neighbours() {
        let text = "Creation_Date: '2025-11-08 01:34:00'\nPrograms:\n    id-1:\n        environment: {}\n        name: Game\n    id-2:\n        name: Other\nZ: yes\n";
        let new = set(text, &["Programs", "id-1", "environment", "W"], "dxgi=n,b");
        assert_eq!(new, text.replace("environment: {}\n", "environment:\n          W: 'dxgi=n,b'\n"));
        let undone = edit(&new, &["Programs", "id-1", "environment", "W"], None).unwrap();
        assert_eq!(undone, text);
        let other = set(text, &["Programs", "id-2", "environment", "W"], "x");
        assert!(other.contains("        name: Other\n        environment:\n          W: 'x'\nZ: yes\n"), "{other}");
    }

    #[test]
    fn replaces_and_removes_one_of_several() {
        let text = "wine:\n  overrides:\n    d3d11: n,b\n    dxgi: b\n  version: x\n";
        let path = ["wine", "overrides", "dxgi"];
        assert_eq!(set(text, &path, "n,b"), text.replace("dxgi: b", "dxgi: 'n,b'"));
        assert_eq!(edit(text, &path, None).unwrap(), text.replace("    dxgi: b\n", ""));
        assert_eq!(edit(text, &["wine", "none", "x"], None).unwrap(), text);
    }

    #[test]
    fn handles_multi_line_values_and_lists() {
        let text = "a:\n  long: one\n    two\n  list:\n  - x: 1\n  - y\n  env:\n    K: v\nb: 1\n";
        assert_eq!(set(text, &["a", "env", "K"], "w"), text.replace("K: v", "K: 'w'"));
        assert_eq!(set(text, &["a", "long"], "s"), text.replace("long: one\n    two", "long: 's'"));
    }

    #[test]
    fn refuses_what_it_does_not_understand() {
        assert!(edit("a: {b: 1}\n", &["a", "c"], Some("x")).is_err());
        assert!(edit("- a\n", &["a"], Some("x")).is_err());
        assert!(edit("a: &x {}\nb: *x\n", &["b", "c"], Some("x")).is_err());
        assert!(edit("a: text\n", &["a", "c"], Some("x")).is_err());
    }
}
