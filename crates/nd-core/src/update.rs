//! New versions from the project's GitHub releases. The manifest, `latest.yml`,
//! is the one the Electron version already reads.

use std::{
    fs,
    io::{Seek, Write},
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
    let response = http::patient_agent().get(url).call().map_err(|e| http::failure(&e))?;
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
    let mut d = Download {
        file: fs::File::create(to).map_err(|_| Error::Disk)?,
        hash: ring::digest::Context::new(&ring::digest::SHA512),
        received: 0,
        shown: None,
    };
    let agent = http::patient_agent();
    let mut in_vain = 0;
    loop {
        cx.check()?;
        let before = d.received;
        match d.transfer(cx, &agent, url, asset.size) {
            Ok(()) => break,
            // At 0.1 Mb/s this takes a quarter of an hour, and few bad lines hold a
            // connection for that long. It goes on from where it broke.
            Err(e @ (Error::ConnectionLost | Error::NoAnswer)) => {
                in_vain = if d.received > before { 0 } else { in_vain + 1 };
                if in_vain == 5 {
                    return Err(e);
                }
                cx.sleep(Duration::from_secs(1 << in_vain))?;
            }
            Err(e) => return Err(e),
        }
    }
    d.file.sync_all().map_err(|_| Error::Disk)?;
    if d.hash.finish().as_ref() == expected { Ok(()) } else { Err(Error::BadChecksum) }
}

struct Download {
    file: fs::File,
    hash: ring::digest::Context,
    received: u64,
    shown: Option<u8>,
}

impl Download {
    /// One request, for everything that is still missing.
    fn transfer(
        &mut self,
        cx: &Worker<DownloadProgress>,
        agent: &ureq::Agent,
        url: &str,
        size: Option<u64>,
    ) -> Result<(), Error> {
        let mut request = agent.get(url);
        if self.received > 0 {
            request = request.header("Range", format!("bytes={}-", self.received));
        }
        let response = request.call().map_err(|e| http::failure(&e))?;
        match response.status().as_u16() {
            206 if self.received > 0 => {}
            // The server starts over, so we do too.
            200 => {
                self.file.set_len(0).and_then(|()| self.file.rewind()).map_err(|_| Error::Disk)?;
                self.hash = ring::digest::Context::new(&ring::digest::SHA512);
                self.received = 0;
            }
            _ => return Err(Error::ServerError),
        }
        let total = size.or(response.body().content_length().map(|l| l + self.received)).unwrap_or(0);
        let body = http::Pieces::of(response);
        while let Some(piece) = body.next(&cx.cancel, None)? {
            if self.received + piece.len() as u64 > MAX_SIZE {
                return Err(Error::ServerError);
            }
            self.file.write_all(&piece).map_err(|_| Error::Disk)?;
            self.hash.update(&piece);
            self.received += piece.len() as u64;
            let percent = (self.received * 100).checked_div(total).unwrap_or(0).min(100) as u8;
            if self.shown != Some(percent) {
                self.shown = Some(percent);
                cx.report(percent);
            }
        }
        if self.received < total { Err(Error::ConnectionLost) } else { Ok(()) }
    }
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
    fn goes_on_where_a_bad_line_broke_off() {
        use crate::{
            job::{block_on, spawn},
            slow_server::{Line, SlowServer},
            test_dir,
        };
        const SIZE: usize = 300_000;
        let server = SlowServer::start(Line { mbps: 4.0, drop_after: Some(130_000), ..Line::default() });
        let dir = test_dir("update");
        let (url, file) = (format!("{}/x?bytes={SIZE}", server.url()), dir.join("part"));
        let expected = ring::digest::digest(&ring::digest::SHA512, &vec![0; SIZE]);
        let asset = Asset { name: String::new(), sha512: String::new(), size: Some(SIZE as u64) };
        let to = file.clone();
        let job = spawn("t", move |cx| fetch(cx, &url, &asset, &to, expected.as_ref()));
        let progress = job.progress();
        assert_eq!(block_on(job), Ok(()));
        assert_eq!(fs::metadata(&file).unwrap().len(), SIZE as u64);
        let steps: Vec<_> = std::iter::from_fn(|| progress.recv_blocking().ok()).collect();
        assert!(steps.is_sorted() && steps.last() == Some(&100), "never starts over: {steps:?}");
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("5.0.1", "5.0.0") && newer("4.10.0", "4.9.9") && newer("10.0.0", "9.9.9"));
        assert!(!newer("5.0.0", "5.0.0") && !newer("4.2.1", "5.0.0"));
    }
}
