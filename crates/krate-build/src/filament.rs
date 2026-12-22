//! Downloads Filament's matc for custom `<shaderMaterial>`s (see
//! `krate_bundler::scene3d::matc`): the release archive is streamed, only
//! `bin/matc` is extracted, and it is written through a temporary file
//! and a rename so parallel builds never see a partial binary.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use krate_bundler::scene3d::matc::Matc;

/// The matc of this build: the process environment, downloading on first use.
pub fn matc() -> Matc {
    Matc {
        download: Some(Box::new(download)),
        ..Matc::from_env()
    }
}

#[allow(deprecated)]
fn download(url: &str, bin: &Path) -> Result<(), String> {
    let _doing = krate_diag::progress::phase("downloading the shader compiler", None);
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(crate::icons::root_certs())
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(15 * 60)))
        .max_redirects(10)
        .http_status_as_error(false)
        .user_agent("krate-build")
        .build()
        .new_agent();
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    if resp.status() != 200 {
        return Err(format!("{url} returned {}", resp.status()));
    }
    let name = bin.file_name().and_then(|n| n.to_str()).unwrap_or("matc");
    let body = resp.body_mut().as_reader();
    extract(flate2::read::GzDecoder::new(body), name, bin)
        .map_err(|e| format!("cannot extract matc from the Filament archive: {e}"))
}

/// Writes the regular file `bin/<name>` of a tar stream to `dest`.
fn extract(mut r: impl Read, name: &str, dest: &Path) -> Result<(), String> {
    let mut header = [0u8; 512];
    let mut long_name: Option<String> = None;
    loop {
        if read_block(&mut r, &mut header)? {
            return Err(format!("archive has no bin/{name}"));
        }
        if header.iter().all(|b| *b == 0) {
            return Err(format!("archive has no bin/{name}"));
        }
        let size = octal(&header[124..136])?;
        let kind = header[156];
        let padded = size.div_ceil(512) * 512;
        let path = match long_name.take() {
            Some(n) => n,
            None => {
                let mut p = cstr(&header[0..100]);
                let prefix = cstr(&header[345..500]);
                if &header[257..262] == b"ustar" && !prefix.is_empty() {
                    p = format!("{prefix}/{p}");
                }
                p
            }
        };
        match kind {
            // GNU long name, or a pax header that may carry `path=`.
            b'L' | b'x' => {
                let mut data = vec![0u8; padded as usize];
                r.read_exact(&mut data).map_err(|e| e.to_string())?;
                data.truncate(size as usize);
                long_name = if kind == b'L' {
                    Some(cstr(&data))
                } else {
                    pax_path(&data)
                };
            }
            b'0' | 0 if is_target(&path, name) => {
                let dir = dest.parent().ok_or("no directory for matc")?;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                let mut tmp = tempfile::Builder::new()
                    .prefix(&format!(".{name}.tmp"))
                    .tempfile_in(dir)
                    .map_err(|e| e.to_string())?;
                let copied = std::io::copy(&mut (&mut r).take(size), tmp.as_file_mut())
                    .map_err(|e| e.to_string())?;
                if copied != size {
                    return Err("truncated archive".into());
                }
                tmp.as_file_mut().flush().map_err(|e| e.to_string())?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755))
                        .map_err(|e| e.to_string())?;
                }
                if let Err(e) = tmp.persist(dest) {
                    // Another build may have won the race (Windows cannot
                    // rename over a running file).
                    if !dest.is_file() {
                        return Err(e.error.to_string());
                    }
                }
                return Ok(());
            }
            _ => {
                std::io::copy(&mut (&mut r).take(padded), &mut std::io::sink())
                    .map_err(|e| e.to_string())?;
            }
        }
    }
}

fn is_target(path: &str, name: &str) -> bool {
    let mut parts = path.trim_end_matches('/').rsplit('/');
    parts.next() == Some(name) && parts.next() == Some("bin")
}

/// Fills a 512-byte block; true at a clean end of stream.
fn read_block(r: &mut impl Read, buf: &mut [u8; 512]) -> Result<bool, String> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) if n == 0 => return Ok(true),
            Ok(0) => return Err("truncated archive".into()),
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(false)
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn octal(b: &[u8]) -> Result<u64, String> {
    let s = cstr(b);
    let s = s.trim_matches(|c: char| c == ' ' || c == '\0');
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|_| format!("bad size field {s:?}"))
}

/// The `path` record of a pax extended header (`<len> path=<value>\n`).
fn pax_path(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    text.lines()
        .find_map(|l| {
            l.split_once(' ')
                .and_then(|(_, kv)| kv.strip_prefix("path="))
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(out: &mut Vec<u8>, name: &str, kind: u8, data: &[u8]) {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{:011o}\0", data.len());
        h[124..136].copy_from_slice(size.as_bytes());
        h[156] = kind;
        h[257..263].copy_from_slice(b"ustar\0");
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }

    #[test]
    fn extracts_only_bin_matc() {
        let mut tar = Vec::new();
        entry(&mut tar, "filament/README.md", b'0', b"readme");
        entry(&mut tar, "filament/lib/matc", b'0', b"wrong");
        let long = format!("filament/{}/bin/matc", "x".repeat(120));
        entry(&mut tar, "././@LongLink", b'L', long.as_bytes());
        entry(&mut tar, "truncated-name", b'0', b"\x7fELF matc");
        tar.extend_from_slice(&[0u8; 1024]);
        let dir = tempfile::tempdir().expect("tmp");
        let dest = dir.path().join("bin/matc");
        extract(&tar[..], "matc", &dest).expect("extract");
        assert_eq!(std::fs::read(&dest).expect("read"), b"\x7fELF matc");

        let mut empty = Vec::new();
        entry(&mut empty, "filament/README.md", b'0', b"readme");
        empty.extend_from_slice(&[0u8; 1024]);
        let e = extract(&empty[..], "matc", &dir.path().join("x")).expect_err("missing");
        assert!(e.contains("no bin/matc"), "{e}");
        // Nothing but the extracted binary was left behind.
        let left: Vec<_> = std::fs::read_dir(dir.path().join("bin"))
            .expect("ls")
            .flatten()
            .collect();
        assert_eq!(left.len(), 1);
    }
}
