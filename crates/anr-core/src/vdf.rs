//! Valve's text KeyValues format, with positions so that one value can be changed without touching the rest.
use std::ops::Range;

/// A parsed document or block: its entries in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    /// Entries, in file order. Keys may repeat.
    pub entries: Vec<Entry>,
    /// Position of the closing brace, or the end of the text for the document.
    end: usize,
}

/// One key with its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Unescaped key.
    pub key: String,
    /// Value.
    pub value: Value,
    span: Range<usize>,
}

/// A string or a nested block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Unescaped string and the position of its raw form, quotes included.
    Text(String, Range<usize>),
    /// Nested block.
    Block(Block),
}

impl Block {
    /// Value of `key`, ignoring case as Steam does.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|e| e.key.eq_ignore_ascii_case(key)).map(|e| &e.value)
    }
    /// Text at `path`.
    pub fn text(&self, path: &[&str]) -> Option<&str> {
        let (last, parents) = path.split_last()?;
        match self.block(parents)?.get(last)? {
            Value::Text(text, _) => Some(text),
            Value::Block(_) => None,
        }
    }
    /// Block at `path`.
    pub fn block(&self, path: &[&str]) -> Option<&Block> {
        path.iter().try_fold(self, |block, key| match block.get(key)? {
            Value::Block(inner) => Some(inner),
            Value::Text(..) => None,
        })
    }
    /// The nested blocks with their keys.
    pub fn blocks(&self) -> impl Iterator<Item = (&str, &Block)> {
        self.entries.iter().filter_map(|e| match &e.value {
            Value::Block(b) => Some((e.key.as_str(), b)),
            Value::Text(..) => None,
        })
    }
    /// All strings with their full path, for comparing documents.
    fn flatten(&self, prefix: &str, out: &mut Vec<(String, String)>) {
        for entry in &self.entries {
            let path = format!("{prefix}\u{1f}{}", entry.key.to_lowercase());
            match &entry.value {
                Value::Text(text, _) => out.push((path, text.clone())),
                Value::Block(block) => {
                    out.push((path.clone(), "{".into()));
                    block.flatten(&path, out);
                }
            }
        }
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

struct Lexer<'a> {
    text: &'a str,
    at: usize,
}

impl Lexer<'_> {
    fn next(&mut self) -> Result<Option<(Token, Range<usize>)>, String> {
        let bytes = self.text.as_bytes();
        loop {
            while self.at < bytes.len() && (bytes[self.at].is_ascii_whitespace() || bytes[self.at] == 0) {
                self.at += 1;
            }
            if self.text[self.at..].starts_with("//") {
                self.at = self.text[self.at..].find('\n').map_or(bytes.len(), |n| self.at + n);
            } else {
                break;
            }
        }
        let start = self.at;
        let Some(first) = bytes.get(start) else { return Ok(None) };
        let token = match first {
            b'{' | b'}' => {
                self.at += 1;
                if *first == b'{' { Token::Open } else { Token::Close }
            }
            b'"' => {
                let mut text = String::new();
                let mut chars = self.text[start + 1..].char_indices();
                loop {
                    match chars.next() {
                        None => return Err(format!("unterminated string at byte {start}")),
                        Some((n, '"')) => {
                            self.at = start + 1 + n + 1;
                            break;
                        }
                        Some((_, '\\')) => match chars.next() {
                            Some((_, 'n')) => text.push('\n'),
                            Some((_, 't')) => text.push('\t'),
                            Some((_, c @ ('"' | '\\'))) => text.push(c),
                            Some((_, c)) => text.extend(['\\', c]),
                            None => return Err("text ends inside an escape".into()),
                        },
                        Some((_, c)) => text.push(c),
                    }
                }
                Token::Text(text)
            }
            _ => {
                let rest = &self.text[start..];
                let len =
                    rest.find(|c: char| c.is_ascii_whitespace() || matches!(c, '{' | '}' | '"')).unwrap_or(rest.len());
                self.at += len;
                Token::Text(rest[..len].into())
            }
        };
        Ok(Some((token, start..self.at)))
    }
}

/// Parses a document.
pub fn parse(text: &str) -> Result<Block, String> {
    block(&mut Lexer { text, at: 0 }, 0)
}

fn block(lexer: &mut Lexer<'_>, depth: usize) -> Result<Block, String> {
    if depth > 64 {
        return Err("nested too deeply".into());
    }
    let mut entries = vec![];
    loop {
        let (key, key_span) = match lexer.next()? {
            None if depth == 0 => return Ok(Block { entries, end: lexer.text.len() }),
            None => return Err("a block is not closed".into()),
            Some((Token::Close, span)) if depth > 0 => return Ok(Block { entries, end: span.start }),
            Some((Token::Text(key), span)) => (key, span),
            Some((_, span)) => return Err(format!("unexpected brace at byte {}", span.start)),
        };
        let value = match lexer.next()? {
            Some((Token::Text(text), span)) => Value::Text(text, span),
            Some((Token::Open, _)) => Value::Block(block(lexer, depth + 1)?),
            _ => return Err(format!("key {key:?} has no value")),
        };
        entries.push(Entry { key, value, span: key_span.start..lexer.at });
    }
}

fn quote(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t");
    format!("\"{escaped}\"")
}

