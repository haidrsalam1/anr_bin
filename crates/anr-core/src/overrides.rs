//! `WINEDLLOVERRIDES`: merging ANR's entry into values and Steam launch options, and taking it out again.
use crate::error::{Error, Result};

/// The variable's name.
pub const VARIABLE: &str = "WINEDLLOVERRIDES";
/// Load order the official installer asks for.
pub const MODE: &str = "n,b";

fn unsupported(reason: impl Into<String>) -> Error {
    Error::ConfigUnsupported(reason.into())
}

fn entries(value: &str) -> impl Iterator<Item = (Vec<&str>, &str)> {
    value.split(';').filter(|e| !e.trim().is_empty()).map(|entry| {
        let (dlls, mode) = entry.split_once('=').unwrap_or((entry, ""));
        (dlls.split(',').map(str::trim).collect(), mode.trim())
    })
}

fn same_dll(a: &str, dll: &str) -> bool {
    a.trim_start_matches('*').trim_end_matches(".dll").eq_ignore_ascii_case(dll)
}

/// Whether a load order tries the native DLL first.
pub fn is_native_first(mode: &str) -> bool {
    let mode = mode.replace(' ', "").to_lowercase();
    matches!(mode.as_str(), "n" | "n,b" | "native" | "native,builtin")
}

/// Load order of `dll` (without extension) in an override value.
pub fn mode_of(value: &str, dll: &str) -> Option<String> {
    entries(value).find(|(dlls, _)| dlls.iter().any(|d| same_dll(d, dll))).map(|(_, mode)| mode.to_owned())
}

/// `value` with `dll` loaded native first. An existing different order is a conflict, not something to replace.
pub fn merge(value: &str, dll: &str) -> Result<String> {
    match mode_of(value, dll) {
        Some(mode) if is_native_first(&mode) => Ok(value.to_owned()),
        Some(mode) => Err(unsupported(format!("{dll} is already set to \"{mode}\", but ANR needs \"{MODE}\""))),
        None if value.trim().is_empty() => Ok(format!("{dll}={MODE}")),
        None => Ok(format!("{};{dll}={MODE}", value.trim_end_matches([';', ' ']))),
    }
}

/// `value` without a native-first order of `dll`.
pub fn remove(value: &str, dll: &str) -> String {
    if !mode_of(value, dll).is_some_and(|m| is_native_first(&m)) {
        return value.to_owned();
    }
    let kept: Vec<String> = entries(value)
        .filter_map(|(dlls, mode)| {
            let rest: Vec<_> = dlls.into_iter().filter(|d| !same_dll(d, dll)).collect();
            (!rest.is_empty()).then(|| format!("{}={mode}", rest.join(",")))
        })
        .collect();
    kept.join(";")
}

const COMMAND: &str = "%command%";

/// Where the variable is set in launch options.
struct Assignment {
    start: usize,
    end: usize,
    value: String,
}

/// Finds the assignment before `%command%`. Refuses anything beyond plain `NAME=value wrapper %command% args`.
fn analyse(options: &str) -> Result<Option<Assignment>> {
    let head_end = options.find(COMMAND).unwrap_or(options.len());
    let mut found = None;
    let mut quote = None;
    let mut word_start = 0;
    let mut previous = ' ';
    for (at, c) in options[..head_end].char_indices().chain([(head_end, ' ')]) {
        match quote {
            Some(q) if c == q && previous != '\\' => quote = None,
            Some(_) if at == head_end => return Err(unsupported("the launch options have an open quote")),
            Some(_) => {}
            None if matches!(c, '"' | '\'') && previous != '\\' => quote = Some(c),
            None if c == '#' && previous.is_whitespace() => {
                return Err(unsupported("the launch options contain a # comment before %command%"));
            }
            None if matches!(c, ';' | '|' | '&' | '`' | '(' | ')') => {
                return Err(unsupported("the launch options contain shell commands"));
            }
            None if c.is_whitespace() => {
                let word = &options[word_start..at];
                if let Some(raw) = word.strip_prefix(VARIABLE).and_then(|w| w.strip_prefix('=')) {
                    if found.is_some() {
                        return Err(unsupported(format!("{VARIABLE} is set more than once")));
                    }
                    found = Some(Assignment { start: word_start, end: at, value: unquote(raw)? });
                } else if word.contains(VARIABLE) {
                    return Err(unsupported(format!("{VARIABLE} is set in a form that is not supported")));
                }
                word_start = at + c.len_utf8();
            }
            None => {}
        }
        previous = c;
    }
    if found.is_some() && !options.contains(COMMAND) {
        return Err(unsupported(format!("{VARIABLE} is set without {COMMAND}, so it has no effect")));
    }
    Ok(found)
}

