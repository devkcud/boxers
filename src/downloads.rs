mod archive;

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::blocking::{Client, Response};
use reqwest::{Url, redirect};
use sha2::{Digest, Sha256, Sha512};
use tempfile::NamedTempFile;

pub(crate) use archive::extract;

const MAX_BYTES: u64 = 2 << 30;
const METADATA_LIMIT: u64 = 8 << 20;

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "api.github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "repo.steampowered.com"
            )
        )
}

fn request(url: &str, seconds: u64) -> Result<Response> {
    let url = Url::parse(url)?;
    ensure!(allowed(&url), "unexpected runtime download origin");
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::custom(|next| {
            if next.previous().len() > 5 || !allowed(next.url()) {
                next.error("unexpected runtime download redirect")
            } else {
                next.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(seconds))
        .user_agent(concat!("boxers/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let response = client
        .get(url)
        .send()
        .map_err(reqwest::Error::without_url)
        .context("cannot reach runtime server, check host connectivity and TLS")?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "runtime server returned {}",
        response.status()
    );
    Ok(response)
}

pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    request(url, 60)?
        .take(METADATA_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= METADATA_LIMIT,
        "runtime metadata too large"
    );
    Ok(bytes)
}

fn valid_hash(s: &str) -> bool {
    matches!(s.len(), 64 | 128) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn checksum(manifest: &[u8], name: &str) -> Result<String> {
    let mut found = None;
    for line in std::str::from_utf8(manifest)?.lines() {
        let mut parts = line.split_ascii_whitespace();
        let (Some(hash), Some(file)) = (parts.next(), parts.next()) else {
            continue;
        };
        let file = file.strip_prefix('*').unwrap_or(file);
        if file.strip_prefix("./").unwrap_or(file) == name {
            ensure!(
                found.is_none() && valid_hash(hash) && parts.next().is_none(),
                "invalid or duplicate checksum for {name}"
            );
            found = Some(hash.to_ascii_lowercase());
        }
    }
    found.with_context(|| format!("no upstream checksum for {name}"))
}

fn matches(file: &mut File, sha: &str) -> Result<bool> {
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= MAX_BYTES,
        "invalid runtime cache file"
    );
    file.rewind()?;
    let actual = if sha.len() == 64 {
        let mut hash = Sha256::new();
        std::io::copy(&mut file.take(MAX_BYTES + 1), &mut hash)?;
        format!("{:x}", hash.finalize())
    } else {
        let mut hash = Sha512::new();
        std::io::copy(&mut file.take(MAX_BYTES + 1), &mut hash)?;
        format!("{:x}", hash.finalize())
    };
    file.rewind()?;
    Ok(actual.eq_ignore_ascii_case(sha))
}

pub(crate) fn verified(url: &str, cache: &Path, sha: &str, quiet: bool) -> Result<File> {
    ensure!(valid_hash(sha), "invalid runtime checksum");
    let path = cache.join(sha);
    if let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        && matches(&mut file, sha)?
    {
        return Ok(file);
    }
    let mut response = request(url, 3600)?;
    let size = response.content_length();
    ensure!(
        size.is_none_or(|n| n <= MAX_BYTES),
        "runtime download too large"
    );
    let mut part = NamedTempFile::new_in(cache)?;
    let mut buffer = vec![0; 128 * 1024];
    let mut received = 0;
    let mut report = 0;
    loop {
        let n = response.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        received += n as u64;
        ensure!(received <= MAX_BYTES, "runtime download too large");
        part.write_all(&buffer[..n])?;
        if !quiet && received >= report {
            let mb = received >> 20;
            match size {
                Some(total) => eprintln!("Downloaded {mb}/{} MiB", total >> 20),
                None => eprintln!("Downloaded {mb} MiB"),
            }
            report = received + (32 << 20);
        }
    }
    ensure!(
        size.is_none_or(|n| n == received),
        "incomplete download, retry installation"
    );
    ensure!(
        matches(part.as_file_mut(), sha)?,
        "runtime checksum mismatch, refusing installation"
    );
    part.as_file().sync_all()?;
    Ok(part.persist(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_origins() {
        for url in [
            "http://github.com/data",
            "https://github.com.attacker.invalid",
            "https://github.com@localhost",
            "https://repo.steampowered.com:444",
        ] {
            assert!(!allowed(&Url::parse(url).unwrap()));
        }
        assert!(allowed(&Url::parse("https://github.com/download").unwrap()));
    }

    #[test]
    fn requires_an_exact_unique_checksum() {
        let hash = "a".repeat(128);
        let line = format!("{hash} *./file.tar.gz\n");
        assert_eq!(checksum(line.as_bytes(), "file.tar.gz").unwrap(), hash);
        assert!(checksum(line.as_bytes(), "other.tar.gz").is_err());
        assert!(checksum(line.repeat(2).as_bytes(), "file.tar.gz").is_err());
        assert!(checksum(b"wrong file.tar.gz", "file.tar.gz").is_err());
    }

    #[test]
    fn rechecks_cache_and_rewinds_verified_file() {
        let cache = tempfile::tempdir().unwrap();
        for digest in [
            format!("{:x}", Sha256::digest(b"box")),
            format!("{:x}", Sha512::digest(b"box")),
        ] {
            let path = cache.path().join(&digest);
            std::fs::write(&path, "box").unwrap();
            let mut data = String::new();
            verified("invalid", cache.path(), &digest, true)
                .unwrap()
                .read_to_string(&mut data)
                .unwrap();
            assert_eq!(data, "box");
            std::fs::write(path, "modified").unwrap();
            assert!(verified("invalid", cache.path(), &digest, true).is_err());
        }
        assert!(verified("invalid", cache.path(), "../cache", true).is_err());
    }
}
