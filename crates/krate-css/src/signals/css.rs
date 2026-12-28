//! The generated CSS signal stylesheet (Go css.go).

use std::collections::BTreeSet;
use std::rc::Rc;

use super::{Atom, CLASS_PREFIX, Condition, Kind, Scope, StyleMode, sanitize_token};
use super::{COMPAT_LEGACY_PREFIX, COMPAT_MODERN_PREFIX};

const ACTIVE_TRIGGER_DECL: &str = "color:var(--krate-css-active-fg,inherit);font-weight:600;--krate-active:1;--krate-active-color:var(--krate-css-active,var(--krate-primary,#c2410c));--krate-active-bg:#c2410c26;--krate-active-bg:color-mix(in srgb,var(--krate-css-active,var(--krate-primary,#c2410c)) 15%,transparent)";

/// The base rule for the visually hidden controller inputs.
pub const HIDDEN_CSS: &str = ".krc-h{position:absolute;width:1px;height:1px;margin:-1px;padding:0;border:0;clip:rect(0 0 0 0);overflow:hidden;white-space:nowrap}";

const FOCUS_MARKER_CSS: &str =
    ".krc-f{outline:2px solid var(--krate-focus-ring,#c2410c);outline-offset:2px}";

/// The shared rule rendering `--krate-current` as text.
pub const LIVE_TEXT_CSS: &str = ".krc-live::after{content:var(--krate-current,\"\")}";

/// The stylesheet in the default (modern) mode.
pub fn stylesheet(scopes: &[Rc<Scope>], conditions: &[Rc<Condition>]) -> String {
    stylesheet_mode(scopes, conditions, StyleMode::Modern)
}

/// The stylesheet for scopes and their matched conditions, in a
/// deterministic order. Empty when there are no scopes.
pub fn stylesheet_mode(
    scopes: &[Rc<Scope>],
    conditions: &[Rc<Condition>],
    mode: StyleMode,
) -> String {
    if scopes.is_empty() {
        return String::new();
    }
    let mut b = String::new();
    b.push_str(HIDDEN_CSS);
    b.push('\n');
    match mode {
        StyleMode::Legacy => {
            b.push_str(&state_css(scopes, conditions, StyleMode::Legacy));
            b.push_str(&tail_css(scopes));
        }
        StyleMode::Hybrid => {
            b.push_str(COMPAT_MODERN_PREFIX);
            b.push_str(&state_css(scopes, conditions, StyleMode::Modern));
            b.push_str("}\n");
            b.push_str(COMPAT_LEGACY_PREFIX);
            b.push_str(&state_css(scopes, conditions, StyleMode::Legacy));
            b.push_str("}\n");
            b.push_str(&tail_css(scopes));
        }
        StyleMode::Modern => {
            b.push_str(&state_css(scopes, conditions, StyleMode::Modern));
            b.push_str(&tail_css(scopes));
            b.push_str(&no_has_fallback(scopes, conditions));
        }
    }
    b
}

fn state_css(scopes: &[Rc<Scope>], conditions: &[Rc<Condition>], mode: StyleMode) -> String {
    let mut b = String::new();
    for s in scopes {
        b.push_str(&s.css(mode));
        b.push_str(&s.focus_css(mode));
        b.push_str(&s.anchor_css(mode));
        b.push_str(&s.transition_css());
    }
    if mode == StyleMode::Legacy {
        b.push_str(FOCUS_MARKER_CSS);
        b.push('\n');
    }
    for c in sorted_conditions(conditions) {
        if c.needs_explicit_rule() {
            b.push_str(&c.css(mode));
        }
    }
    b
}

fn tail_css(scopes: &[Rc<Scope>]) -> String {
    let mut b = String::new();
    if uses_live_text(scopes) {
        b.push_str(LIVE_TEXT_CSS);
        b.push('\n');
    }
    b.push_str(&disabled_css(scopes));
    b
}

fn disabled_css(scopes: &[Rc<Scope>]) -> String {
    let parts: Vec<String> = scopes
        .iter()
        .flat_map(|s| {
            s.disabled
                .iter()
                .map(move |opt| format!(".{} .{}", s.class, s.trigger_class(opt)))
        })
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    parts.join(",") + "{pointer-events:none;opacity:.5}\n"
}

/// Reveals every panel wrapper when the browser lacks `:has()`.
pub fn no_has_fallback(scopes: &[Rc<Scope>], conditions: &[Rc<Condition>]) -> String {
    let sel = reveal_selector_set(scopes, conditions);
    if sel.is_empty() {
        return String::new();
    }
    format!("@supports not selector(:has(*)){{{sel}{{display:contents}}}}\n")
}

