//! Graphics cards and whether ANR officially supports them.
use crate::paths::Paths;
use regex::Regex;
use std::sync::LazyLock;
#[cfg(not(windows))]
use std::{fs, path::Path};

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

#[cfg(not(windows))]
fn read(path: &Path) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}

/// Device name from the PCI id database.
#[cfg(any(not(windows), test))]
fn pci_name(database: &str, vendor: &str, device: &str) -> Option<String> {
    let mut lines = database.lines().skip_while(|l| !l.starts_with(vendor)).skip(1);
    let line = lines
        .by_ref()
        .take_while(|l| l.starts_with('\t') || l.starts_with('#') || l.is_empty())
        .find(|l| l.strip_prefix('\t').is_some_and(|l| l.starts_with(device)))?;
    Some(line.trim_start()[device.len()..].trim().to_owned())
}

#[cfg(not(windows))]
fn nvidia(paths: &Paths, slot: &str) -> (Option<String>, Option<String>) {
    let info = read(&paths.proc.join("driver/nvidia/gpus").join(slot).join("information")).unwrap_or_default();
    let model = info.lines().find_map(|l| l.strip_prefix("Model:")).map(|m| m.trim().replace("NVIDIA ", ""));
    let version = read(&paths.proc.join("driver/nvidia/version")).and_then(|text| {
        let words = text.lines().next()?.split_whitespace();
        words.map(str::to_owned).find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
    });
    (model, version)
}

/// Lists the graphics cards, best supported first. `paths` is only used on Linux.
pub fn detect(paths: &Paths) -> Vec<Gpu> {
    #[cfg(windows)]
    let mut gpus = {
        let _ = paths;
        crate::platform::gpus()
    };
    #[cfg(not(windows))]
    let mut gpus = from_sys(paths);
    gpus.sort_by_key(|g| std::cmp::Reverse(g.support));
    gpus
}

fn vendor_name(id: &str) -> Option<&'static str> {
    match id {
        "10de" => Some("NVIDIA"),
        "1002" => Some("AMD"),
        "8086" => Some("Intel"),
        _ => None,
    }
}

impl Gpu {
    /// A card as Windows describes it: `pci\\ven_10de&dev_1f95&…`, its name and the version of its driver.
    #[cfg(any(windows, test))]
    pub(crate) fn from_windows(id: &str, name: &str, version: &str) -> Option<Self> {
        let id = id.to_lowercase();
        let part = |key: &str| id.split_once(key).and_then(|(_, rest)| rest.get(..4));
        let lower = name.to_lowercase();
        // Without an id the name has to do.
        let by_name = [("nvidia", "10de"), ("radeon", "1002"), ("amd ", "1002"), ("intel", "8086")];
        let by_name = || by_name.iter().find(|(word, _)| lower.contains(word)).map(|(_, id)| *id);
        let vendor = part("ven_").or_else(by_name)?;
        let device = part("dev_").unwrap_or_default();
        let vendor_name = vendor_name(vendor)?;
        // The last five digits are the version that NVIDIA itself uses.
        let digits: String = version.chars().filter(char::is_ascii_digit).collect();
        let own = digits.len().checked_sub(5).filter(|_| vendor == "10de").and_then(|at| digits.get(at..));
        let driver = own.map_or_else(|| version.to_owned(), |v| format!("{}.{}", &v[..3], &v[3..]));
        let model = name.trim_start_matches(vendor_name).trim().to_owned();
        Some(Self { vendor: vendor_name.into(), support: support(vendor, device, Some(&model)), model, driver })
    }
}

#[cfg(not(windows))]
fn from_sys(paths: &Paths) -> Vec<Gpu> {
    let database = ["hwdata/pci.ids", "misc/pci.ids"]
        .iter()
        .find_map(|p| fs::read(paths.usr_share.join(p)).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let kernel = read(&paths.proc.join("sys/kernel/osrelease"));
    fs::read_dir(paths.sys.join("bus/pci/devices"))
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
            let vendor_name = vendor_name(&vendor)?;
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
        .collect()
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
    fn reads_cards_from_windows() {
        let gpu = |id, name, version| Gpu::from_windows(id, name, version).unwrap();
        let ti = gpu("pci\\ven_10de&dev_1f95&subsys_3fc817aa", "NVIDIA GeForce GTX 1650 Ti", "32.0.15.9186");
        assert_eq!((ti.vendor.as_str(), ti.model.as_str()), ("NVIDIA", "GeForce GTX 1650 Ti"));
        assert_eq!((ti.driver.as_str(), ti.support), ("591.86", Support::Listed));
        let rx = gpu("PCI\\VEN_1002&DEV_73BF", "AMD Radeon RX 6800 XT", "32.0.21013.1000");
        assert_eq!((rx.model.as_str(), rx.driver.as_str()), ("Radeon RX 6800 XT", "32.0.21013.1000"));
        assert_eq!(rx.support, Support::Listed);
        assert_eq!(gpu("PCI\\VEN_8086&DEV_56A0", "Intel(R) Arc(TM) A770 Graphics", "1").support, Support::Listed);
        assert_eq!(gpu("PCI\\VEN_8086&DEV_3E9B", "Intel(R) UHD Graphics 630", "1").support, Support::NotListed);
        assert_eq!(gpu("PCI\\VEN_1002&DEV_163F", "AMD Custom GPU 0405", "1").support, Support::Listed);
        assert_eq!(gpu("", "NVIDIA GeForce RTX 4090", "").support, Support::Listed);
        assert_eq!(Gpu::from_windows("ROOT\\BasicDisplay", "Microsoft Basic Display Adapter", "10.0"), None);
    }

    #[test]
    fn reads_the_pci_database() {
        let db = "1002  AMD\n\t1f95  Wrong\n10de  NVIDIA\n\t1f94  Other\n\t1f95  TU117M [GeForce GTX 1650 Ti Mobile]\n\t\t17aa 3fc8  Sub\n8086  Intel\n\t9999  X\n";
        assert_eq!(pci_name(db, "10de", "1f95").as_deref(), Some("TU117M [GeForce GTX 1650 Ti Mobile]"));
        assert_eq!(pci_name(db, "10de", "9999"), None);
    }
}
