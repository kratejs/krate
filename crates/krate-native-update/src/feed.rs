use serde::{Deserialize, Serialize};
use url::Url;

use crate::rollout::{DEFAULT_CHANNEL, Rollout};
use crate::sign::is_signature;
use crate::version::Version;
use crate::{Error, Result};

/// What the address of a feed answers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Feed {
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pub_date: String,
    /// Where the file is, also relative to the feed.
    pub url: String,
    pub signature: String,
    /// Zero when it is not known.
    #[serde(skip_serializing_if = "is_zero")]
    pub size: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<FeedPatch>,
    /// Without one everybody gets the update.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollout: Option<Rollout>,
    /// Everybody gets the update, whatever the rollout says.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub critical: bool,
    /// So does everybody with an older version than this one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_version: String,
}

/// A smaller file for those who have a certain version.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedPatch {
    pub from: String,
    pub url: String,
    pub signature: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub size: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sha512: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Feed {
    pub fn parse(json: &[u8]) -> Result<Self> {
        let feed: Self = serde_json::from_slice(json)
            .map_err(|e| Error::failed(format!("the feed is not valid: {e}")))?;
        feed.check()?;
        Ok(feed)
    }

    pub fn check(&self) -> Result<()> {
        let version = |name: &str, text: &str| match Version::parse(text) {
            Some(_) => Ok(()),
            None => Err(Error::failed(format!(
                "the {name} {text:?} of the feed is not a semantic version"
            ))),
        };
        version("version", &self.version)?;
        if !self.min_version.is_empty() {
            version("min_version", &self.min_version)?;
        }
        if self.url.is_empty() {
            return Err(Error::failed("the feed has no url"));
        }
        if !is_signature(&self.signature) {
            let why = "the signature of the feed is not one of Ed25519 in base64";
            return Err(Error::failed(why));
        }
        self.rollout.as_ref().map_or(Ok(()), Rollout::check)
    }
}

/// Fills in the address of a feed.
pub fn expand_url(template: &str, target: &str, version: &str, channel: &str) -> String {
    let channel = if channel.is_empty() {
        DEFAULT_CHANNEL
    } else {
        channel
    };
    // As one part of a path, in which a plus or a slash means nothing.
    let part = |text: &str| {
        let mut url = Url::parse("x:/").expect("a constant");
        if let Ok(mut path) = url.path_segments_mut() {
            path.clear().push(text);
        }
        url.path().trim_start_matches('/').to_owned()
    };
    template
        .replace("{target}", &part(target))
        .replace("{version}", &part(version))
        .replace("{channel}", &part(channel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeds_are_checked() {
        let signature = crate::Key::generate().expect("a key");
        let of = crate::Artifact {
            app_id: "a",
            target: "t",
            version: "1.0.0",
        };
        let signature = signature.sign(&of, &b""[..]).expect("signed");
        let good =
            format!(r#"{{"version":"1.0.0","url":"a.zip","signature":"{signature}","new":1}}"#);
        let feed = Feed::parse(good.as_bytes()).expect("a feed");
        assert_eq!((feed.size, feed.critical, feed.rollout), (0, false, None));
        for (part, other) in [
            (r#""1.0.0""#, r#""one""#),
            (r#""a.zip""#, r#""""#),
            (&*signature, "AAAA"),
            (r#""new":1"#, r#""size":-1"#),
            (r#""new":1"#, r#""min_version":"x""#),
            (r#""new":1"#, r#""rollout":{"percentage":101}"#),
            (r#""new":1"#, "new"),
        ] {
            let bad = good.replace(part, other);
            Feed::parse(bad.as_bytes()).expect_err(other);
        }
    }

    #[test]
    fn addresses_are_filled_in() {
        let url = expand_url(
            "https://u.test/{channel}/{target}/{version}",
            "linux-amd64",
            "1.0.0+a/b",
            "",
        );
        assert_eq!(url, "https://u.test/stable/linux-amd64/1.0.0+a%2Fb");
        assert_eq!(expand_url("{channel}", "", "", "beta"), "beta");
    }
}