/// The unconditional reveal-all rule (legacy `<noscript>` fallback).
pub fn reveal_css(scopes: &[Rc<Scope>], conditions: &[Rc<Condition>]) -> String {
    let sel = reveal_selector_set(scopes, conditions);
    if sel.is_empty() {
        return String::new();
    }
    format!("{sel}{{display:contents}}\n")
}

fn reveal_selector_set(scopes: &[Rc<Scope>], conditions: &[Rc<Condition>]) -> String {
    let mut set = BTreeSet::new();
    for s in scopes {
        for opt in &s.options {
            set.insert(format!(
                ".{} .{}",
                s.class,
                s.panel_wrapper_class(opt, false)
            ));
            set.insert(format!(
                ".{} .{}",
                s.class,
                s.panel_wrapper_class(opt, true)
            ));
        }
    }
    for c in conditions {
        if let Some(o) = c.owning_scope() {
            set.insert(format!(".{} .{}", o.class, c.class));
        }
    }
    set.into_iter().collect::<Vec<_>>().join(",")
}

fn sorted_conditions(conditions: &[Rc<Condition>]) -> Vec<Rc<Condition>> {
    let mut out = conditions.to_vec();
    out.sort_by(|a, b| {
        let ai = a.owning_scope().map_or(0, |s| s.index);
        let bi = b.owning_scope().map_or(0, |s| s.index);
        ai.cmp(&bi).then(a.expr_idx.cmp(&b.expr_idx))
    });
    out
}

/// Whether any scope renders a bare getter as live text.
pub fn uses_live_text(scopes: &[Rc<Scope>]) -> bool {
    scopes.iter().any(|s| s.live_text)
}

impl Condition {
    /// Whether the condition needs its own hide and show rules beyond the
    /// per-scope rules (negated choice atoms and compound conditions).
    pub(crate) fn needs_explicit_rule(&self) -> bool {
        if !self.simple() {
            return true;
        }
        let at = &self.terms[0][0];
        at.scope.is_choice_like() && at.negated
    }

    fn css(&self, mode: StyleMode) -> String {
        let Some(owner) = self.owning_scope() else {
            return String::new();
        };
        let mut b = format!(".{} .{}{{display:none}}\n", owner.class, self.class);
        for (i, term) in self.terms.iter().enumerate() {
            if i > 0 {
                b.push(',');
            }
            b.push('.');
            b.push_str(&owner.class);
            for at in term {
                b.push_str(&at.selector(mode));
            }
            b.push_str(" .");
            b.push_str(&self.class);
        }
        b.push_str("{display:contents}\n");
        b
    }
}

impl Atom {
    fn selector(&self, mode: StyleMode) -> String {
        let ctrl = self.controller_sel();
        if mode == StyleMode::Legacy {
            if self.negated {
                return format!(":not({ctrl}-on)");
            }
            return format!("{ctrl}-on");
        }
        if self.negated {
            return format!(":not(:has({ctrl}:checked))");
        }
        format!(":has({ctrl}:checked)")
    }

    fn controller_sel(&self) -> String {
        if self.scope.is_choice_like() {
            format!(".{}", self.scope.radio_class(&self.option))
        } else {
            format!(".{}", self.scope.checkbox_class(&self.option))
        }
    }
}

fn anchor_decl(side: &str) -> &'static str {
    match side {
        "bottom" => "top:anchor(bottom);justify-self:anchor-center",
        "bottom-start" => "top:anchor(bottom);left:anchor(left)",
        "bottom-end" => "top:anchor(bottom);right:anchor(right)",
        "top" => "bottom:anchor(top);justify-self:anchor-center",
        "top-start" => "bottom:anchor(top);left:anchor(left)",
        "top-end" => "bottom:anchor(top);right:anchor(right)",
        "right" => "left:anchor(right);align-self:anchor-center",
        "left" => "right:anchor(left);align-self:anchor-center",
        _ => "",
    }
}

/// Go's strconv.FormatFloat(f, 'f', 1, 64) with a trailing ".0" trimmed.
fn round1(f: f64) -> String {
    let v = format!("{f:.1}");
    v.strip_suffix(".0").map(str::to_string).unwrap_or(v)
}

impl Scope {
    fn state_frag(&self, mode: StyleMode, ctrl: &str, negated: bool) -> String {
        if mode == StyleMode::Legacy {
            if negated {
                return format!(":not(.{ctrl}-on)");
            }
            return format!(".{ctrl}-on");
        }
        if negated {
            return format!(":not(:has(.{ctrl}:checked))");
        }
        format!(":has(.{ctrl}:checked)")
    }

