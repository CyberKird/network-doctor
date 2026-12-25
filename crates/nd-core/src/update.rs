//! New versions from the project's GitHub releases. The manifest, `latest.yml`,
//! is the one the Electron version already reads.

use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};

use crate::{
    Error, http,
    job::Worker,
    log,
    types::{DownloadProgress, Update},
};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const MANIFEST: &str = "latest.yml";
/// Far above any installer of ours. Guards against filling the disk.
const MAX_SIZE: u64 = 300 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
struct Asset {
    name: String,
    sha512: String,
    size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Manifest {
    version: String,
    files: Vec<Asset>,
}

/// The few lines of YAML that electron-builder writes.
fn parse(text: &str) -> Option<Manifest> {
    let clean = |s: &str| s.trim().trim_matches(['\'', '"']).to_owned();
    let mut version = None;
    let mut files: Vec<Asset> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let nested = key.starts_with([' ', '-']);
        match (nested, key.trim_start_matches([' ', '-'])) {
            (false, "version") => version = Some(clean(value)),
            (true, "url") => files.push(Asset { name: clean(value), sha512: String::new(), size: None }),
            (true, "sha512") => files.last_mut()?.sha512 = clean(value),
            (true, "size") => files.last_mut()?.size = clean(value).parse().ok(),
            _ => {}
        }
    }
    Some(Manifest { version: version.filter(|v| is_version(v))?, files })
}

/// Goes into a URL, so nothing but a plain version passes.
fn is_version(v: &str) -> bool {
    v.split('.').count() == 3 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn newer(candidate: &str, current: &str) -> bool {
    let parts =
        |v: &str| -> Vec<u32> { v.split(['.', '-']).take(3).filter_map(|p| p.parse().ok()).collect() };
    parts(candidate) > parts(current)
}

/// The installer for this processor. A name without one fits all.
fn installer(m: &Manifest) -> Option<&Asset> {
    if !cfg!(windows) {
        return None;
    }
    let (mine, other) = if cfg!(target_arch = "aarch64") { ("arm64", "x64") } else { ("x64", "arm64") };
    let safe = |a: &&Asset| {
        a.name.ends_with(".exe")
            && !a.sha512.is_empty()
            && a.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    let mut files = m.files.iter().filter(safe);
    files.clone().find(|a| a.name.contains(mine)).or_else(|| files.find(|a| !a.name.contains(other)))
}

fn manifest(version: Option<&str>) -> Result<Manifest, Error> {
    let url = match version {
        None => format!("{REPOSITORY}/releases/latest/download/{MANIFEST}"),
        Some(v) => format!("{REPOSITORY}/releases/download/v{v}/{MANIFEST}"),
    };
    let response = http::agent(Duration::from_secs(20)).get(url).call().map_err(|e| http::failure(&e))?;
    if response.status() != 200 {
        log::line("update", &format!("manifest: HTTP {}", response.status()));
        return Err(Error::ServerError);
    }
    let text = response.into_body().read_to_string().map_err(|e| http::failure(&e))?;
    parse(&text).ok_or(Error::ServerError)
}

pub fn check() -> Result<Option<Update>, Error> {
    let m = manifest(None)?;
    Ok(newer(&m.version, env!("CARGO_PKG_VERSION")).then(|| Update {
        installable: installer(&m).is_some(),
        page: format!("{REPOSITORY}/releases/tag/v{}", m.version),
        version: m.version,
    }))
}

pub fn download(cx: &Worker<DownloadProgress>, version: &str) -> Result<PathBuf, Error> {
    if !is_version(version) {
        return Err(Error::Failed);
    }
    let m = manifest(Some(version))?;
    let asset = installer(&m).ok_or(Error::Unsupported)?;
    let expected = BASE64_STANDARD.decode(&asset.sha512).map_err(|_| Error::BadChecksum)?;

    let folder = std::env::temp_dir().join("network-doctor-update");
    // Whatever an earlier update left there.
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).map_err(|_| Error::Disk)?;
    // Without its real name until it is verified, so that nobody starts it by mistake.
    let partial = folder.join("download.part");
    let result = fetch(
        cx,
        &format!("{REPOSITORY}/releases/download/v{version}/{}", asset.name),
        asset,
        &partial,
        &expected,
    )
    .and_then(|()| {
        let done = folder.join(&asset.name);
        fs::rename(&partial, &done).map_err(|_| Error::Disk)?;
        Ok(done)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&folder);
    }
    result
}

fn fetch(
    cx: &Worker<DownloadProgress>,
    url: &str,
    asset: &Asset,
    to: &PathBuf,
    expected: &[u8],
) -> Result<(), Error> {
    let response = http::agent(Duration::from_secs(1800)).get(url).call().map_err(|e| http::failure(&e))?;
    if response.status() != 200 {
        return Err(Error::ServerError);
    }
    let total = asset.size.or(response.body().content_length()).unwrap_or(0);
    let mut body = response.into_body().into_reader();
    let mut file = fs::File::create(to).map_err(|_| Error::Disk)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA512);
    let mut buffer = vec![0; 64 * 1024];
    let (mut received, mut shown) = (0u64, None);
    loop {
        cx.check()?;
        let n = body.read(&mut buffer).map_err(|_| Error::ConnectionLost)?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > MAX_SIZE {
            return Err(Error::ServerError);
        }
        hash.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|_| Error::Disk)?;
        let percent = (received * 100).checked_div(total).unwrap_or(0).min(100) as u8;
        if shown != Some(percent) {
            shown = Some(percent);
            cx.report(percent);
        }
    }
    file.sync_all().map_err(|_| Error::Disk)?;
    if hash.finish().as_ref() == expected { Ok(()) } else { Err(Error::BadChecksum) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As published with 4.2.1.
    const REAL: &str = "version: 4.2.1
files:
  - url: Network-Doctor-4.2.1-x64.exe
    sha512: AAAA==
    size: 101
  - url: Network-Doctor-4.2.1-arm64.exe
    sha512: BBBB==
    size: 102
path: Network-Doctor-4.2.1-x64.exe
sha512: AAAA==
releaseDate: '2026-11-20T10:00:00.000Z'
";

    #[test]
    fn reads_the_manifest() {
        let m = parse(REAL).unwrap();
        assert_eq!(m.version, "4.2.1");
        assert_eq!(m.files.len(), 2);
        assert_eq!((m.files[1].sha512.as_str(), m.files[1].size), ("BBBB==", Some(102)));
        #[cfg(all(windows, target_arch = "x86_64"))]
        assert_eq!(installer(&m).unwrap().name, "Network-Doctor-4.2.1-x64.exe");
    }

    #[test]
    fn refuses_what_does_not_look_like_ours() {
        assert_eq!(parse("version: ../../x"), None);
        assert_eq!(parse("<html>"), None);
        for name in ["../evil.exe", "a b.exe", "notes.txt", "x.exe?y"] {
            let files = vec![Asset { name: name.into(), sha512: "AAAA".into(), size: None }];
            assert_eq!(installer(&Manifest { version: "9.0.0".into(), files }), None, "{name}");
        }
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("5.0.1", "5.0.0") && newer("4.10.0", "4.9.9") && newer("10.0.0", "9.9.9"));
        assert!(!newer("5.0.0", "5.0.0") && !newer("4.2.1", "5.0.0"));
    }
}
