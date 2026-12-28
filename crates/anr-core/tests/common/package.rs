//! Small stand-ins for ANR's packages. The scripts have the documented effects of the official ones, but delete nothing:
//! what they take away is moved into the extracted package, which is temporary. The official packages themselves are used
//! by the ignored test in `official.rs`.
use super::server::{Server, asset};
use anr_core::fsutil::sha256_bytes;
use anr_core::releases::Release;
use std::io::Write;
use zip::write::SimpleFileOptions;

pub const OPTISCALER: &str = "MZ OptiScaler.ini OptiDllPath";
pub const INI: &str = "[FrameGen]\nFGInput=auto\nFGNvngxReplacement=auto\n[Libraries]\nOptiDllPath=auto\n";

const FULL_INSTALL: &str = r#"#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd); game=${1:?}; proxy=${2:-dxgi.dll}
record="$game/OptiScaler/nr_fg_install.json"
if [ -e "$record" ]; then proxy=$(sed -n 's/.*"proxy": "\([^"]*\)".*/\1/p' "$record")
else
    mkdir -p "$game/OptiScaler/nr_fg_backup"; originals=""
    if [ -e "$game/$proxy" ]; then cp "$game/$proxy" "$game/OptiScaler/nr_fg_backup/"; originals="\"$proxy\": \"0\""; fi
    printf '{"originals": {%s}, "proxy": "%s"}\n' "$originals" "$proxy" > "$record"
fi
cp "$here/game/dxgi.dll" "$game/$proxy"
cp "$here/game/OptiScaler.ini" "$game/"
cp -R "$here/game/OptiScaler" "$game/"
#EXTRA
echo "Steam: Launch Options: WINEDLLOVERRIDES=\"${proxy%.dll}=n,b\" %command%"
"#;
const FULL_UNINSTALL: &str = r#"#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd); game=${1:?}; mkdir "$here/gone"
#EXTRA
proxy=$(sed -n 's/.*"proxy": "\([^"]*\)".*/\1/p' "$game/OptiScaler/nr_fg_install.json")
mv "$game/$proxy" "$here/gone/"
if [ -e "$game/OptiScaler/nr_fg_backup/$proxy" ]; then cp "$game/OptiScaler/nr_fg_backup/$proxy" "$game/$proxy"; fi
mv "$game/OptiScaler.ini" "$game/OptiScaler" "$here/gone/"
"#;
const ADDON_INSTALL: &str = r#"#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd); game=${1:?}; base="$game"
[ -e "$game/OptiScaler.ini" ] || { echo "no OptiScaler.ini"; exit 1; }
if [ -d "$game/OptiScaler" ]; then base="$game/OptiScaler"; fi
dest="$base/custom/Apex Neural Rendering FG"; mkdir -p "$dest"
cp -R "$here/Apex Neural Rendering FG/." "$dest/"
if [ ! -e "$dest/nr_fg_install.json" ]; then cp "$game/OptiScaler.ini" "$dest/before.ini"; echo '{}' > "$dest/nr_fg_install.json"; fi
sed -i -e 's/^FGInput=.*/FGInput=nvngxfg/' -e 's/^FGNvngxReplacement=.*/FGNvngxReplacement=Apex Neural Rendering FG/' "$game/OptiScaler.ini"
#EXTRA
echo "added"
"#;
const ADDON_UNINSTALL: &str = r#"#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd); game=${1:?}; mkdir "$here/gone"
#EXTRA
base="$game"; if [ -d "$game/OptiScaler" ]; then base="$game/OptiScaler"; fi
cp "$base/custom/Apex Neural Rendering FG/before.ini" "$game/OptiScaler.ini"
mv "$base/custom" "$here/gone/"
"#;

/// Shell lines added to the scripts to simulate failures.
#[derive(Default, Clone, Copy)]
pub struct Extra<'a> {
    pub install: &'a str,
    pub uninstall: &'a str,
}

fn zip(kind: &str, version: &str, extra: Extra<'_>) -> Vec<u8> {
    let dll = format!("provider {version}");
    let (base, scripts) = match kind {
        "full" => ("game/OptiScaler/custom/", [FULL_INSTALL, FULL_UNINSTALL]),
        _ => ("", [ADDON_INSTALL, ADDON_UNINSTALL]),
    };
    let provider = format!("{base}Apex Neural Rendering FG/dlssg/");
    let manifest = format!(
        r#"{{"version": "{version}", "kind": "{kind}", "signing": {{"files": {{"{provider}nvngx_dlssg.dll": "{}"}}}}}}"#,
        sha256_bytes(dll.as_bytes())
    );
    let mut files = vec![
        ("nr_fg_package.json".to_owned(), manifest),
        ("install.sh".into(), scripts[0].replace("#EXTRA", extra.install)),
        ("uninstall.sh".into(), scripts[1].replace("#EXTRA", extra.uninstall)),
        (format!("{provider}nvngx_dlssg.dll"), dll),
        (format!("{provider}nr_fg.ini"), "path = auto\n".into()),
    ];
    if kind == "full" {
        files.push(("game/dxgi.dll".into(), format!("{OPTISCALER} {version}")));
        files.push(("game/OptiScaler.ini".into(), INI.into()));
    }
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    for (name, content) in files {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Publishes a release with both packages on the server.
pub fn publish(server: &Server, version: &str, extra: Extra<'_>) -> Release {
    let mut sums = String::new();
    let mut assets = vec![];
    for kind in ["full", "addon"] {
        let name = format!("anr-fg-{version}-{kind}.zip");
        let data = zip(kind, version, extra);
        sums += &format!("{}  {name}\n", sha256_bytes(&data));
        assets.push(asset(server, &name, data.len()));
        server.put(&name, data);
    }
    let sums_name = "SHA256SUMS.txt";
    let mut list = asset(server, sums_name, sums.len());
    list.browser_download_url = list.browser_download_url.replace(sums_name, &format!("{version}-sums"));
    assets.push(list);
    server.put(&format!("{version}-sums"), sums.into_bytes());
    Release {
        tag_name: format!("FG-{version}"),
        name: None,
        prerelease: false,
        draft: false,
        published_at: Some(chrono::Utc::now()),
        body: None,
        assets,
    }
}
