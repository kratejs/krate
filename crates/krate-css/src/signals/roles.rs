//! ARIA role presets for CSS signal scopes (Go roles.go).

use std::collections::BTreeMap;

use super::Kind;

/// The ARIA surface a scope synthesizes for an `as` preset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Role {
    /// The preset name (the `as` value); "" for none.
    pub name: String,
    /// Role for the scope anchor.
    pub container: String,
    /// Role for each opening trigger label.
    pub trigger: String,
    /// Role for labels that close or select (closed-sentinel triggers).
    pub item: String,
    /// Role for each panel element.
    pub panel: String,
    /// Role on the hidden controller input itself.
    pub control: String,
    /// aria-orientation on the container.
    pub orientation: String,
    /// aria-haspopup on triggers.
    pub haspopup: String,
    /// Dialogs that need aria-modal="true".
    pub modal: bool,
    /// Positions the panel relative to its trigger.
    pub anchored: bool,
    /// Triggers whose aria-selected the enhancer maintains.
    pub sync_selected: bool,
    /// Triggers whose aria-expanded the enhancer maintains.
    pub sync_expanded: bool,
}

impl Role {
    /// Whether the role needs the keyboard/ARIA enhancer script.
    pub fn needs_runtime(&self) -> bool {
        !self.trigger.is_empty() || self.sync_selected || self.sync_expanded
    }
}

struct Preset {
    container: &'static str,
    trigger: &'static str,
    item: &'static str,
    panel: &'static str,
    control: &'static str,
    orientation: &'static str,
    haspopup: &'static str,
    modal: bool,
    anchored: bool,
    sync_selected: bool,
    sync_expanded: bool,
}

const NONE: Preset = Preset {
    container: "",
    trigger: "",
    item: "",
    panel: "",
    control: "",
    orientation: "",
    haspopup: "",
    modal: false,
    anchored: false,
    sync_selected: false,
    sync_expanded: false,
};

fn preset(name: &str) -> Option<Preset> {
    Some(match name {
        "radiogroup" | "radio" => Preset {
            container: "radiogroup",
            ..NONE
        },
        "tabs" | "tablist" => Preset {
            trigger: "tab",
            panel: "tabpanel",
            sync_selected: true,
            orientation: "horizontal",
            ..NONE
        },
        "listbox" => Preset {
            container: "listbox",
            trigger: "option",
            sync_selected: true,
            ..NONE
        },
        "menu" => Preset {
            trigger: "button",
            item: "menuitem",
            panel: "menu",
            haspopup: "menu",
            sync_expanded: true,
            anchored: true,
            ..NONE
        },
        "menubar" => Preset {
            trigger: "button",
            item: "menuitem",
            panel: "menu",
            haspopup: "menu",
            sync_expanded: true,
            anchored: true,
            orientation: "horizontal",
            ..NONE
        },
        "nav" => Preset {
            trigger: "button",
            sync_expanded: true,
            anchored: true,
            ..NONE
        },
        "accordion" | "disclosure" => Preset {
            trigger: "button",
            sync_expanded: true,
            ..NONE
        },
        "dialog" => Preset {
            trigger: "button",
            panel: "dialog",
            haspopup: "dialog",
            modal: true,
            sync_expanded: true,
            ..NONE
        },
        "modal" => Preset {
            trigger: "button",
            panel: "alertdialog",
            haspopup: "dialog",
            modal: true,
            sync_expanded: true,
            ..NONE
        },
        "popover" => Preset {
            trigger: "button",
            panel: "dialog",
            haspopup: "dialog",
            sync_expanded: true,
            anchored: true,
            ..NONE
        },
        "switch" => Preset {
            control: "switch",
            ..NONE
        },
        "checkbox" => NONE,
        _ => return None,
    })
}

/// Whether `as` names a supported preset.
pub fn known_role(as_: &str) -> bool {
    preset(as_).is_some()
}

/// Resolves a scope's ARIA surface: the `as` preset, cleared by
/// `aria: false`, with raw `aria: {...}` overrides on top.
pub(crate) fn role_for(
    _kind: Kind,
    as_: &str,
    aria_mode: &str,
    attrs: Option<&BTreeMap<String, String>>,
) -> Role {
    let mut r = Role::default();
    if !as_.is_empty()
        && let Some(p) = preset(as_)
    {
        r = Role {
            name: as_.to_string(),
            container: p.container.into(),
            trigger: p.trigger.into(),
            item: p.item.into(),
            panel: p.panel.into(),
            control: p.control.into(),
            orientation: p.orientation.into(),
            haspopup: p.haspopup.into(),
            modal: p.modal,
            anchored: p.anchored,
            sync_selected: p.sync_selected,
            sync_expanded: p.sync_expanded,
        };
    }
    if aria_mode == "off" {
        r = Role::default();
    }
    if let Some(attrs) = attrs {
        if let Some(v) = attrs.get("role") {
            r.trigger = v.clone();
        }
        if let Some(v) = attrs.get("panel-role") {
            r.panel = v.clone();
        }
        if let Some(v) = attrs.get("container-role") {
            r.container = v.clone();
        }
    }
    r
}
