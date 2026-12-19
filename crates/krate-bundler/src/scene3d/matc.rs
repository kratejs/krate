//! Filament's matc material compiler for custom `<shaderMaterial>`s, as
//! Go's `scene3d/matc`: `KRATE_FILAMENT_MATC` names a binary, otherwise
//! the one in `~/.krate/tools/filament/<version>/bin` is used. That one is
//! downloaded by the build tool (krate-build) on first use, unless
//! `KRATE_OFFLINE=1`; the bundler only looks for it. matc is never
//! embedded in krate.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use krate_diag::Diagnostic;

use super::FILAMENT_VERSION;

/// The variable naming a matc binary.
pub const ENV_MATC: &str = "KRATE_FILAMENT_MATC";
/// `KRATE_OFFLINE=1` forbids the download.
pub const ENV_OFFLINE: &str = "KRATE_OFFLINE";

/// matc's arguments for WebGL 2 output (packages/3d/materials/build.mjs).
const FLAGS: [&str; 6] = [
    "-a",
    "opengl",
    "-p",
    "mobile",
    "--optimize-size",
    "--variant-filter=stereo,vsm,fog,ssr",
];

const TIMEOUT: Duration = Duration::from_secs(120);

/// The 16 hex digit FNV-1a 64 hash of a material source, which names its
/// compiled `<hash>.filamat`.
pub fn shader_hash(src: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in src {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Fetches matc into the cache: (archive URL, destination binary).
pub type Download = dyn Fn(&str, &Path) -> Result<(), String> + Send + Sync;

/// Where matc comes from.
pub struct Matc {
    /// The value of `KRATE_FILAMENT_MATC`.
    pub env_matc: Option<String>,
    pub offline: bool,
    /// The directory holding `.krate` (the home directory).
    pub home: Option<PathBuf>,
    pub version: String,
    /// The release archive host.
    pub base_url: String,
    /// Fetches the archive and extracts matc; None when this build cannot
    /// download.
    pub download: Option<Box<Download>>,
}

impl std::fmt::Debug for Matc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matc")
            .field("env_matc", &self.env_matc)
            .field("offline", &self.offline)
            .field("home", &self.home)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

fn diag(message: impl Into<String>, hint: impl Into<String>) -> Diagnostic {
    Diagnostic::new("", 0, 0, message, hint, "")
}

fn bin_name() -> &'static str {
    if cfg!(windows) { "matc.exe" } else { "matc" }
}

fn platform() -> Option<&'static str> {
    if cfg!(target_os = "linux") {
        Some("linux")
    } else if cfg!(target_os = "macos") {
        Some("mac")
    } else if cfg!(windows) {
        Some("windows")
    } else {
        None
    }
}

