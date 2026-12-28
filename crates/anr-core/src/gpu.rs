//! Graphics cards and whether ANR officially supports them.
use crate::paths::Paths;
use regex::Regex;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

/// Whether the card is on ANR's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Support {
    /// The model is known and not on the list.
    NotListed,
    /// The model could not be determined.
    Unknown,
    /// On the list.
    Listed,
}

/// A graphics card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    /// NVIDIA, AMD or Intel.
    pub vendor: String,
    /// Model name, or the PCI ids if it is not known.
    pub model: String,
    /// Driver and its version.
    pub driver: String,
    /// Official support.
    pub support: Support,
}

/// The families in ANR's README and release notes.
static LISTED: LazyLock<Regex> = LazyLock::new(|| {
    let list = [
        r"GeForce RTX (20|30|40|50)\d\d\b",
        r"GeForce GTX 16\d\d\b",
        r"Radeon RX (5[3-7]|6[3-9]|7[4-9]|90)\d0\b",
        r"\bArc\b.* [AB]\d{3}M?\b",
    ];
    Regex::new(&list.join("|")).expect("the pattern is constant")
});
/// Steam Deck LCD and OLED.
const STEAM_DECK: [&str; 2] = ["163f", "1435"];

fn support(vendor: &str, device: &str, name: Option<&str>) -> Support {
    match name {
        _ if vendor == "1002" && STEAM_DECK.contains(&device) => Support::Listed,
        Some(name) if LISTED.is_match(name) => Support::Listed,
        Some(_) => Support::NotListed,
        None => Support::Unknown,
    }
}

fn read(path: &Path) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}

/// Device name from the PCI id database.
fn pci_name(database: &str, vendor: &str, device: &str) -> Option<String> {
    let mut lines = database.lines().skip_while(|l| !l.starts_with(vendor)).skip(1);
    let line = lines
        .by_ref()
        .take_while(|l| l.starts_with('\t') || l.starts_with('#') || l.is_empty())
        .find(|l| l.strip_prefix('\t').is_some_and(|l| l.starts_with(device)))?;
    Some(line.trim_start()[device.len()..].trim().to_owned())
}

fn nvidia(paths: &Paths, slot: &str) -> (Option<String>, Option<String>) {
    let info = read(&paths.proc.join("driver/nvidia/gpus").join(slot).join("information")).unwrap_or_default();
    let model = info.lines().find_map(|l| l.strip_prefix("Model:")).map(|m| m.trim().replace("NVIDIA ", ""));
    let version = read(&paths.proc.join("driver/nvidia/version")).and_then(|text| {
        let words = text.lines().next()?.split_whitespace();
        words.map(str::to_owned).find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
    });
    (model, version)
}

/// Lists the graphics cards, best supported first.
pub fn detect(paths: &Paths) -> Vec<Gpu> {
    let database = ["hwdata/pci.ids", "misc/pci.ids"]
        .iter()
        .find_map(|p| fs::read(paths.usr_share.join(p)).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let kernel = read(&paths.proc.join("sys/kernel/osrelease"));
    let mut gpus: Vec<Gpu> = fs::read_dir(paths.sys.join("bus/pci/devices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let id = |name: &str| read(&dir.join(name)).map(|v| v.trim_start_matches("0x").to_lowercase());
            // PCI class 03: display controllers.
            if !id("class")?.starts_with("03") {
                return None;
            }
            let (vendor, device) = (id("vendor")?, id("device")?);
            let vendor_name = match vendor.as_str() {
                "10de" => "NVIDIA",
                "1002" => "AMD",
                "8086" => "Intel",
                _ => return None,
            };
            let module = fs::read_link(dir.join("driver")).ok();
            let module = module.and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned()));
            let mut model = pci_name(&database, &vendor, &device);
            let mut version = kernel.as_ref().map(|k| format!("(Linux {k})"));
            if vendor == "10de" && module.as_deref() == Some("nvidia") {
                let (name, driver) = nvidia(paths, &entry.file_name().to_string_lossy());
                model = name.or(model);
                version = driver;
            }
            let support = support(&vendor, &device, model.as_deref());
            let driver = module.map_or("no driver".into(), |m| format!("{m} {}", version.unwrap_or_default()));
            Some(Gpu {
                vendor: vendor_name.into(),
                model: model.unwrap_or_else(|| format!("unknown model {vendor}:{device}")),
                driver: driver.trim().into(),
                support,
            })
        })
        .collect();
    gpus.sort_by_key(|g| std::cmp::Reverse(g.support));
    gpus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_families_are_supported() {
        for name in [
            "GeForce GTX 1650 Ti",
            "TU117M [GeForce GTX 1650 Ti Mobile]",
            "AD102 [GeForce RTX 4090]",
            "GeForce RTX 5070 Ti",
            "Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]",
            "Navi 14 [Radeon RX 5500/5500M / Pro 5500M]",
            "Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]",
            "Navi 33 [Radeon RX 7600/7600 XT/7600M XT/7600S/7700S / PRO W7600]",
            "DG2 [Arc A770]",
            "Battlemage G21 [Arc B580]",
            "DG2 [Arc A370M]",
        ] {
            assert_eq!(support("x", "x", Some(name)), Support::Listed, "{name}");
        }
        for name in [
            "GP104 [GeForce GTX 1080]",
            "Ellesmere [Radeon RX 470/480/570/570X/580/580X/590]",
            "Phoenix1 [Radeon 780M]",
            "AD104GL [RTX 4000 SFF Ada Generation]",
            "Raptor Lake-P [Iris Xe Graphics]",
            "Meteor Lake-P [Intel Arc Graphics]",
            "GeForce GT 1030",
            "Vega 10 XL/XT [Radeon RX Vega 56/64]",
        ] {
            assert_eq!(support("x", "x", Some(name)), Support::NotListed, "{name}");
        }
        assert_eq!(support("1002", "163f", None), Support::Listed);
        assert_eq!(support("10de", "ffff", None), Support::Unknown);
    }

    #[test]
    fn reads_the_pci_database() {
        let db = "1002  AMD\n\t1f95  Wrong\n10de  NVIDIA\n\t1f94  Other\n\t1f95  TU117M [GeForce GTX 1650 Ti Mobile]\n\t\t17aa 3fc8  Sub\n8086  Intel\n\t9999  X\n";
        assert_eq!(pci_name(db, "10de", "1f95").as_deref(), Some("TU117M [GeForce GTX 1650 Ti Mobile]"));
        assert_eq!(pci_name(db, "10de", "9999"), None);
    }
}
