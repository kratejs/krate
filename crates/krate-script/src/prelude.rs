// The platform layer as one script. The build script compiles it ahead, and
// the engine compiles it when it cannot read what that made. Both include this
// file.

const PRELUDE: &[&str] = &[
    include_str!("js/10-core.js"),
    include_str!("js/20-dom.js"),
    include_str!("js/30-html.js"),
    include_str!("js/35-shadow.js"),
    include_str!("js/40-window.js"),
    include_str!("js/45-animations.js"),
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