/// Sets (`Some`) or removes (`None`) the string at `path`, creating missing blocks. Everything else keeps its bytes;
/// the result is parsed again and compared before it is returned.
pub fn edit(text: &str, path: &[&str], value: Option<&str>) -> Result<String, String> {
    let before = parse(text)?;
    let (last, _) = path.split_last().ok_or("empty path")?;
    let mut parent = &before;
    let mut depth = 0;
    for key in &path[..path.len() - 1] {
        match parent.get(key) {
            Some(Value::Block(inner)) => parent = inner,
            Some(Value::Text(..)) => return Err(format!("{key:?} is not a block")),
            None => break,
        }
        depth += 1;
    }
    let missing = &path[depth..path.len() - 1];
    let existing =
        if missing.is_empty() { parent.entries.iter().find(|e| e.key.eq_ignore_ascii_case(last)) } else { None };
    let mut result = text.to_owned();
    match (existing, value) {
        (None, None) => return Ok(result),
        (Some(Entry { value: Value::Block(_), .. }), _) => return Err(format!("{last:?} is a block")),
        (Some(Entry { value: Value::Text(_, span), .. }), Some(new)) => {
            result.replace_range(span.clone(), &quote(new));
        }
        (Some(entry), None) => {
            let start = text[..entry.span.start].rfind('\n').map_or(0, |n| n + 1);
            let end = text[entry.span.end..].find('\n').map_or(text.len(), |n| entry.span.end + n + 1);
            let alone = text[start..entry.span.start].trim().is_empty() && text[entry.span.end..end].trim().is_empty();
            result.replace_range(if alone { start..end } else { entry.span.clone() }, "");
        }
        (None, Some(new)) => {
            if depth == 0 && !missing.is_empty() && !before.entries.is_empty() {
                return Err(format!("no top-level block {:?}", path[0]));
            }
            let line = text[..parent.end].rfind('\n').map_or(0, |n| n + 1);
            let own_line = text[line..parent.end].trim().is_empty();
            let mut addition = if own_line { String::new() } else { "\n".into() };
            for (n, key) in missing.iter().enumerate() {
                let tabs = "\t".repeat(depth + n);
                addition += &format!("{tabs}{}\n{tabs}{{\n", quote(key));
            }
            addition += &format!("{}{}\t\t{}\n", "\t".repeat(path.len() - 1), quote(last), quote(new));
            for n in (0..missing.len()).rev() {
                addition += &format!("{}}}\n", "\t".repeat(depth + n));
            }
            result.insert_str(if own_line { line } else { parent.end }, &addition);
        }
    }
    verify(&before, &result, path, value)?;
    Ok(result)
}

fn verify(before: &Block, result: &str, path: &[&str], value: Option<&str>) -> Result<(), String> {
    let after = parse(result)?;
    if after.text(path) != value {
        return Err("the edit did not take effect".into());
    }
    let (mut old, mut new) = (vec![], vec![]);
    before.flatten("", &mut old);
    after.flatten("", &mut new);
    // Only the edited path and blocks created on the way to it may differ.
    let full = path.iter().map(|p| format!("\u{1f}{}", p.to_lowercase())).collect::<String>();
    let unrelated = |list: Vec<(String, String)>| -> Vec<_> {
        list.into_iter().filter(|(p, v)| *p != full && !(v == "{" && full.starts_with(&format!("{p}\u{1f}")))).collect()
    };
    if unrelated(old) != unrelated(new) {
        return Err("the edit would change unrelated settings".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\"Root\"\n{\n\t\"Apps\"\n\t{\n\t\t\"10\"\n\t\t{\n\t\t\t\"LaunchOptions\"\t\t\"-a \\\"b\\\" C:\\\\x\"\n\t\t\t\"Other\"\t\t\"1\"\n\t\t}\n\t\t\"20\"\n\t\t{\n\t\t}\n\t}\n}\n";

    #[test]
    fn reads_escapes_and_ignores_key_case() {
        let doc = parse(DOC).unwrap();
        assert_eq!(doc.text(&["root", "apps", "10", "launchoptions"]), Some("-a \"b\" C:\\x"));
        assert!(doc.block(&["Root", "Apps", "20"]).unwrap().entries.is_empty());
    }

    #[test]
    fn edits_only_the_value() {
        let path = ["Root", "apps", "10", "LaunchOptions"];
        let new = edit(DOC, &path, Some("X=\"1\" %command%")).unwrap();
        assert_eq!(new, DOC.replace(r#""-a \"b\" C:\\x""#, r#""X=\"1\" %command%""#));
        assert_eq!(edit(&new, &path, Some("-a \"b\" C:\\x")).unwrap(), DOC);
    }

    #[test]
    fn adds_and_removes() {
        for app in ["20", "30"] {
            let path = ["Root", "Apps", app, "LaunchOptions"];
            let added = edit(DOC, &path, Some("v")).unwrap();
            assert_eq!(parse(&added).unwrap().text(&path), Some("v"));
            assert_eq!(parse(&edit(&added, &path, None).unwrap()).unwrap().text(&path), None);
        }
        let path = ["Root", "Apps", "20", "LaunchOptions"];
        assert_eq!(edit(&edit(DOC, &path, Some("v")).unwrap(), &path, None).unwrap(), DOC);
    }

    #[test]
    fn rejects_damaged_input() {
        for bad in ["\"a\"", "\"a\" {", "}", "\"a\" \"b", "{ }"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(edit(DOC, &["Root", "Apps"], Some("x")).is_err());
        assert!(edit(DOC, &["Elsewhere", "x"], Some("x")).is_err());
    }

    #[test]
    fn agrees_with_an_independent_parser() {
        let theirs = keyvalues_parser::parse(DOC).unwrap();
        assert_eq!(theirs.key, "Root");
        let new = edit(DOC, &["Root", "Apps", "30", "LaunchOptions"], Some("a \"q\"")).unwrap();
        let theirs = keyvalues_parser::parse(&new).unwrap();
        let apps = &theirs.value.unwrap_obj()["Apps"][0].clone().unwrap_obj();
        assert_eq!(apps["30"][0].clone().unwrap_obj()["LaunchOptions"][0].clone().unwrap_str(), "a \"q\"");
    }
}