    fn trigger_sel(&self, mode: StyleMode, ctrl: &str, option: &str) -> String {
        let t = self.trigger_class(option);
        let c = &self.class;
        if mode == StyleMode::Legacy {
            return format!(".{c}.{ctrl}-on .{t},.{c}.{t}.{ctrl}-on");
        }
        format!(".{c}:has(.{ctrl}:checked) .{t},.{c}.{t}:has(.{ctrl}:checked)")
    }

    fn focus_css(&self, mode: StyleMode) -> String {
        if mode == StyleMode::Legacy {
            return String::new();
        }
        let mut b = String::new();
        let c = &self.class;
        for opt in &self.options {
            let ctrl = if self.is_choice_like() {
                self.radio_class(opt)
            } else {
                self.checkbox_class(opt)
            };
            let t = self.trigger_class(opt);
            b.push_str(&format!(
                ".{c}:has(.{ctrl}:focus-visible) .{t},.{c}.{t}:has(.{ctrl}:focus-visible)"
            ));
            b.push_str("{outline:2px solid var(--krate-focus-ring,#c2410c);outline-offset:2px}\n");
        }
        b
    }

    fn anchor_css(&self, mode: StyleMode) -> String {
        if self.anchor.is_empty() || mode == StyleMode::Legacy {
            return String::new();
        }
        let decl = anchor_decl(&self.anchor);
        if decl.is_empty() {
            return String::new();
        }
        let mut b = String::new();
        let alt = self.trigger_alt_class("");
        let c = &self.class;
        for opt in &self.options {
            if *opt == self.sentinel {
                continue;
            }
            let anchor = format!("--{c}-{}", sanitize_token(opt));
            b.push_str(&format!(
                ".{c} .{}:not(.{alt}){{anchor-name:{anchor}}}\n",
                self.trigger_class(opt)
            ));
            b.push_str(&format!(
                ".{c} .{}>*{{position-anchor:{anchor};{decl}}}\n",
                self.panel_wrapper_class(opt, false)
            ));
        }
        b
    }

    fn transition_css(&self) -> String {
        if !self.transition {
            return String::new();
        }
        let mut b = String::new();
        for opt in &self.options {
            if *opt == self.sentinel {
                continue;
            }
            let child = format!(
                ".{} .{}>*",
                self.class,
                self.panel_wrapper_class(opt, false)
            );
            b.push_str(&format!(
                "{child}{{transition:opacity .18s ease,translate .18s ease}}\n"
            ));
            b.push_str(&format!(
                "@starting-style{{{child}{{opacity:0;translate:0 -.25rem}}}}\n"
            ));
        }
        if b.is_empty() {
            return String::new();
        }
        format!("@media (prefers-reduced-motion:no-preference){{\n{b}}}\n")
    }

    fn css(&self, mode: StyleMode) -> String {
        match self.kind {
            Kind::Choice | Kind::Group => self.choice_css(mode),
            Kind::Range => self.range_css(mode),
            Kind::Stack => self.choice_css(mode),
            Kind::Toggle => self.toggle_css(mode),
            Kind::Flags => self.flags_css(mode),
        }
    }

    fn range_css(&self, mode: StyleMode) -> String {
        let css = self.choice_css(mode);
        let n = self.options.len();
        if n < 2 {
            return css;
        }
        let mut b = css;
        let c = &self.class;
        for (i, opt) in self.options.iter().enumerate() {
            let pct = round1(i as f64 * 100.0 / (n - 1) as f64);
            b.push_str(&format!(
                ".{c}{} .{CLASS_PREFIX}-fill{{width:{pct}%}}\n",
                self.state_frag(mode, &self.radio_class(opt), false)
            ));
        }
        for dir in ["inc", "dec"] {
            b.push_str(&format!(".{c} .{c}-st-{dir}>*{{display:none}}\n"));
            for (i, opt) in self.options.iter().enumerate() {
                b.push_str(&format!(
                    ".{c}{} .{c}-st-{dir}>*:nth-child({}){{display:inline-block}}\n",
                    self.state_frag(mode, &self.radio_class(opt), false),
                    i + 1
                ));
            }
        }
        b
    }

