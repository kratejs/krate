//! Read AT-SPI objects without registering on the desktop bus.
use accesskit_atspi_common::{
    Adapter, AdapterCallback, AppContext, Event, FullNodeId, InterfaceSet, PlatformNode, State,
};
use krate_native_renderer::window::Access;
use serde_json::{Value, json};

impl AdapterCallback for super::Observe {
    fn register_interfaces(&self, _: &Adapter, _: FullNodeId, _: InterfaceSet) {}
    fn unregister_interfaces(&self, _: &Adapter, _: FullNodeId, _: InterfaceSet) {}
    fn emit_event(&self, _: &Adapter, _: Event) {}
}

fn snapshot(node: PlatformNode) -> Value {
    let children: Vec<_> = node.map_children(|id| id).unwrap();
    let children: Vec<_> = children
        .into_iter()
        .map(|id| snapshot(node.relative(id)))
        .collect();
    let state = node.state();
    let role = format!("{:?}", node.role().unwrap());
    let value = (role == "Entry").then(|| node.text(0, -1).unwrap());
    json!({
        "role": role, "name": node.name().unwrap(), "value": value,
        "description": node.description().unwrap(), "modal": state.contains(State::Modal),
        "focused": state.contains(State::Focused), "disabled": !state.contains(State::Enabled),
        "invalid": state.contains(State::InvalidEntry), "required": state.contains(State::Required),
        "children": children
    })
}

pub struct Inspector(Option<Adapter>);

impl Inspector {
    pub fn new() -> Self {
        Self(None)
    }

    pub fn inspect(&mut self, updates: Vec<Access>) -> Vec<Value> {
        for access in updates {
            match self.0.as_mut() {
                None => {
                    self.0 = Some(Adapter::new(
                        &AppContext::new(None),
                        super::Observe,
                        access.update,
                        access.focused,
                        Default::default(),
                        super::Observe,
                    ))
                }
                Some(adapter) => {
                    adapter.update(access.update);
                    adapter.update_window_focus_state(access.focused);
                }
            }
        }
        let adapter = self.0.as_ref().expect("the initial update");
        vec![snapshot(adapter.platform_node(adapter.root_id()))]
    }
}
