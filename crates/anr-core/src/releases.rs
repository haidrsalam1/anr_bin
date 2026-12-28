//! ANR releases on GitHub: listing, resumable downloads and checksum verification.
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::package::Kind;
use crate::settings::Channel;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const CHECKSUMS: &str = "SHA256SUMS.txt";
/// Packages are about 12 MB. Anything far larger is not what we expect.
const MAX_PACKAGE: u64 = 512 << 20;
/// GitHub allows 60 anonymous requests an hour.
const CACHE_TIME: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// A downloadable file of a release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    /// File name.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Address.
    pub browser_download_url: String,
    /// `sha256:<hex>`, as computed by GitHub.
    pub digest: Option<String>,
}

/// A published release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    /// Git tag.
    pub tag_name: String,
    /// Title.
    pub name: Option<String>,
    /// Marked as pre-release.
    pub prerelease: bool,
    /// Not published yet.
    pub draft: bool,
    /// Publication time.
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Release notes.
    pub body: Option<String>,
    /// Files.
    pub assets: Vec<Asset>,
}

impl Release {
    /// The ANR FG package of this kind.
    pub fn package(&self, kind: Kind) -> Option<&Asset> {
        let suffix = format!("-{}.zip", kind.as_str());
        self.assets.iter().find(|a| a.name.starts_with("anr-fg-") && a.name.ends_with(&suffix))
    }

    /// Version as written in the packages, such as `V.B20`.
    pub fn version(&self) -> &str {
        self.package(Kind::Full)
            .and_then(|a| a.name.strip_prefix("anr-fg-")?.strip_suffix("-full.zip"))
            .unwrap_or(&self.tag_name)
    }

    fn is_usable(&self) -> bool {
        !self.draft
            && self.assets.iter().any(|a| a.name == CHECKSUMS)
            && [Kind::Full, Kind::Addon].iter().all(|k| self.package(*k).is_some())
    }
}

/// Newest release of the channel that has both packages and checksums.
pub fn latest(releases: &[Release], channel: Channel) -> Option<&Release> {
    releases
        .iter()
        .filter(|r| r.is_usable() && (channel == Channel::Beta || !r.prerelease))
        .max_by_key(|r| r.published_at)
}

/// Whether `latest` should replace the `installed` version. An unknown version counts as old.
pub fn is_update(releases: &[Release], latest: &Release, installed: Option<&str>) -> bool {
    if installed == Some(latest.version()) {
        return false;
    }
    let current = releases.iter().find(|r| Some(r.version()) == installed);
    current.is_none_or(|c| c.published_at < latest.published_at)
}

/// Where a download stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadProgress {
    /// Bytes received and expected.
    Receiving(u64, u64),
    /// Comparing checksums.
    Verifying,
    /// The file was already there and is intact.
    Cached,
}

/// Access to the release server.
#[derive(Debug, Clone)]
pub struct ReleaseClient {
    client: Client,
    api: String,
    downloads: String,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    fetched: chrono::DateTime<chrono::Utc>,
    releases: Vec<Release>,
}

impl ReleaseClient {
    /// The official repository.
    pub fn official() -> Result<Self> {
        Self::new(
            "https://api.github.com/repos/apex-compute/ANR/releases",
            "https://github.com/apex-compute/ANR/releases/download/",
        )
    }

    /// Another server, for tests. Files are only downloaded from addresses below `downloads`.
    pub fn new(api: &str, downloads: &str) -> Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("anr_bin/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .https_only(api.starts_with("https:"))
            .build()?;
        Ok(Self { client, api: api.into(), downloads: downloads.into() })
    }

    /// Published releases. Uses `cache` if it is recent, or if GitHub cannot be asked, unless `refresh` is set.
    pub async fn releases(&self, cache: &Path, refresh: bool) -> Result<Vec<Release>> {
        let stored: Option<Cache> =
            std::fs::read_to_string(cache).ok().and_then(|text| serde_json::from_str(&text).ok());
        let Some(stored) = stored.filter(|_| !refresh) else { return self.fetch_list(cache).await };
        let age = chrono::Utc::now() - stored.fetched;
        if age >= chrono::TimeDelta::zero() && age < CACHE_TIME {
            return Ok(stored.releases);
        }
        // An older list is enough to reinstall. What it names is still verified when it is downloaded.
        self.fetch_list(cache).await.or_else(|e| {
            tracing::warn!("using the stored list of releases: {e}");
            Ok(stored.releases)
        })
    }

    async fn fetch_list(&self, cache: &Path) -> Result<Vec<Release>> {
        let response = self
            .client
            .get(format!("{}?per_page=30", self.api))
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await?;
        if matches!(response.status(), StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) {
            return Err(Error::Release("GitHub's request limit is used up. Try again in an hour".into()));
        }
        let releases: Vec<Release> = response.error_for_status()?.json().await?;
        let text = serde_json::to_vec(&Cache { fetched: chrono::Utc::now(), releases: releases.clone() })
            .map_err(|e| Error::format(cache, e))?;
        fsutil::write_atomic(cache, &text)?;
        Ok(releases)
    }

    fn request(&self, asset: &Asset) -> Result<reqwest::RequestBuilder> {
        if !asset.browser_download_url.starts_with(&self.downloads) || asset.browser_download_url.contains("..") {
            return Err(Error::Release(format!("{} is not from the official releases", asset.name)));
        }
        Ok(self.client.get(&asset.browser_download_url))
    }

