//! Enable the dom to participate in styling by servo
//!

mod device;
mod dom;
mod prefs;
mod presentational_hints;
#[cfg(feature = "svg")]
mod svg_attrs;
mod traversal;
mod user_agent;

pub(crate) use device::{DeviceChanges, make_device, make_media_data};
pub(crate) use dom::{BlitzNode, CONTAINER_QUERIED};
pub(crate) use traversal::RegisteredPaintersImpl;
pub(crate) use traversal::relative_selector_invalidated_at;
pub(crate) use prefs::init_stylo_prefs;
pub(crate) use presentational_hints::PresentationalHints;
pub use user_agent::UserAgentStylesheet;
