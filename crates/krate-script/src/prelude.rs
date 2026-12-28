// The platform layer as one script. The build script compiles it ahead, and
// the engine compiles it when it cannot read what that made. Both include this
// file.

const PRELUDE: &[&str] = &[
    include_str!("js/10-core.js"),
    include_str!("js/20-dom.js"),
    include_str!("js/30-html.js"),
    include_str!("js/35-shadow.js"),
    include_str!("js/40-window.js"),
    include_str!("js/46-animations-lazy.js"),
    include_str!("js/50-net.js"),
    include_str!("js/60-boot.js"),
];

/// The name of the script in stack traces.
const PRELUDE_NAME: &str = "krate:prelude";

/// A script whose value is the function that installs the layer.
fn prelude_source() -> String {
    format!(
        "(function (n) {{ 'use strict';\n{}\n}})",
        PRELUDE.join("\n")
    )
}

/// The animations of scripts, a script of their own that runs when a page
/// first asks for one. What the platform layer has in its scope is given to it.
fn animations_source() -> String {
    format!(
        "(function (scope) {{ 'use strict';
const {{ n, kId, wrap, mixin, domError, queueTask, queueMicrotask, setTimeout, clearTimeout, performance, Element, Document, EventTarget, Event }} = scope;
{}
return {{ startAnimations, Animation, AnimationEffect, AnimationPlaybackEvent, AnimationTimeline, CSSAnimation, CSSTransition, DocumentTimeline, KeyframeEffect }};
}})",
        include_str!("js/45-animations.js")
    )
}

/// The name of that script in stack traces.
const ANIMATIONS_NAME: &str = "krate:animations";
