//! What runs a server bundle: the sidecar process, or the engines in this one.

use std::path::Path;

use hyper::Request;

use crate::body::{Body, Response};
use crate::embedded::{self, Engines};
use crate::sidecar::{Sidecar, SidecarError};

#[derive(Clone)]
pub enum Js {
    Sidecar(Sidecar),
    Engines(Engines),
}

impl Js {
    /// Waits until it can take requests.
    pub async fn ready(&self) -> Result<(), SidecarError> {
        match self {
            Js::Sidecar(s) => s.port().await.map(drop),
            Js::Engines(_) => Ok(()),
        }
    }

    /// Sends it a request (see [`crate::sidecar`] for the routes).
    pub async fn send(
        &self,
        route: &'static str,
        req: Request<Body>,
    ) -> Result<Response, SidecarError> {
        match self {
            Js::Sidecar(s) => s.send(route, req).await,
            Js::Engines(e) => e.send(route, req).await,
        }
    }

    pub async fn post_json(
        &self,
        route: &'static str,
        v: &serde_json::Value,
    ) -> Result<Response, SidecarError> {
        match self {
            Js::Sidecar(s) => s.post_json(route, v).await,
            Js::Engines(e) => {
                let body = Body::full(v.to_string());
                let req = Request::post("/").body(body).expect("valid request");
                e.send(route, req).await
            }
        }
    }
}

/// Whether some of the server actions in a directory (`.krate/actions`) run in
/// the sidecar, and whether some run here.
pub fn action_runtimes(dir: &Path) -> (bool, bool) {
    let files = action_files(dir);
    let here = files.iter().filter(|(_, f)| embedded::runs_here(f)).count();
    (here < files.len(), here > 0)
}

/// The bundle of each server action, by its id.
pub(crate) fn action_files(dir: &Path) -> Vec<(String, std::path::PathBuf)> {
    let manifest: serde_json::Value = std::fs::read(dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let actions = manifest["actions"].as_array().into_iter().flatten();
    actions
        .filter_map(|a| Some((a["id"].as_str()?.to_owned(), dir.join(a["file"].as_str()?))))
        .collect()
}
