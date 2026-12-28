//! Shells for other systems. npm installs the package of `krate` for this
//! machine only, so a release for another one gets that package from the
//! registry, once for each version.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::read::GzDecoder;

use crate::app::Target;
use crate::app::shell::{Lookup, Parts, executable};

const LARGEST: u64 = 300 << 20;
const PATIENCE: Duration = Duration::from_secs(300);

pub struct Shells {
    pub lookup: Lookup,
    /// The npm registry.
    pub registry: String,
    /// The version of this `krate`; a shell of another one may not fit.
    pub version: String,
    /// Where downloads stay.
    pub cache: Option<PathBuf>,
}

/// The package that has the programs for a system.
fn package(target: &Target) -> String {
    let os = match &*target.os {
        "windows" => "win32",
        os => os,
    };
    let arch = if target.arch == "arm64" {
        "arm64"
    } else {
        "x64"
    };
    format!("core-{os}-{arch}")
}

/// Whether a program is for a target. A file of another kind may be a script
/// that starts the real one, so it passes.
fn fits(path: &Path, target: &Target) -> Result<(), String> {
    match krate_native_embed::exe::machine(path) {
        Ok(m) if m.os != target.os || (m.arch != target.arch && m.arch != "universal") => Err(
            format!("{} is a program for {}/{}", path.display(), m.os, m.arch),
        ),
        _ => Ok(()),
    }
}

impl Shells {
    pub fn find(&self, target: &Target, parts: Parts) -> Result<PathBuf, String> {
        let (os, arch) = (target.os.to_uppercase(), target.arch.to_uppercase());
        let own = format!("KRATE_SHELL_{os}_{arch}");
        if let Some(path) = std::env::var_os(&own).filter(|v| !v.is_empty()) {
            let path = PathBuf::from(path);
            return if path.is_file() {
                fits(&path, target).map(|()| path)
            } else {
                Err(format!(
                    "${own} names {}, which does not exist",
                    path.display()
                ))
            };
        }
        let here = *target == Target::default();
        let found = self.lookup.find_with(target, parts);
        let given = !["", "auto"].contains(&&*self.lookup.asked);
        match found.and_then(|path| fits(&path, target).map(|()| path)) {
            Err(_) if !here && !given => self.other(target, parts),
            found => found,
        }
    }

    /// A shell for another machine.
    fn other(&self, target: &Target, parts: Parts) -> Result<PathBuf, String> {
        self.lookup.can_run_on(target)?;
        let name = package(target);
        let programs = self.lookup.programs(parts);
        let find = |dir: &Path| {
            let mut all = programs.iter().map(|p| dir.join(target.program(p)));
            all.find(|p| p.is_file())
        };
        // Packages for more systems may be installed on purpose.
        let krate = self.lookup.krate.as_ref();
        let krate = krate.and_then(|k| krate_diag::paths::canonicalize(k).ok());
        let packages = krate.as_ref().and_then(|k| k.ancestors().nth(3));
        if let Some(found) = packages.and_then(|dir| find(&dir.join(&name).join("bin"))) {
            return Ok(found);
        }
        let cache = self.cache.as_ref().ok_or("there is no cache directory")?;
        let dir = cache.join("shells").join(&self.version).join(&name);
        if let Some(found) = find(&dir) {
            return Ok(found);
        }
        krate_diag::outln!("  > Downloading @krate/{name} {}", self.version);
        self.download(&name, &dir)?;
        find(&dir).ok_or_else(|| {
            format!(
                "@krate/{name} {} has no {}",
                self.version,
                target.program(programs[programs.len() - 1])
            )
        })
    }

    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let agent = concat!("krate/", env!("CARGO_PKG_VERSION"));
        let (status, body) = krate_build::net::get(url, agent, PATIENCE, limit)
            .map_err(|e| format!("getting {url}: {e}"))?;
        if status != 200 {
            return Err(format!("{url} answered {status}"));
        }
        Ok(body)
    }

    /// Downloads a package, checks it against what the registry says of it, and
    /// keeps its shells.
    fn download(&self, name: &str, to: &Path) -> Result<(), String> {
        let url = format!("{}/@krate%2F{name}/{}", self.registry, self.version);
        let about = self.get(&url, 1 << 20)?;
        let about: serde_json::Value =
            serde_json::from_slice(&about).map_err(|e| format!("{url}: {e}"))?;
        let text = |key: &str| about["dist"][key].as_str().unwrap_or_default().to_owned();
        let (tarball, integrity) = (text("tarball"), text("integrity"));
        let hash = integrity
            .split_whitespace()
            .find_map(|i| STANDARD.decode(i.strip_prefix("sha512-")?).ok());
        let hash = hash.ok_or_else(|| format!("{url} names no SHA-512 of the package"))?;
        let packed = self.get(&tarball, LARGEST)?;
        let real = ring::digest::digest(&ring::digest::SHA512, &packed);
        if real.as_ref() != hash {
            return Err(format!("{tarball} is not the file that the registry names"));
        }
        unpack(&packed, to).map_err(|e| format!("unpacking {tarball}: {e}"))
    }
}

