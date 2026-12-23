//! The parts of the platform written in JavaScript, built in; see
//! `krate_native_logic::web`.

use crate::dom::Late;
use crate::rt::ModInfo;

include!(concat!(env!("OUT_DIR"), "/parts.rs"));
