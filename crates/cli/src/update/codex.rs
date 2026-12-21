//! Resolve the Codex catalog protocol version independently of Orcacode releases.

use super::{version_parts, Latest, Version};
use std::fs;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CODEX_LATEST_URL: &str = "https://registry.npmjs.org/@openai%2fcodex/latest";

struct CodexRelease {
    version: Option<Version>,
    retry_at: Instant,
}

/// Coalesce concurrent window probes and picker requests. Cache only the
/// public release number, never the account-specific catalog.
pub(crate) async fn codex_catalog_version() -> Option<Version> {
    static CACHE: Mutex<Option<CodexRelease>> = Mutex::const_new(None);
    let local =
        crate::auth::codex_home().and_then(|home| read_catalog_version(&home.join("version.json")));
    let mut cache = CACHE.lock().await;
    cached_release(&mut cache, Instant::now(), fetch_codex_release())
        .await
        .max(local)
}

async fn cached_release(
    cache: &mut Option<CodexRelease>,
    now: Instant,
    fetch: impl Future<Output = Option<Version>>,
) -> Option<Version> {
    if let Some(entry) = cache.as_ref().filter(|entry| now < entry.retry_at) {
        return entry.version;
    }
    let latest = fetch.await;
    let version = latest.or_else(|| cache.as_ref()?.version);
    let ttl = if latest.is_some() {
        Duration::from_secs(3600)
    } else {
        Duration::from_secs(60)
    };
    *cache = Some(CodexRelease {
        version,
        retry_at: now + ttl,
    });
    version
}

async fn fetch_codex_release() -> Option<Version> {
    // Public package metadata only. No OAuth or account headers.
    let release = orca_harness_model_providers::http::client()
        .get(CODEX_LATEST_URL)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json::<Latest>()
        .await
        .ok()?;
    version_parts(&release.version)
}

fn read_catalog_version(path: &Path) -> Option<Version> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let record: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    version_parts(record.get("latest_version")?.as_str()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "network: queries the public @openai/codex package on npm"]
    async fn live_codex_release_is_parseable_without_a_local_install() {
        let (major, minor, patch) = fetch_codex_release()
            .await
            .expect("published Codex release");
        println!("Codex release {major}.{minor}.{patch}");
    }

    #[tokio::test]
    async fn refreshes_expired_versions_and_retries_failures_without_losing_the_last_release() {
        let mut cache = None;
        let now = Instant::now();
        let first = Some((0, 180, 0));
        let next = Some((0, 181, 1));
        let unexpected = || async { panic!("release lookup should be cached") };
        assert_eq!(
            cached_release(&mut cache, now, async { first }).await,
            first
        );
        assert_eq!(cached_release(&mut cache, now, unexpected()).await, first);
        let expired = now + Duration::from_secs(3600);
        assert_eq!(
            cached_release(&mut cache, expired, async { None }).await,
            first
        );
        assert_eq!(
            cached_release(&mut cache, expired, unexpected()).await,
            first
        );
        let retry = expired + Duration::from_secs(60);
        assert_eq!(
            cached_release(&mut cache, retry, async { next }).await,
            next
        );
    }

    #[test]
    fn catalog_picks_up_codex_version_changes_and_ignores_bad_records() {
        let path = std::env::temp_dir().join(format!("orcacode-version-{}", std::process::id()));
        assert_eq!(read_catalog_version(&path), None);
        for (record, expected) in [
            (r#"{"latest_version":"0.179.0"}"#, Some((0, 179, 0))),
            (r#"{"latest_version":"0.180.2"}"#, Some((0, 180, 2))),
            (r#"{"latest_version":"0.180.2&extra=true"}"#, None),
            (r#"{"latest_version":null}"#, None),
            ("{}", None),
            ("{", None),
        ] {
            fs::write(&path, record).unwrap();
            assert_eq!(read_catalog_version(&path), expected, "{record}");
        }
        fs::remove_file(path).unwrap();
    }
}