fn unquote(raw: &str) -> Result<String> {
    let inner = ['"', '\''].iter().find_map(|q| raw.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(raw);
    if inner.contains(['"', '\'', '$', '`', '\\']) {
        return Err(unsupported(format!("the value of {VARIABLE} is not plain text")));
    }
    Ok(inner.to_owned())
}

/// A starter in the launch options that deletes ANR's files whenever the game starts.
///
/// Seen with GOverlay 2.1.1: with its OptiScaler switch off, `bgmod` (also linked as `fgmod`) takes every `OptiScaler`
/// folder and `OptiScaler.ini` for its own leftovers and deletes them. With the switch on it installs its own.
fn deleting_wrapper(options: &str) -> Option<&'static str> {
    let head = options.split(COMMAND).next().unwrap_or(options);
    let mut words = head.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
    words.find_map(|word| ["bgmod", "fgmod"].into_iter().find(|w| word.rsplit('/').next() == Some(w)))
}

/// The override value set in Steam launch options.
pub fn value_in_options(options: &str) -> Result<Option<String>> {
    Ok(analyse(options)?.map(|a| a.value))
}

/// Steam launch options with ANR's override added; everything else is kept.
pub fn merge_options(options: &str, dll: &str) -> Result<String> {
    if let Some(name) = deleting_wrapper(options) {
        return Err(unsupported(format!(
            "the game starts through GOverlay's {name}, which deletes ANR's files at every start. Take it out of the \
             game's launch options. To show the frame rate, use mangohud %command% instead"
        )));
    }
    if let Some(found) = analyse(options)? {
        let value = merge(&found.value, dll)?;
        if value == found.value {
            return Ok(options.to_owned());
        }
        return Ok(format!("{}{VARIABLE}=\"{value}\"{}", &options[..found.start], &options[found.end..]));
    }
    let assignment = launch_prefix(dll);
    Ok(if options.contains(COMMAND) {
        format!("{assignment} {options}")
    } else {
        // Without %command% Steam appends the options to the game's command line.
        format!("{assignment} {COMMAND} {options}").trim_end().to_owned()
    })
}

/// Steam launch options without ANR's override.
pub fn remove_options(options: &str, dll: &str) -> Result<String> {
    let Some(found) = analyse(options)? else { return Ok(options.to_owned()) };
    let value = remove(&found.value, dll);
    if value == found.value {
        return Ok(options.to_owned());
    }
    let (before, after) = (&options[..found.start], &options[found.end..]);
    let result = if value.is_empty() {
        format!("{before}{}", after.trim_start())
    } else {
        format!("{before}{VARIABLE}=\"{value}\"{after}")
    };
    Ok(if result.trim() == COMMAND { String::new() } else { result })
}

/// `WINEDLLOVERRIDES="dxgi=n,b"`.
pub fn launch_prefix(dll: &str) -> String {
    format!("{VARIABLE}=\"{dll}={MODE}\"")
}