    /// The published SHA-256 of `asset`. The checksum file must name it, and GitHub's own digest must agree.
    async fn checksum(&self, release: &Release, asset: &Asset) -> Result<String> {
        let list = release
            .assets
            .iter()
            .find(|a| a.name == CHECKSUMS)
            .ok_or_else(|| Error::Release(format!("{} has no {CHECKSUMS}", release.tag_name)))?;
        let text = self.request(list)?.send().await?.error_for_status()?.text().await?;
        let expected = parse_checksums(&text)
            .into_iter()
            .find(|(_, name)| *name == asset.name)
            .map(|(hash, _)| hash)
            .ok_or_else(|| Error::Release(format!("{CHECKSUMS} does not list {}", asset.name)))?;
        match asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
            Some(digest) if !digest.eq_ignore_ascii_case(&expected) => {
                Err(Error::Release(format!("{CHECKSUMS} and GitHub disagree about {}", asset.name)))
            }
            _ => Ok(expected),
        }
    }

    /// Downloads and verifies the package. Continues a partial download and reuses an intact file.
    pub async fn download(
        &self,
        release: &Release,
        kind: Kind,
        dir: &Path,
        progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    ) -> Result<PathBuf> {
        let asset = release
            .package(kind)
            .ok_or_else(|| Error::Release(format!("{} has no {kind} package", release.tag_name)))?;
        if asset.name.contains(['/', '\\']) || asset.size > MAX_PACKAGE {
            return Err(Error::Release(format!("{} is not a valid package", asset.name)));
        }
        fsutil::create_dir(dir)?;
        let expected = self.checksum(release, asset).await?;
        let file = dir.join(&asset.name);
        if file.exists() {
            if fsutil::sha256_file(&file)? == expected {
                progress(DownloadProgress::Cached);
                return Ok(file);
            }
            fsutil::remove_file(&file)?;
        }
        // The checksum in the name keeps parts of different files apart.
        let part = dir.join(format!("{}.{}.part", asset.name, &expected[..12]));
        self.fetch(asset, &part, progress).await?;
        progress(DownloadProgress::Verifying);
        let actual = fsutil::sha256_file(&part)?;
        if actual != expected {
            fsutil::remove_file(&part)?;
            return Err(Error::Checksum { file: asset.name.clone(), expected, actual });
        }
        std::fs::rename(&part, &file).ctx("cannot store", &file)?;
        tracing::info!(file = %file.display(), sha256 = expected, "downloaded and verified");
        Ok(file)
    }

    async fn fetch(
        &self,
        asset: &Asset,
        part: &Path,
        progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    ) -> Result<()> {
        let mut have = part.metadata().map_or(0, |m| m.len());
        if have > asset.size {
            fsutil::remove_file(part)?;
            have = 0;
        }
        if have == asset.size {
            return Ok(());
        }
        let mut request = self.request(asset)?;
        if have > 0 {
            request = request.header(header::RANGE, format!("bytes={have}-"));
        }
        let response = request.send().await?.error_for_status()?;
        // A server that ignores the range sends the whole file.
        let resumed = have > 0 && response.status() == StatusCode::PARTIAL_CONTENT;
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(part)
            .await
            .ctx("cannot create", part)?;
        let mut received = if resumed { have } else { 0 };
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            received += chunk.len() as u64;
            if received > asset.size {
                drop(file);
                fsutil::remove_file(part)?;
                return Err(Error::Release(format!("{} is larger than announced", asset.name)));
            }
            file.write_all(&chunk).await.ctx("cannot write", part)?;
            progress(DownloadProgress::Receiving(received, asset.size));
        }
        file.sync_all().await.ctx("cannot write", part)?;
        if received < asset.size {
            return Err(Error::Release(format!(
                "the download of {} was interrupted; try again to continue",
                asset.name
            )));
        }
        Ok(())
    }
}

/// Reads `<sha256>  <name>` lines; other lines are ignored.
fn parse_checksums(text: &str) -> Vec<(String, &str)> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            let valid = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
            valid.then(|| (hash.to_lowercase(), name.trim_start().trim_start_matches('*')))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, day: u32, prerelease: bool, files: &[&str]) -> Release {
        let asset =
            |name: &&str| Asset { name: (*name).into(), size: 1, browser_download_url: String::new(), digest: None };
        Release {
            tag_name: tag.into(),
            name: None,
            prerelease,
            draft: false,
            published_at: Some(format!("2026-01-{day:02}T00:00:00Z").parse().unwrap()),
            body: None,
            assets: files.iter().map(asset).collect(),
        }
    }

    #[test]
    fn chooses_the_newest_complete_release_of_the_channel() {
        let full =
            ["anr-fg-V.B1-full.zip", "anr-fg-V.B1-full-optiscaler-source.zip", "anr-fg-V.B1-addon.zip", CHECKSUMS];
        let list = [
            release("a", 1, false, &full),
            release("b", 3, false, &full),
            release("c", 4, true, &full),
            release("d", 5, false, &["anr-sr-1-full.zip", "nr-record-1.2-SHA256SUMS.txt"]),
        ];
        assert_eq!(latest(&list, Channel::Stable).unwrap().tag_name, "b");
        assert_eq!(latest(&list, Channel::Beta).unwrap().tag_name, "c");
        assert_eq!(list[0].version(), "V.B1");
        assert_eq!(list[0].package(Kind::Full).unwrap().name, full[0]);
        assert!(latest(&list[3..], Channel::Beta).is_none());
    }

    #[test]
    fn reads_checksum_lines() {
        let hash = "AB".repeat(32);
        let text = format!("{hash}  a.zip\n# note\nabc  b.zip\n{hash} *c.zip\r\n");
        assert_eq!(parse_checksums(&text), [("ab".repeat(32), "a.zip"), ("ab".repeat(32), "c.zip")]);
    }
}
