//! The Go host under Delve, the debugger of Go, in `krate native dev
//! --debug-go`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Where the debugger listens. The host runs without one when it is not set.
const ADDRESS_VAR: &str = "KRATE_GOHOST_DEBUG";
/// The program, when it is not in PATH.
const PROGRAM_VAR: &str = "KRATE_GOHOST_DLV";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delve {
    address: String,
    program: PathBuf,
}

impl Delve {
    pub fn of_process() -> Option<Self> {
        let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
        Some(Self {
            address: set(ADDRESS_VAR)?.into_string().ok()?,
            program: set(PROGRAM_VAR).map_or_else(|| "dlv".into(), PathBuf::from),
        })
    }

    /// The command that runs a program under the debugger. It runs at once, so
    /// that the app waits for nobody to attach.
    pub fn command(&self, program: &Path) -> (PathBuf, Vec<OsString>) {
        let mut args: Vec<OsString> = vec!["exec".into(), "--headless".into()];
        args.push(format!("--listen={}", self.address).into());
        for flag in [
            "--api-version=2",
            "--accept-multiclient",
            "--continue",
            "--log=false",
        ] {
            args.push(flag.into());
        }
        args.push(program.into());
        (self.program.clone(), args)
    }

    /// Asks the debugger to end its program and itself. One that takes several
    /// clients outlives the program and keeps its address. When it does not
    /// answer, the child is killed later anyway.
    pub async fn end(&self) {
        let talk = async {
            let mut stream = TcpStream::connect(&self.address).await.ok()?;
            let call = r#"{"method":"RPCServer.Detach","params":[{"Kill":true}],"id":0}"#;
            stream.write_all(call.as_bytes()).await.ok()?;
            stream.read(&mut [0; 256]).await.ok()
        };
        let patience = Duration::from_secs(if cfg!(test) { 120 } else { 2 });
        let _ = tokio::time::timeout(patience, talk).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_debugger_is_asked_to_end() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let delve = Delve {
            address: listener.local_addr().expect("an address").to_string(),
            program: "dlv".into(),
        };
        let asked = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("a client");
            let mut text = vec![0; 256];
            let n = stream.read(&mut text).await.expect("a call");
            stream.write_all(b"{}").await.expect("answered");
            String::from_utf8_lossy(&text[..n]).into_owned()
        });
        delve.end().await;
        let asked = asked.await.expect("a call");
        assert!(asked.contains("RPCServer.Detach") && asked.contains("\"Kill\":true"));
        let (program, args) = delve.command(Path::new("/app/gohost"));
        assert_eq!(program, Path::new("dlv"));
        assert_eq!(args.last(), Some(&OsString::from("/app/gohost")));
        assert_eq!(args[2], *format!("--listen={}", delve.address));
    }
}
