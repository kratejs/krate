//! Module analysis: imports of known APIs, components and their tiers, and
//! reactive dependencies, all on `oxc_semantic` symbols.

pub mod api;
pub mod components;
pub mod reactivity;

pub use api::{Api, ClassHelper, Import, Imported, Imports, Library, RouteHook};
pub use components::{
    ClassComponent, Component, ComponentId, Components, Export, FunctionRef, Interactivity, Tier,
    TierConfig, TierSource, Wrappers,
};
pub use reactivity::{DepAtom, PropBinding, Reactivity};
