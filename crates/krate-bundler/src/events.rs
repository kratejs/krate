//! React DOM event names, shared by the build's event warnings (KR5001,
//! KR5002) and `krate fix` (Go: irtree/events_diag.go).

/// React DOM event props without the `on` prefix and the `Capture`
/// suffix.
pub const REACT_DOM_EVENTS: &[&str] = &[
    "Abort",
    "AnimationEnd",
    "AnimationIteration",
    "AnimationStart",
    "AuxClick",
    "BeforeInput",
    "BeforeToggle",
    "Blur",
    "CanPlay",
    "CanPlayThrough",
    "Cancel",
    "Change",
    "Click",
    "Close",
    "CompositionEnd",
    "CompositionStart",
    "CompositionUpdate",
    "ContextMenu",
    "Copy",
    "Cut",
    "DoubleClick",
    "Drag",
    "DragEnd",
    "DragEnter",
    "DragExit",
    "DragLeave",
    "DragOver",
    "DragStart",
    "Drop",
    "DurationChange",
    "Emptied",
    "Encrypted",
    "Ended",
    "Error",
    "Focus",
    "GotPointerCapture",
    "Input",
    "Invalid",
    "KeyDown",
    "KeyPress",
    "KeyUp",
    "Load",
    "LoadStart",
    "LoadedData",
    "LoadedMetadata",
    "LostPointerCapture",
    "MouseDown",
    "MouseEnter",
    "MouseLeave",
    "MouseMove",
    "MouseOut",
    "MouseOver",
    "MouseUp",
    "Paste",
    "Pause",
    "Play",
    "Playing",
    "PointerCancel",
    "PointerDown",
    "PointerEnter",
    "PointerLeave",
    "PointerMove",
    "PointerOut",
    "PointerOver",
    "PointerUp",
    "Progress",
    "RateChange",
    "Reset",
    "Resize",
    "Scroll",
    "ScrollEnd",
    "Seeked",
    "Seeking",
    "Select",
    "Stalled",
    "Submit",
    "Suspend",
    "TimeUpdate",
    "Toggle",
    "TouchCancel",
    "TouchEnd",
    "TouchMove",
    "TouchStart",
    "TransitionCancel",
    "TransitionEnd",
    "TransitionRun",
    "TransitionStart",
    "VolumeChange",
    "Waiting",
    "Wheel",
];

/// The React spelling of an event name compared case-insensitively.
pub fn react_event(name: &str) -> Option<&'static str> {
    REACT_DOM_EVENTS
        .iter()
        .find(|e| e.eq_ignore_ascii_case(name))
        .copied()
}

/// The React spelling of a lowercase DOM event prop (`onclick`,
/// `onclickcapture`), or None.
pub fn lowercase_event_replacement(prop: &str) -> Option<String> {
    if prop.len() <= 2 || !prop.starts_with("on") {
        return None;
    }
    let mut name = prop[2..].to_lowercase();
    let mut capture = false;
    if let Some(base) = name.strip_suffix("capture")
        && react_event(base).is_some()
        && base != "gotpointer"
        && base != "lostpointer"
    {
        name = base.to_owned();
        capture = true;
    }
    let want = react_event(&name)?;
    Some(format!("on{want}{}", if capture { "Capture" } else { "" }))
}

/// Splits `onClickCapture` into ("Click", true). The pointer capture
/// events keep their own `Capture` suffix.
pub fn split_event_prop(prop: &str) -> (&str, bool) {
    let name = &prop[2..];
    match name.strip_suffix("Capture") {
        Some(base) if name != "GotPointerCapture" && name != "LostPointerCapture" => (base, true),
        _ => (name, false),
    }
}
