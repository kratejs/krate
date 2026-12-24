//! Trial: the client JavaScript of a page, as the bundler wrote it, compiled
//! to Rust. `survey` counts what the scripts of a built site use.

pub mod analyze;
pub mod compile;
mod data;
pub mod direct;
pub mod plan;
pub mod lacks;
pub mod project;
pub mod site;
pub mod survey;
mod types;
pub mod web;