    fn choice_css(&self, mode: StyleMode) -> String {
        let mut b = String::new();
        let c = &self.class;
        for (i, opt) in self.options.iter().enumerate() {
            if i > 0 {
                b.push(',');
            }
            b.push_str(&format!(".{c} .{}", self.panel_wrapper_class(opt, false)));
        }
        b.push_str("{display:none}\n");
        for (i, opt) in self.options.iter().enumerate() {
            if i > 0 {
                b.push(',');
            }
            b.push_str(&format!(
                ".{c}{} .{}",
                self.state_frag(mode, &self.radio_class(opt), false),
                self.panel_wrapper_class(opt, false)
            ));
        }
        b.push_str("{display:contents}\n");
        for opt in &self.options {
            b.push_str(&self.trigger_sel(mode, &self.radio_class(opt), opt));
            b.push_str(&format!("{{{ACTIVE_TRIGGER_DECL}}}\n"));
        }
        if self.kind == Kind::Group {
            for opt in &self.options {
                if *opt == self.sentinel {
                    continue;
                }
                b.push_str(&format!(
                    ".{c} .{}{{display:none}}\n",
                    self.trigger_alt_class(opt)
                ));
            }
            for opt in &self.options {
                if *opt == self.sentinel {
                    continue;
                }
                let frag = self.state_frag(mode, &self.radio_class(opt), false);
                b.push_str(&format!(
                    ".{c}{frag} .{}{{display:inline-flex;{ACTIVE_TRIGGER_DECL}}}\n",
                    self.trigger_alt_class(opt)
                ));
                b.push_str(&format!(
                    ".{c}{frag} .{}:not(.{}){{display:none}}\n",
                    self.trigger_class(opt),
                    self.trigger_alt_class(opt)
                ));
            }
        }
        b.push_str(&self.vars_css(mode));
        b
    }

    fn vars_css(&self, mode: StyleMode) -> String {
        if !self.is_choice_like() {
            return String::new();
        }
        let mut b = String::new();
        for opt in &self.options {
            let mut decl = format!("--krate-current:\"{opt}\";");
            if let Some(vars) = &self.vars {
                for (k, m) in vars {
                    if let Some(v) = m.get(opt) {
                        decl.push_str(&format!("{k}:{v};"));
                    }
                }
            }
            b.push_str(&format!(
                ".{}{}{{{decl}}}\n",
                self.class,
                self.state_frag(mode, &self.radio_class(opt), false)
            ));
        }
        b
    }

    fn toggle_css(&self, mode: StyleMode) -> String {
        let mut b = String::new();
        let cb = self.checkbox_class("");
        let on = self.panel_wrapper_class("on", false);
        let off = self.panel_wrapper_class("on", true);
        let c = &self.class;
        b.push_str(&format!(".{c} .{on},.{c} .{off}{{display:none}}\n"));
        b.push_str(&format!(".{c}{} .{on}", self.state_frag(mode, &cb, false)));
        b.push_str(&format!(",.{c}{} .{off}", self.state_frag(mode, &cb, true)));
        b.push_str("{display:contents}\n");
        b.push_str(&self.trigger_sel(mode, &cb, ""));
        b.push_str(&format!("{{{ACTIVE_TRIGGER_DECL}}}\n"));
        b.push_str(&self.toggle_vars_css(mode, &cb));
        b
    }

    fn toggle_vars_css(&self, mode: StyleMode, cb: &str) -> String {
        let mut on_decl = "--krate-current:\"on\";".to_string();
        let mut off_decl = "--krate-current:\"off\";".to_string();
        if let Some(vars) = &self.vars {
            for (k, m) in vars {
                if let Some(v) = m.get("on") {
                    on_decl.push_str(&format!("{k}:{v};"));
                }
                if let Some(v) = m.get("off") {
                    off_decl.push_str(&format!("{k}:{v};"));
                }
            }
        }
        let c = &self.class;
        format!(
            ".{c}{}{{{on_decl}}}\n.{c}{}{{{off_decl}}}\n",
            self.state_frag(mode, cb, false),
            self.state_frag(mode, cb, true)
        )
    }

    fn flags_css(&self, mode: StyleMode) -> String {
        let mut b = String::new();
        let c = &self.class;
        for opt in &self.options {
            let on = self.panel_wrapper_class(opt, false);
            let off = self.panel_wrapper_class(opt, true);
            let cb = self.checkbox_class(opt);
            b.push_str(&format!(".{c} .{on},.{c} .{off}{{display:none}}\n"));
            b.push_str(&format!(".{c}{} .{on}", self.state_frag(mode, &cb, false)));
            b.push_str(&format!(",.{c}{} .{off}", self.state_frag(mode, &cb, true)));
            b.push_str("{display:contents}\n");
            b.push_str(&self.trigger_sel(mode, &cb, opt));
            b.push_str(&format!("{{{ACTIVE_TRIGGER_DECL}}}\n"));
        }
        b
    }
}