impl Matc {
    /// The process environment, without a downloader.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        Matc {
            env_matc: std::env::var(ENV_MATC).ok().filter(|v| !v.is_empty()),
            offline: std::env::var(ENV_OFFLINE).is_ok_and(|v| v == "1"),
            home,
            version: FILAMENT_VERSION.to_owned(),
            base_url: "https://github.com/google/filament/releases/download".to_owned(),
            download: None,
        }
    }

    /// The release archive of this platform.
    pub fn archive_url(&self) -> Option<String> {
        let v = &self.version;
        Some(format!(
            "{}/v{v}/filament-v{v}-{}.tgz",
            self.base_url,
            platform()?
        ))
    }

    /// A usable matc binary.
    pub fn resolve(&self) -> Result<PathBuf, Diagnostic> {
        if let Some(p) = &self.env_matc {
            if !Path::new(p).exists() {
                return Err(diag(
                    format!("{ENV_MATC} points to {p}, which does not exist"),
                    format!(
                        "set {ENV_MATC} to an existing matc binary or unset it to use the downloaded one"
                    ),
                ));
            }
            return Ok(PathBuf::from(p));
        }
        let Some(home) = &self.home else {
            return Err(diag(
                "cannot find the home directory for the matc cache",
                format!("set {ENV_MATC} to a matc binary"),
            ));
        };
        let bin = home
            .join(".krate/tools/filament")
            .join(&self.version)
            .join("bin")
            .join(bin_name());
        if bin.is_file() {
            return Ok(bin);
        }
        if self.offline {
            return Err(diag(
                format!(
                    "custom <shaderMaterial> needs Filament's matc ({}) but it is not installed and {ENV_OFFLINE}=1",
                    self.version
                ),
                format!(
                    "unset {ENV_OFFLINE} to let krate download it, or set {ENV_MATC} to a matc binary"
                ),
            ));
        }
        let Some(url) = self.archive_url() else {
            return Err(diag(
                format!(
                    "no Filament release is published for {}",
                    std::env::consts::OS
                ),
                format!("set {ENV_MATC} to a matc binary built for this platform"),
            ));
        };
        let hint = format!(
            "set {ENV_MATC} to a matc binary, or download {url} and extract bin/{} to {}",
            bin_name(),
            bin.display()
        );
        let Some(download) = &self.download else {
            return Err(diag("this build cannot download Filament matc", hint));
        };
        download(&url, &bin)
            .map_err(|e| diag(format!("cannot download Filament matc: {e}"), hint))?;
        Ok(bin)
    }

    /// Compiles a `.mat` source into `<out_dir>/<hash>.filamat`; a file
    /// already there is reused.
    pub fn compile(&self, src: &[u8], out_dir: &Path) -> Result<PathBuf, Diagnostic> {
        let hash = shader_hash(src);
        let out = out_dir.join(format!("{hash}.filamat"));
        if out.is_file() {
            return Ok(out);
        }
        let matc = self.resolve()?;
        let io = |e: std::io::Error| {
            diag(
                format!("cannot run matc: {e}"),
                "check that the build cache directory is writable",
            )
        };
        std::fs::create_dir_all(out_dir).map_err(io)?;
        let tmp = tempfile::Builder::new()
            .prefix(".matc-")
            .tempdir_in(out_dir)
            .map_err(io)?;
        let input = tmp.path().join("material.mat");
        std::fs::write(&input, src).map_err(io)?;
        let tmp_out = tmp.path().join("material.filamat");
        let mut child = Command::new(&matc)
            .args(FLAGS)
            .arg("-o")
            .arg(&tmp_out)
            .arg(&input)
            .current_dir(tmp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                diag(
                    format!("matc failed to compile the shaderMaterial: {e}"),
                    format!("set {ENV_MATC} to a working matc binary"),
                )
            })?;
        // Read stderr while waiting so a chatty matc cannot block on a
        // full pipe.
        let stderr = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut s) = stderr {
                let _ = std::io::Read::read_to_end(&mut s, &mut buf);
            }
            buf
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) if start.elapsed() > TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!("timed out after {}s", TIMEOUT.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => break Err(e.to_string()),
            }
        };
        let stderr = reader.join().unwrap_or_default();
        let failed = match status {
            Ok(s) if s.success() => None,
            Ok(s) => Some(s.to_string()),
            Err(e) => Some(e),
        };
        if let Some(why) = failed {
            let mut msg = format!("matc failed to compile the shaderMaterial: {why}");
            if !stderr.is_empty() {
                msg.push('\n');
                msg.push_str(&String::from_utf8_lossy(&stderr));
            }
            return Err(diag(
                msg,
                format!("fix the GLSL reported by matc; the material source hash is {hash}"),
            ));
        }
        let data = std::fs::read(&tmp_out).map_err(|e| {
            diag(
                format!("matc produced no output file: {e}"),
                format!(
                    "check that {} is Filament {} matc (run it with --version)",
                    matc.display(),
                    self.version
                ),
            )
        })?;
        // Write beside the target and rename, so a parallel build never
        // reads a partial file.
        let part = tmp.path().join("done.filamat");
        std::fs::write(&part, &data).map_err(io)?;
        std::fs::rename(&part, &out).map_err(io)?;
        Ok(out)
    }
}

