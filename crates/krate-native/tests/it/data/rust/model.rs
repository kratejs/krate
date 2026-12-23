use std::time::SystemTime;

use krate::prelude::*;

/// Something to do.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: u64,
    pub title: String,
    pub created_at: SystemTime,
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub icon: Vec<u8>,
    pub state: State,
    pub parent: Option<Box<Task>>,
    #[serde(skip)]
    pub secret: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum State {
    Open,
    DoneBy { user_name: String },
    Due(Due),
}

#[derive(Serialize, Deserialize)]
pub struct Due {
    pub at: Date,
}

#[derive(Serialize, Deserialize)]
pub enum Filter {
    All,
    #[serde(rename = "by-tag")]
    Tag(String),
    Between(u32, u32),
}

#[derive(Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub filter: Filter,
}

impl Task {
    pub fn new(id: u64, title: &str) -> Self {
        Self {
            id,
            title: title.into(),
            created_at: SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(1500),
            note: None,
            tags: Vec::new(),
            icon: Vec::new(),
            state: State::Open,
            parent: None,
            secret: 9,
        }
    }
}
