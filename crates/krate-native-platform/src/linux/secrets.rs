//! The Secret Service of gnome-keyring, KWallet or KeePassXC.
//!
//! The session is a plain one: the bus belongs to the user, as the secrets
//! do.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Type, Value};

use super::bus;
use crate::{Error, Result};

const NAME: &str = "org.freedesktop.secrets";
/// How long the user may take to unlock the keyring.
const PROMPT: Duration = Duration::from_secs(120);
/// How long the answer of [`available`] holds.
const FRESH: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize, Type)]
struct Secret {
    session: OwnedObjectPath,
    parameters: Vec<u8>,
    value: Vec<u8>,
    content_type: String,
}

#[zbus::proxy(
    interface = "org.freedesktop.Secret.Service",
    default_service = "org.freedesktop.secrets",
    default_path = "/org/freedesktop/secrets",
    gen_blocking = false
)]
trait Service {
    fn open_session(
        &self,
        algorithm: &str,
        input: &Value<'_>,
    ) -> zbus::Result<(OwnedValue, OwnedObjectPath)>;
    fn search_items(
        &self,
        attributes: &HashMap<&str, &str>,
    ) -> zbus::Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)>;
    fn unlock(
        &self,
        objects: &[OwnedObjectPath],
    ) -> zbus::Result<(Vec<OwnedObjectPath>, OwnedObjectPath)>;
    fn read_alias(&self, name: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Secret.Collection",
    default_service = "org.freedesktop.secrets",
    gen_blocking = false
)]
trait Collection {
    fn create_item(
        &self,
        properties: &HashMap<&str, Value<'_>>,
        secret: &Secret,
        replace: bool,
    ) -> zbus::Result<(OwnedObjectPath, OwnedObjectPath)>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Secret.Item",
    default_service = "org.freedesktop.secrets",
    gen_blocking = false
)]
trait Item {
    fn get_secret(&self, session: &ObjectPath<'_>) -> zbus::Result<Secret>;
    fn delete(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Secret.Prompt",
    default_service = "org.freedesktop.secrets",
    gen_blocking = false
)]
trait Prompt {
    fn prompt(&self, window: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn completed(&self, dismissed: bool, result: Value<'_>) -> zbus::Result<()>;
}

fn failed(e: zbus::Error) -> Error {
    if bus::nobody(&e) {
        Error::Unsupported("a credential store without gnome-keyring, KWallet or KeePassXC".into())
    } else {
        Error::failed(format!("the keyring: {e}"))
    }
}

/// `/` stands for no object.
fn some(path: &OwnedObjectPath) -> bool {
    path.as_str() != "/"
}

fn attributes<'a>(service: &'a str, key: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("service", service), ("username", key)])
}

/// One session, which ends with its connection.
struct Session {
    bus: Connection,
    service: ServiceProxy<'static>,
    path: OwnedObjectPath,
}

impl Session {
    async fn open() -> Result<Self> {
        let bus = bus::session("a credential store").await?;
        let open = async {
            let service = ServiceProxy::new(&bus).await?;
            let (_, path) = service.open_session("plain", &Value::from("")).await?;
            zbus::Result::Ok((service, path))
        };
        let (service, path) = open.await.map_err(failed)?;
        Ok(Self { bus, service, path })
    }

    /// Lets the keyring ask the user, if it wants to.
    async fn prompt(&self, path: OwnedObjectPath) -> Result<()> {
        if !some(&path) {
            return Ok(());
        }
        let ask = async {
            let prompt = PromptProxy::new(&self.bus, path).await?;
            // Before the question, or a quick answer is missed.
            let mut answers = prompt.receive_completed().await?;
            prompt.prompt("").await?;
            let answer = answers.next().await.ok_or(zbus::Error::InvalidReply)?;
            zbus::Result::Ok(*answer.args()?.dismissed())
        };
        match tokio::time::timeout(PROMPT, ask).await {
            Ok(Ok(false)) => Ok(()),
            Ok(Ok(true)) => Err(Error::failed("the keyring was not unlocked")),
            Ok(Err(e)) => Err(failed(e)),
            Err(_) => Err(Error::failed("nobody answered the question of the keyring")),
        }
    }

    async fn unlock(&self, objects: &[OwnedObjectPath]) -> Result<()> {
        if objects.is_empty() {
            return Ok(());
        }
        let (_, prompt) = self.service.unlock(objects).await.map_err(failed)?;
        self.prompt(prompt).await
    }

    /// The items of a key, unlocked.
    async fn find(&self, service: &str, key: &str) -> Result<Vec<OwnedObjectPath>> {
        let found = self.service.search_items(&attributes(service, key)).await;
        let (mut items, locked) = found.map_err(failed)?;
        self.unlock(&locked).await?;
        items.extend(locked);
        Ok(items)
    }

    async fn item(&self, path: OwnedObjectPath) -> Result<ItemProxy<'static>> {
        ItemProxy::new(&self.bus, path).await.map_err(failed)
    }
}

pub async fn set(service: &str, key: &str, value: &str) -> Result<()> {
    let s = Session::open().await?;
    let keyring = s.service.read_alias("default").await.map_err(failed)?;
    if !some(&keyring) {
        return Err(Error::Unsupported(
            "a credential store without a default keyring".into(),
        ));
    }
    s.unlock(std::slice::from_ref(&keyring)).await?;
    let properties = HashMap::from([
        (
            "org.freedesktop.Secret.Item.Label",
            Value::from(format!("{service}: {key}")),
        ),
        (
            "org.freedesktop.Secret.Item.Attributes",
            Value::from(attributes(service, key)),
        ),
    ]);
    let secret = Secret {
        session: s.path.clone(),
        parameters: Vec::new(),
        value: value.as_bytes().to_vec(),
        content_type: "text/plain".into(),
    };
    let create = async {
        let keyring = CollectionProxy::new(&s.bus, keyring).await?;
        keyring.create_item(&properties, &secret, true).await
    };
    let (_, prompt) = create.await.map_err(failed)?;
    s.prompt(prompt).await
}

pub async fn get(service: &str, key: &str) -> Result<Option<String>> {
    let s = Session::open().await?;
    let Some(item) = s.find(service, key).await?.into_iter().next() else {
        return Ok(None);
    };
    let secret = s.item(item).await?.get_secret(&s.path).await;
    let value = secret.map_err(failed)?.value;
    Ok(Some(String::from_utf8_lossy(&value).into_owned()))
}

pub async fn remove(service: &str, key: &str) -> Result<()> {
    let s = Session::open().await?;
    for item in s.find(service, key).await? {
        let prompt = s.item(item).await?.delete().await.map_err(failed)?;
        s.prompt(prompt).await?;
    }
    Ok(())
}

/// Whether somebody offers the service. Asked again after a while, because
/// it can be installed or started meanwhile.
pub async fn available() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::const_new(None);
    let mut last = LAST.lock().await;
    if let Some((at, there)) = *last
        && at.elapsed() < FRESH
    {
        return there;
    }
    let there = match bus::session("a credential store").await {
        Ok(bus) => bus::offers(&bus, NAME).await.unwrap_or(false),
        Err(_) => false,
    };
    *last = Some((Instant::now(), there));
    there
}
