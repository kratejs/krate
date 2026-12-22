use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use krate_native_proto::wire::Date;
use krate_native_update::install::Place;
use krate_native_update::{Artifact, Config, Feed, Key, StateDir};
use tempfile::TempDir;

pub const APP: &str = "com.acme.app";
pub const TARGET: &str = "linux-amd64";

/// The files of an archive. A name that ends with a slash is a directory, one
/// with ` -> ` a link.
pub type Files<'a> = &'a [(&'a str, &'a str)];

pub fn tar_gz(files: Files) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    for (name, body) in files {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        let (name, link) = match name.split_once(" -> ") {
            Some((name, target)) => (name, Some(target)),
            None => (*name, None),
        };
        // The builder refuses the names these tests are about.
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(match link {
            Some(_) => tar::EntryType::Symlink,
            None if name.ends_with('/') => tar::EntryType::Directory,
            None => tar::EntryType::Regular,
        });
        if let Some(target) = link {
            header.as_old_mut().linkname[..target.len()].copy_from_slice(target.as_bytes());
        }
        header.set_size(body.len() as u64);
        header.set_cksum();
        tar.append(&header, body.as_bytes()).expect("an entry");
    }
    tar.into_inner()
        .and_then(|gz| gz.finish())
        .expect("an archive")
}

pub fn zip(files: Files) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().unix_permissions(0o755);
    for (name, body) in files {
        if let Some((name, target)) = name.split_once(" -> ") {
            zip.add_symlink(name, target, options).expect("a link");
        } else {
            zip.start_file(*name, options).expect("an entry");
            zip.write_all(body.as_bytes()).expect("written");
        }
    }
    zip.finish().expect("an archive").into_inner()
}

/// What a server has under each path, and what it was asked for.
#[derive(Default)]
pub struct Served {
    pub files: BTreeMap<String, Vec<u8>>,
    pub asked: Vec<String>,
    /// Ends the next answer after so many bytes.
    pub cut: Option<usize>,
}

#[derive(Clone)]
pub struct Server {
    pub url: String,
    served: Arc<Mutex<Served>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("an address"));
        let served: Arc<Mutex<Served>> = Arc::default();
        let shared = served.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n > 0) {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let from = head.lines().find_map(|l| l.strip_prefix("range: bytes="));
                let from = from.and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                let mut served = shared.lock().unwrap_or_else(PoisonError::into_inner);
                served.asked.push(match from {
                    Some(from) => format!("{path} from {from}"),
                    None => path.clone(),
                });
                let file = served.files.get(&path).cloned();
                let cut = served.cut.take();
                drop(served);
                let (status, body, range) = match (file, from) {
                    (None, _) => ("404 Not Found", Vec::new(), String::new()),
                    (Some(f), Some(from)) if from >= f.len() => {
                        ("416 Range Not Satisfiable", Vec::new(), String::new())
                    }
                    (Some(f), Some(from)) => {
                        let end = f.len() - 1;
                        let range = format!("Content-Range: bytes {from}-{end}/{}\r\n", f.len());
                        ("206 Partial Content", f[from..].to_vec(), range)
                    }
                    (Some(f), None) => ("200 OK", f, String::new()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{range}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body[..cut.unwrap_or(body.len())]);
            }
        });
        Self { url, served }
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Served) -> T) -> T {
        f(&mut self.served.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn put(&self, path: &str, body: Vec<u8>) {
        self.with(|s| s.files.insert(path.into(), body));
    }

    /// What was asked for since the last time.
    pub fn asked(&self) -> Vec<String> {
        self.with(|s| std::mem::take(&mut s.asked))
    }
}

/// An installed app, its feed and its publisher.
pub struct Fixture {
    pub dir: TempDir,
    pub server: Server,
    pub key: Key,
    pub config: Config,
    pub feed: Feed,
}

pub fn now() -> Date {
    Date::parse("2026-12-01T00:00:00Z").expect("a time")
}

impl Fixture {
    /// Installs version 1.0.0 with these files.
    pub fn new(installed: Files) -> Self {
        Self::at("app/", installed, |app| {
            let program = app.join("acme");
            let place = Place::of(&program, None, "linux").expect("a place");
            (program, place)
        })
    }

    pub fn at(root: &str, installed: Files, place: impl FnOnce(&Path) -> (PathBuf, Place)) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("update \u{e9} #1 ")
            .tempdir()
            .expect("temp dir");
        let app = dir.path().join(root);
        for (name, body) in installed {
            let path = app.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            std::fs::write(path, body).expect("written");
        }
        let (program, place) = place(&app);
        let server = Server::start();
        let key = Key::generate().expect("a key");
        let config = Config {
            url: format!("{}/feed/{{channel}}/{{target}}", server.url),
            public_key: key.public(),
            app_id: APP.into(),
            version: "1.0.0".into(),
            target: TARGET.into(),
            channel: String::new(),
            state: StateDir::new(dir.path().join("state")),
            cache: dir.path().join("cache"),
            program,
            place,
            agent: ureq::Agent::new_with_defaults(),
            insecure: true,
            log: Arc::new(|line| println!("{line}")),
        };
        Self {
            dir,
            server,
            key,
            config,
            feed: Feed::default(),
        }
    }

    pub fn sign(&self, version: &str, file: &[u8]) -> String {
        let of = Artifact {
            app_id: APP,
            target: TARGET,
            version,
        };
        self.key.sign(&of, file).expect("signed")
    }

    /// Publishes a version whose file has this name.
    pub fn publish(&mut self, version: &str, name: &str, file: Vec<u8>) {
        self.feed = Feed {
            version: version.into(),
            url: format!("/files/{name}"),
            signature: self.sign(version, &file),
            size: file.len() as u64,
            ..Feed::default()
        };
        self.server
            .put(&format!("/files/{name}").to_lowercase(), file);
        self.tell();
    }

    /// Writes the feed as it is now.
    pub fn tell(&self) {
        let json = serde_json::to_vec(&self.feed).expect("json");
        self.server.put("/feed/stable/linux-amd64", json);
    }

    pub fn app(&self) -> PathBuf {
        self.dir.path().join("app")
    }

    /// Every file of the installed app with its content, links with where they
    /// go.
    pub fn installed(&self) -> Vec<(String, String)> {
        files(&self.app())
    }
}

pub fn files(root: &Path) -> Vec<(String, String)> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(at).expect("a directory").flatten() {
            let path = entry.path();
            let name = path.strip_prefix(root).expect("inside");
            let name = name.to_string_lossy().replace('\\', "/");
            let kind = entry.file_type().expect("a kind");
            if kind.is_dir() {
                walk(root, &path, out);
            } else if kind.is_symlink() {
                let to = std::fs::read_link(&path).expect("a link");
                out.push((name, format!("-> {}", to.display())));
            } else {
                let body = std::fs::read(&path).expect("a file");
                out.push((name, String::from_utf8_lossy(&body).into_owned()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

pub fn pairs(files: Files) -> Vec<(String, String)> {
    let mut all: Vec<_> = files
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect();
    all.sort();
    all
}