impl super::ShaderCompiler for Matc {
    fn compile(&self, mat: &[u8], out_dir: &Path) -> Result<PathBuf, Diagnostic> {
        Matc::compile(self, mat, out_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_fnv1a_64() {
        assert_eq!(shader_hash(b""), "cbf29ce484222325");
        assert_eq!(shader_hash(b"a"), "af63dc4c8601ec8c");
    }

    fn matc(home: &Path) -> Matc {
        Matc {
            env_matc: None,
            offline: false,
            home: Some(home.to_path_buf()),
            version: FILAMENT_VERSION.into(),
            base_url: "https://example.invalid".into(),
            download: None,
        }
    }

    #[test]
    fn resolve_order() {
        let dir = tempfile::tempdir().expect("tmp");
        let mut m = matc(dir.path());
        m.env_matc = Some(dir.path().join("missing").to_string_lossy().into_owned());
        let e = m.resolve().expect_err("missing env binary");
        assert!(e.message.contains(ENV_MATC), "{e:?}");

        let mut m = matc(dir.path());
        m.offline = true;
        let e = m.resolve().expect_err("offline");
        assert!(
            e.message.contains("KRATE_OFFLINE=1") && e.hint.contains(ENV_MATC),
            "{e:?}"
        );

        // The cached binary wins over a download.
        let bin = dir
            .path()
            .join(".krate/tools/filament")
            .join(FILAMENT_VERSION)
            .join("bin")
            .join(bin_name());
        std::fs::create_dir_all(bin.parent().expect("dir")).expect("mkdir");
        std::fs::write(&bin, "").expect("write");
        assert_eq!(matc(dir.path()).resolve().ok(), Some(bin.clone()));
        std::fs::remove_file(&bin).expect("rm");

        // Otherwise the downloader is asked for the platform archive.
        let mut m = matc(dir.path());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let s = seen.clone();
        m.download = Some(Box::new(move |url, dest| {
            *s.lock().expect("lock") = url.to_owned();
            std::fs::write(dest, "").map_err(|e| e.to_string())
        }));
        assert_eq!(m.resolve().ok(), Some(bin));
        let url = seen.lock().expect("lock").clone();
        assert!(
            url.starts_with(&format!(
                "https://example.invalid/v{FILAMENT_VERSION}/filament-v{FILAMENT_VERSION}-"
            )),
            "{url}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn compile_runs_matc_once_per_source() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tmp");
        let script = dir.path().join("matc");
        let counter = dir.path().join("runs");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nout=\"\"\nin=\"\"\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then out=\"$2\"; fi\n  in=\"$1\"\n  shift\ndone\necho run >> {}\ncat \"$in\" > \"$out\"\n",
                counter.display()
            ),
        )
        .expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let mut m = matc(dir.path());
        m.env_matc = Some(script.to_string_lossy().into_owned());
        let out = dir.path().join("out");
        let a = m.compile(b"material {}", &out).expect("compile");
        assert_eq!(
            a,
            out.join(format!("{}.filamat", shader_hash(b"material {}")))
        );
        assert_eq!(std::fs::read(&a).expect("read"), b"material {}");
        m.compile(b"material {}", &out).expect("cached");
        assert_eq!(
            std::fs::read_to_string(&counter)
                .expect("runs")
                .lines()
                .count(),
            1
        );
        // Nothing but the output is left in the cache directory.
        let left: Vec<_> = std::fs::read_dir(&out)
            .expect("ls")
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");

        std::fs::write(&script, "#!/bin/sh\necho 'ERROR: bad glsl' >&2\nexit 3\n").expect("script");
        let e = m.compile(b"other", &out).expect_err("failure");
        assert!(
            e.message.contains("bad glsl") && e.hint.contains(&shader_hash(b"other")),
            "{e:?}"
        );
    }
}
