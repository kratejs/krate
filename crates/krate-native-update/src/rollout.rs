use krate_native_proto::wire::Date;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const DEFAULT_CHANNEL: &str = "stable";

/// Whether this can be the name of a channel.
pub fn is_channel(name: &str) -> bool {
    let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.len() <= 32 && name.starts_with(word) && name.chars().all(|c| word(c) || "._-".contains(c))
}

/// Offers an update to a part of the installs.
///
/// Each install has a random id. With it an install falls into the same
/// [`bucket`] of a release for as long as the part grows, and into another one
/// of the next release, so that not always the same people are first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rollout {
    /// From 0, which stops it, to 100.
    pub percentage: f64,
    /// Before this time nobody gets the update.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// The part grows from nothing to all of `percentage` in this time.
    #[serde(skip_serializing_if = "is_zero")]
    pub ramp_hours: f64,
    /// Instead of the version, for the bucket.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub salt: String,
}

fn is_zero(n: &f64) -> bool {
    *n == 0.0
}

/// The place of an install in a release, from 0 to below 100.
pub fn bucket(install: &str, salt: &str) -> f64 {
    let hash = digest(
        &SHA256,
        format!("krate-rollout-v1\n{install}\n{salt}").as_bytes(),
    );
    let first = hash.as_ref().iter().take(8);
    let number = first.fold(0u64, |n, b| n << 8 | u64::from(*b));
    // 53 bits fit a float without loss.
    (number >> 11) as f64 / (1u64 << 53) as f64 * 100.0
}

impl Rollout {
    pub(crate) fn check(&self) -> Result<()> {
        if !(0.0..=100.0).contains(&self.percentage) {
            let why = format!(
                "the rollout percentage {} is not from 0 to 100",
                self.percentage
            );
            return Err(Error::Failed(why));
        }
        if self.ramp_hours.is_nan() || self.ramp_hours < 0.0 {
            return Err(Error::failed("the ramp_hours of the rollout are negative"));
        }
        if !self.start.is_empty() && Date::parse(&self.start).is_none() {
            let why = format!("the rollout start {:?} is not an RFC 3339 time", self.start);
            return Err(Error::Failed(why));
        }
        Ok(())
    }

    /// The part that gets the update now, in percent.
    pub fn part(&self, now: Date) -> f64 {
        if self.start.is_empty() {
            return self.percentage;
        }
        let Some(start) = Date::parse(&self.start).filter(|start| now >= *start) else {
            return 0.0;
        };
        let hours = (now.millis() - start.millis()) as f64 / 3_600_000.0;
        if self.ramp_hours > 0.0 && hours < self.ramp_hours {
            return self.percentage * hours / self.ramp_hours;
        }
        self.percentage
    }

    pub fn includes(&self, install: &str, version: &str, now: Date) -> bool {
        let salt = if self.salt.is_empty() {
            version
        } else {
            &self.salt
        };
        bucket(install, salt) < self.part(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_grows_with_time() {
        let at = |text| Date::parse(text).expect("a time");
        let rollout = Rollout {
            percentage: 50.0,
            start: "2026-11-01T00:00:00Z".into(),
            ramp_hours: 10.0,
            ..Rollout::default()
        };
        rollout.check().expect("valid");
        assert_eq!(rollout.part(at("2026-10-31T23:59:59Z")), 0.0);
        assert_eq!(rollout.part(at("2026-11-01T05:00:00Z")), 25.0);
        assert_eq!(rollout.part(at("2026-11-02T00:00:00Z")), 50.0);
        let all = 0..2000;
        let inside = all.filter(|n| bucket(&format!("id-{n}"), "1.0.0") < 30.0);
        assert!((500..700).contains(&inside.count()));
        assert_ne!(bucket("a", "1.0.0"), bucket("a", "1.0.1"));
    }

    #[test]
    fn rollouts_and_channels_are_checked() {
        let with = |percentage, start: &str, ramp_hours| Rollout {
            percentage,
            start: start.into(),
            ramp_hours,
            salt: String::new(),
        };
        for bad in [
            with(-1.0, "", 0.0),
            with(100.5, "", 0.0),
            with(f64::NAN, "", 0.0),
            with(1.0, "tomorrow", 0.0),
            with(1.0, "", -1.0),
        ] {
            bad.check().expect_err("nonsense");
        }
        assert!(is_channel("stable") && is_channel("beta-2.x"));
        for bad in ["", "Beta", "-x", "a/b", &"x".repeat(33)] {
            assert!(!is_channel(bad), "{bad}");
        }
    }
}