/// Writes the shells of a package into a directory that then appears whole.
fn unpack(packed: &[u8], to: &Path) -> std::io::Result<()> {
    let above = to.parent().unwrap_or(to);
    std::fs::create_dir_all(above)?;
    let work = tempfile::Builder::new().prefix(".get-").tempdir_in(above)?;
    let mut tar = tar::Archive::new(GzDecoder::new(packed));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path.file_name().and_then(|n| n.to_str());
        let shell =
            name.filter(|n| n.starts_with("krate-shell") && path.starts_with("package/bin"));
        if let Some(name) = shell.filter(|_| entry.header().entry_type().is_file()) {
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            let file = work.path().join(name);
            std::fs::write(&file, data)?;
            executable(&file)?;
        }
    }
    match std::fs::rename(work.path(), to) {
        // Another build was faster.
        Err(_) if to.is_dir() => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    fn tarball() -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for name in ["package.json", "bin/krate.exe", "bin/krate-shell.exe"] {
            let mut head = tar::Header::new_gnu();
            head.set_size(name.len() as u64);
            head.set_mode(0o644);
            head.set_cksum();
            let path = format!("package/{name}");
            tar.append_data(&mut head, path, name.as_bytes())
                .expect("added");
        }
        tar.into_inner().and_then(|gz| gz.finish()).expect("packed")
    }

    /// A registry with one package, for a number of requests.
    fn registry(packed: Vec<u8>, integrity: &str, requests: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("bound"));
        let about = format!(r#"{{"dist":{{"tarball":"{url}/x.tgz","integrity":"{integrity}"}}}}"#);
        std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.expect("a request");
                let mut head = [0; 2048];
                let n = stream.read(&mut head).expect("read");
                let asked = String::from_utf8_lossy(&head[..n]).into_owned();
                let body = if asked.starts_with("GET /x.tgz") {
                    packed.clone()
                } else {
                    assert!(
                        asked.starts_with("GET /@krate%2Fcore-win32-arm64/1.2.3 "),
                        "{asked}"
                    );
                    about.clone().into_bytes()
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).expect("sent");
                stream.write_all(&body).expect("sent");
            }
        });
        url
    }

    #[test]
    fn a_shell_for_another_system_is_downloaded_once() {
        let dir = tempfile::tempdir().expect("a directory");
        let packed = tarball();
        let hash = ring::digest::digest(&ring::digest::SHA512, &packed);
        let integrity = format!("sha512-{}", STANDARD.encode(hash));
        let target = Target::parse("windows/arm64").expect("a target");
        let shells = |registry: String, cache: &str| Shells {
            lookup: Lookup::default(),
            registry,
            version: "1.2.3".into(),
            cache: Some(dir.path().join(cache)),
        };
        let good = shells(registry(packed.clone(), &integrity, 2), "good");
        for _ in 0..2 {
            let found = good.find(&target, Parts::ALL).expect("a shell");
            assert!(found.ends_with("shells/1.2.3/core-win32-arm64/krate-shell.exe"));
            assert_eq!(
                std::fs::read(&found).expect("there"),
                b"bin/krate-shell.exe"
            );
            assert!(!found.with_file_name("krate.exe").exists());
        }
        // The other shells do not have the renderer the app asks for.
        let again = registry(packed.clone(), &integrity, 2);
        let mut native = shells(again, "good");
        native.lookup.native = true;
        let why = native.find(&target, Parts::ALL).expect_err("refused");
        assert!(why.contains("has no krate-shell-native.exe"), "{why}");
        let other = format!("sha512-{}", STANDARD.encode([0; 64]));
        let bad = shells(registry(packed, &other, 2), "bad");
        let why = bad.find(&target, Parts::ALL).expect_err("refused");
        assert!(why.contains("is not the file"), "{why}");
        assert!(
            !dir.path()
                .join("bad/shells/1.2.3/core-win32-arm64")
                .exists()
        );
    }
}
