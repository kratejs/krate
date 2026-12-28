//! Stylesheet compatibility modes (Go mode.go).

/// How CSS-signal stylesheets are emitted for browser compatibility.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StyleMode {
    /// `:has()`-based selectors (the zero-JS default).
    #[default]
    Modern,
    /// Class-based selectors driven by the scoped shim.
    Legacy,
    /// Both, wrapped in `@supports selector(:has(*))`.
    Hybrid,
}

impl StyleMode {
    /// Maps a config string ("modern" | "legacy" | "hybrid"), defaulting
    /// to modern.
    pub fn parse(s: &str) -> StyleMode {
        match s.trim().to_lowercase().as_str() {
            "legacy" => StyleMode::Legacy,
            "hybrid" => StyleMode::Hybrid,
            _ => StyleMode::Modern,
        }
    }

    /// The config token for the mode.
    pub fn as_str(self) -> &'static str {
        match self {
            StyleMode::Legacy => "legacy",
            StyleMode::Hybrid => "hybrid",
            StyleMode::Modern => "modern",
        }
    }

    /// Whether the mode needs the legacy scoped shim.
    pub fn needs_shim(self) -> bool {
        matches!(self, StyleMode::Legacy | StyleMode::Hybrid)
    }
}

impl std::fmt::Display for StyleMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Go's ParseStyleMode.
pub fn parse_style_mode(s: &str) -> StyleMode {
    StyleMode::parse(s)
}

/// Opens the hybrid block for `:has()` browsers (with its sentinel comment).
pub const COMPAT_MODERN_PREFIX: &str = "@supports selector(:has(*)){/*krate:modern*/";
/// Opens the hybrid block for browsers without `:has()`.
pub const COMPAT_LEGACY_PREFIX: &str = "@supports not selector(:has(*)){/*krate:legacy*/";
