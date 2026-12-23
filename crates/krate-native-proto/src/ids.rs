//! The table of SDK ids a page may call.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

/// One id, `krate/<area>.<operation>`.
#[derive(Debug, Clone, Deserialize)]
pub struct SdkId {
    pub id: String,
    /// The permission that gates it; empty means always allowed.
    #[serde(default)]
    pub permission: String,
    pub area: String,
    /// The `@krate/app` subpath that wraps it.
    pub module: String,
    /// The exports of that module that reach it.
    pub exports: Vec<String>,
}

static IDS: LazyLock<Vec<SdkId>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Table {
        ids: Vec<SdkId>,
    }
    // The file is compiled in, and a test reads it.
    serde_json::from_str::<Table>(include_str!("../data/ids.json"))
        .map(|t| t.ids)
        .unwrap_or_default()
});

static BY_ID: LazyLock<HashMap<&str, &SdkId>> =
    LazyLock::new(|| IDS.iter().map(|i| (i.id.as_str(), i)).collect());

pub fn sdk_ids() -> &'static [SdkId] {
    &IDS
}

pub fn lookup(id: &str) -> Option<&'static SdkId> {
    BY_ID.get(id).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::PermissionTable;

    #[test]
    fn table_is_the_one_go_uses() {
        let go = include_str!("../../../packages/native/sdk/ids.json");
        assert_eq!(
            include_str!("../data/ids.json"),
            go,
            "copy sdk/ids.json to data/ids.json"
        );
        assert_eq!(sdk_ids().len(), 220);
        let known = PermissionTable::default();
        for i in sdk_ids() {
            let p = &i.permission;
            assert!(
                p.is_empty() || known.iter().any(|k| k.name == *p),
                "{}: {p}",
                i.id
            );
        }
        assert_eq!(
            lookup("krate/fs.readFile").map(|i| i.permission.as_str()),
            Some("fs:read")
        );
        assert!(lookup("krate/fs.nope").is_none());
    }
}