/// The full Steam launch option for `dll`, as the official installer prints it.
pub fn launch_line(dll: &str) -> String {
    format!("{} {COMMAND}", launch_prefix(dll))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starter_that_deletes_anr_is_refused() {
        for options in
            ["\"/home/a b/goverlay/bgmod/bgmod\" %command%", "~/fgmod/fgmod %command%", "A=1 bgmod %command%"]
        {
            let error = merge_options(options, "version").unwrap_err().to_string();
            assert!(error.contains("GOverlay"), "{options}: {error}");
            // Taking ANR's setting out must still work.
            assert_eq!(remove_options(options, "version").unwrap(), options);
        }
        for options in ["mangohud %command%", "%command% bgmod", "/opt/mybgmod/other %command%"] {
            assert!(merge_options(options, "version").is_ok(), "{options}");
        }
    }

    #[test]
    fn merges_values() {
        assert_eq!(merge("", "dxgi").unwrap(), "dxgi=n,b");
        assert_eq!(merge("d3d11=n;", "dxgi").unwrap(), "d3d11=n;dxgi=n,b");
        assert_eq!(merge("winmm,DXGI=n,b", "dxgi").unwrap(), "winmm,DXGI=n,b");
        assert!(merge("dxgi=b", "dxgi").is_err());
        assert!(merge("dxgi=", "dxgi").is_err());
    }

    #[test]
    fn removes_only_our_dll() {
        assert_eq!(remove("winmm,dxgi=n,b;x=d", "dxgi"), "winmm=n,b;x=d");
        assert_eq!(remove("dxgi=n,b", "dxgi"), "");
        assert_eq!(remove("dxgi=b", "dxgi"), "dxgi=b");
    }

    #[test]
    fn merges_launch_options() {
        let line = r#"WINEDLLOVERRIDES="dxgi=n,b" %command%"#;
        let cases = [
            ("", line.to_owned()),
            (line, line.to_owned()),
            ("-setfps 1000 -x", format!("{line} -setfps 1000 -x")),
            ("A=1 mangohud %command% -vulkan", r#"WINEDLLOVERRIDES="dxgi=n,b" A=1 mangohud %command% -vulkan"#.into()),
            (
                r#"A=1 WINEDLLOVERRIDES="winmm=n,b" %command%"#,
                r#"A=1 WINEDLLOVERRIDES="winmm=n,b;dxgi=n,b" %command%"#.into(),
            ),
            ("WINEDLLOVERRIDES=winmm=n,b %command%", r#"WINEDLLOVERRIDES="winmm=n,b;dxgi=n,b" %command%"#.into()),
            (r#""/a b/wrapper" %command%"#, r#"WINEDLLOVERRIDES="dxgi=n,b" "/a b/wrapper" %command%"#.into()),
        ];
        for (before, after) in cases {
            assert_eq!(merge_options(before, "dxgi").unwrap(), after);
            assert_eq!(merge_options(&after, "dxgi").unwrap(), after, "not idempotent");
        }
    }

    #[test]
    fn removing_restores_what_was_there() {
        for before in ["", "A=1 mangohud %command% -vulkan", r#"A=1 WINEDLLOVERRIDES="winmm=n,b" %command%"#] {
            let merged = merge_options(before, "dxgi").unwrap();
            assert_eq!(remove_options(&merged, "dxgi").unwrap(), before);
        }
    }

    #[test]
    fn refuses_scripts_and_odd_forms() {
        for options in [
            "/home/u/launch.sh # mangohud %command%",
            "cd /x; A=1 %command%",
            "env FOO='open %command%",
            r#"WINEDLLOVERRIDES="$X" %command%"#,
            "WINEDLLOVERRIDES=a=n WINEDLLOVERRIDES=b=n %command%",
            "export=1 'WINEDLLOVERRIDES=a=n' %command%",
            "WINEDLLOVERRIDES=winmm=n,b",
            r#"WINEDLLOVERRIDES="dxgi=b" %command%"#,
        ] {
            assert!(merge_options(options, "dxgi").is_err(), "{options}");
        }
    }
}
