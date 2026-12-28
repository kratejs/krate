//! `@krate/3d`: a `<Canvas>` becomes `<K3dCanvas setup={...} />` whose
//! setup makes the Filament engine calls directly.

use std::collections::{BTreeSet, HashMap};

use krate_diag::{Diagnostic, Severity};
use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use oxc_syntax::symbol::SymbolId;

use super::fold::{
    Folder, Scope, Value, arr_lit, f32_lit, num_lit, obj_lit, prop_key, sig_lit, static_key,
    str_lit,
};
use super::math::{self, IDENTITY, LightKind, Mat4};
use super::{
    Assets, Attr, AttrVal, Env, Module, apply, attributes, callee, fold_attr, imported_name,
    intrinsic_name, keep_lines, literal_vec3, map_call, plain_params, returned, tag_name,
    value_imports,
};

const COMPILED_MODULE: &str = "@krate/3d/runtime/compiled";
const CANVAS_MODULE: &str = "@krate/3d/runtime/compiled-canvas";
/// The most items a constant list is unrolled into.
const MAX_LOOP_ITEMS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Canvas,
    OrbitControls,
    Environment,
    For,
}

impl Role {
    fn control_name(self) -> &'static str {
        match self {
            Role::OrbitControls => "OrbitControls",
            _ => "Environment",
        }
    }
}

/// The local bindings of `@krate/3d` exports and of a Krate `<For>`.
struct Roles {
    by_symbol: HashMap<(SymbolId, Option<String>), Role>,
    /// Named imports of the Canvas, with their declarations.
    canvas_imports: Vec<SymbolId>,
}

fn is_3d_source(src: &str) -> bool {
    src == "@krate/3d" || src == "@krate/3d/runtime"
}

fn roles(m: &Module<'_, '_>) -> Roles {
    let mut by_symbol = HashMap::new();
    let mut canvas_imports = Vec::new();
    for (decl, src) in value_imports(m.program) {
        let three = is_3d_source(src);
        if !three && !src.starts_with("@krate/") {
            continue;
        }
        for s in decl.specifiers.iter().flatten() {
            let Some(sym) = s.local().symbol_id.get() else {
                continue;
            };
            match (three, imported_name(s)) {
                (true, Some("*")) => {
                    by_symbol.insert((sym, Some("Canvas".into())), Role::Canvas);
                    by_symbol.insert((sym, Some("OrbitControls".into())), Role::OrbitControls);
                    by_symbol.insert((sym, Some("Environment".into())), Role::Environment);
                }
                (true, Some("Canvas")) => {
                    by_symbol.insert((sym, None), Role::Canvas);
                    canvas_imports.push(sym);
                }
                (true, Some("OrbitControls")) => {
                    by_symbol.insert((sym, None), Role::OrbitControls);
                }
                (true, Some("Environment")) => {
                    by_symbol.insert((sym, None), Role::Environment);
                }
                // Krate lists are `{LIST.map(...)}`; a `<For>` component is
                // accepted too when a Krate package exports one.
                (false, Some("For")) => {
                    by_symbol.insert((sym, None), Role::For);
                }
                _ => {}
            }
        }
    }
    Roles {
        by_symbol,
        canvas_imports,
    }
}

impl Roles {
    fn of(&self, f: &Folder<'_, '_>, el: &JSXElement<'_>) -> Option<Role> {
        let (id, prop) = match &el.opening_element.name {
            JSXElementName::IdentifierReference(id) => (&**id, None),
            JSXElementName::MemberExpression(mem) => match &mem.object {
                JSXMemberExpressionObject::IdentifierReference(id) => {
                    (&**id, Some(mem.property.name.to_string()))
                }
                _ => return None,
            },
            _ => return None,
        };
        self.by_symbol.get(&(f.symbol(id)?, prop)).copied()
    }
}

/// Compiles the module's `@krate/3d` Canvases; None when none compiled.
pub(super) fn rewrite(
    m: &Module<'_, '_>,
    env: &dyn Env,
    diags: &mut Vec<Diagnostic>,
) -> Option<String> {
    let roles = roles(m);
    if !roles.by_symbol.values().any(|r| *r == Role::Canvas) {
        return None;
    }
    let f = Folder::new(m.program, m.semantic.scoping());
    let canvases = m.outermost(|el| roles.of(&f, el) == Some(Role::Canvas));
    if canvases.is_empty() {
        return None;
    }
    let mut assets: Option<Assets> = None;
    let mut assets_for = |at: u32, diags: &mut Vec<Diagnostic>| -> Assets {
        assets
            .get_or_insert_with(|| match env.assets() {
                Ok(a) => a,
                Err(e) => {
                    diags.push(assets_diag(m, at, &e));
                    Assets::default()
                }
            })
            .clone()
    };
    let mut edits: Vec<(Span, String)> = Vec::new();
    let mut replaced: Vec<Span> = Vec::new();
    for el in canvases {
        let assets = assets_for(el.span.start, diags);
        let mut a = Analyzer::new(m, &f, &roles, env, assets.clone());
        match a.run(el) {
            Ok(text) => {
                edits.push((el.span, text));
                replaced.push(el.span);
            }
            Err(Stop::Hard(d)) => {
                diags.push(d);
                return None;
            }
            Err(Stop::Fallback { at, reason }) => {
                diags.push(fallback_diag(m, at, &reason));
                if let Some(e) = asset_attrs(el, &assets) {
                    edits.push(e);
                }
            }
        }
    }
    if replaced.is_empty() {
        return (!edits.is_empty()).then(|| apply(m.src, edits));
    }
    edits.extend(prune_canvas_imports(m, &roles, &replaced));
    // The runtime entry points, before the first statement (line 1 stays
    // line 1 for every statement after it).
    let first = m
        .program
        .body
        .first()
        .map_or(m.src.len() as u32, |s| s.span().start);
    edits.push((
        Span::new(first, first),
        format!(
            "import {{ __k3d }} from {}; import {{ CompiledCanvas as K3dCanvas }} from {}; ",
            str_lit(COMPILED_MODULE),
            str_lit(CANVAS_MODULE)
        ),
    ));
    Some(apply(m.src, edits))
}

/// Drops the named Canvas imports no reference is left to.
fn prune_canvas_imports(
    m: &Module<'_, '_>,
    roles: &Roles,
    replaced: &[Span],
) -> Vec<(Span, String)> {
    let gone: BTreeSet<SymbolId> = roles
        .canvas_imports
        .iter()
        .copied()
        .filter(|s| {
            m.reference_spans(*s).iter().all(|r| {
                replaced
                    .iter()
                    .any(|c| c.start <= r.start && r.end <= c.end)
            })
        })
        .collect();
    if gone.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (decl, src) in value_imports(m.program) {
        if !is_3d_source(src) {
            continue;
        }
        let specs: Vec<&ImportDeclarationSpecifier<'_>> =
            decl.specifiers.iter().flatten().collect();
        let kept: Vec<&&ImportDeclarationSpecifier<'_>> = specs
            .iter()
            .filter(|s| {
                !s.local()
                    .symbol_id
                    .get()
                    .is_some_and(|id| gone.contains(&id))
            })
            .collect();
        if kept.len() == specs.len() {
            continue;
        }
        let mut parts = Vec::new();
        let mut named = Vec::new();
        for s in kept {
            match s {
                ImportDeclarationSpecifier::ImportSpecifier(n) => named.push(m.text(n.span)),
                other => parts.push(m.text(other.span()).to_owned()),
            }
        }
        if !named.is_empty() {
            parts.push(format!("{{ {} }}", named.join(", ")));
        }
        let text = if parts.is_empty() {
            String::new()
        } else {
            let with = decl
                .with_clause
                .as_ref()
                .map_or(String::new(), |w| format!(" {}", m.text(w.span)));
            format!(
                "import {} from {}{with};",
                parts.join(", "),
                m.text(decl.source.span)
            )
        };
        let len = text.len();
        out.push((decl.span, keep_lines(m, decl.span, &text, len)));
    }
    out
}

/// A Canvas left to the runtime gets the engine URLs the build produced,
/// unless the author set them.
fn asset_attrs(el: &JSXElement<'_>, a: &Assets) -> Option<(Span, String)> {
    let has = |n: &str| {
        el.opening_element.attributes.iter().any(|at| {
            matches!(at, JSXAttributeItem::Attribute(x)
                if matches!(&x.name, JSXAttributeName::Identifier(id) if id.name == n))
        })
    };
    let mut text = String::new();
    for (name, url) in [
        ("filamentUrl", &a.filament_url),
        ("materialBase", &a.material_base),
    ] {
        if !url.is_empty() && !has(name) {
            text.push_str(&format!(" {name}={{{}}}", str_lit(url)));
        }
    }
    let at = el.opening_element.name.span().end;
    (!text.is_empty()).then(|| (Span::new(at, at), text))
}

fn assets_diag(m: &Module<'_, '_>, at: u32, err: &str) -> Diagnostic {
    let (line, col, source) = m.position(at);
    Diagnostic::new(
        m.path,
        line,
        col,
        err,
        "install filament in the app (npm install filament) so the build can copy filament.js and filament.wasm into the site",
        source,
    )
    .with_severity(Severity::Warning)
    .with_code("KR8702")
}

fn fallback_diag(m: &Module<'_, '_>, at: u32, reason: &str) -> Diagnostic {
    let (line, col, source) = m.position(at);
    Diagnostic::new(
        m.path,
        line,
        col,
        format!("<Canvas> is not compiled ahead of time: {reason}"),
        "the scene still works: it runs on the @krate/3d runtime path without the compile-time flattening, instancing and direct transform writes; \
         remove the construct named above (or hoist it into a module-level constant) to get the compiled path",
        source,
    )
    .with_severity(Severity::Warning)
    .with_code("KR8701")
}

/// Why the analysis of a Canvas stopped.
enum Stop {
    /// The Canvas stays on the runtime path.
    Fallback { at: u32, reason: String },
    /// The build fails (a custom shader that does not compile).
    Hard(Diagnostic),
}

type R<T> = Result<T, Stop>;

#[derive(Clone, Copy)]
struct Ctx<'s> {
    parent: Mat4,
    sc: Option<&'s Scope<'s>>,
    /// Inside a list callback, which is unrolled at compile time and so
    /// can only hold constant values.
    in_loop: bool,
}

struct Geom {
    /// The kind and the args as written (`[]` and `[1, 1, 1]` differ).
    key: String,
    name: String,
    call: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conv {
    None,
    Color3,
    Color4,
}

struct Mat {
    key: Option<String>,
    name: String,
    call: String,
    /// Reactive parameters: key, expression, conversion.
    dyn_params: Vec<(String, String, Conv)>,
}

struct Flags {
    props: Vec<(String, String)>,
    key: String,
    is_static: bool,
}

struct StaticMesh {
    geom: usize,
    mat: usize,
    matrix: Mat4,
    flags: Flags,
    events: Vec<(&'static str, String)>,
}

/// One transform prop of a group or mesh.
#[derive(Clone, Copy)]
enum T<'a> {
    Absent,
    Static([f64; 3]),
    Dynamic(Attr<'a>),
}

impl T<'_> {
    fn or(&self, def: [f64; 3]) -> [f64; 3] {
        match self {
            T::Static(v) => *v,
            _ => def,
        }
    }
    fn is_static(&self) -> bool {
        !matches!(self, T::Dynamic(_))
    }
}

struct Props<'a>(Vec<Attr<'a>>);

impl<'a> Props<'a> {
    fn get(&self, name: &str) -> Option<Attr<'a>> {
        self.0.iter().rev().find(|a| a.name == name).copied()
    }
}

const EVENTS: [(&str, &str); 6] = [
    ("onClick", "click"),
    ("onPointerOver", "pointerover"),
    ("onPointerOut", "pointerout"),
    ("onPointerMove", "pointermove"),
    ("onPointerDown", "pointerdown"),
    ("onPointerUp", "pointerup"),
];

fn geometry_kind(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "boxGeometry" => "box",
        "sphereGeometry" => "sphere",
        "planeGeometry" => "plane",
        _ => return None,
    })
}

fn material_kind(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "meshStandardMaterial" => "standard",
        "meshPhysicalMaterial" => "physical",
        "meshBasicMaterial" => "unlit",
        "shaderMaterial" => "custom",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum PKind {
    Float,
    Color4,
    Color3,
    Url,
}

/// The uber-material parameter a three.js-style prop sets (the names of
/// MATERIAL_PROPS in packages/3d/src/runtime/tree.ts).
fn material_param(kind: &str, prop: &str) -> Option<(&'static str, PKind)> {
    use PKind::*;
    let unlit = match prop {
        "color" => Some(("baseColor", Color4)),
        "map" => Some(("baseColorMap", Url)),
        "opacity" => Some(("opacity", Float)),
        _ => None,
    };
    if unlit.is_some() || kind == "unlit" {
        return unlit;
    }
    let standard = match prop {
        "roughness" => Some(("roughness", Float)),
        "metallic" | "metalness" => Some(("metallic", Float)),
        "emissive" => Some(("emissive", Color3)),
        "emissiveIntensity" => Some(("emissiveIntensity", Float)),
        "normalMap" => Some(("normalMap", Url)),
        "aoMap" => Some(("aoMap", Url)),
        "roughnessMap" => Some(("roughnessMap", Url)),
        "metalnessMap" => Some(("metallicMap", Url)),
        "emissiveMap" => Some(("emissiveMap", Url)),
        "normalScale" => Some(("normalScale", Float)),
        "aoMapIntensity" => Some(("aoMapIntensity", Float)),
        _ => None,
    };
    if standard.is_some() || kind != "physical" {
        return standard;
    }
    match prop {
        "clearcoat" => Some(("clearcoat", Float)),
        "clearcoatRoughness" => Some(("clearcoatRoughness", Float)),
        "sheenColor" => Some(("sheenColor", Color3)),
        "sheenRoughness" => Some(("sheenRoughness", Float)),
        "transmission" => Some(("transmission", Float)),
        "ior" => Some(("ior", Float)),
        _ => None,
    }
}

fn effect(stmt: &str) -> String {
    format!("__k3d.effect(() => {{ {stmt} }});")
}

fn num_arr(v: &[f64]) -> String {
    arr_lit(v.iter().map(|n| num_lit(*n)))
}

fn sig_arr(v: &[f64]) -> String {
    arr_lit(v.iter().map(|n| sig_lit(*n)))
}

fn mat_arr(m: &Mat4) -> String {
    arr_lit(m.iter().map(|n| f32_lit(*n)))
}

fn vec3_of(v: &Value) -> Option<[f64; 3]> {
    match v {
        Value::Arr(a) if a.len() == 3 => Some([a[0].num()?, a[1].num()?, a[2].num()?]),
        _ => None,
    }
}

fn linear_color(v: &Value) -> Option<[f64; 3]> {
    match v {
        Value::Str(s) => Some(math::color_to_linear(s)),
        Value::Num(n) => Some(math::number_color_to_linear(*n)),
        _ => None,
    }
}

struct Analyzer<'r, 'b, 'a> {
    m: &'r Module<'b, 'a>,
    f: &'r Folder<'b, 'a>,
    roles: &'r Roles,
    env: &'r dyn Env,
    assets: Assets,
    /// The element being analysed, where a reason without a better place
    /// is reported.
    at: u32,
    shadows: bool,
    geoms: Vec<Geom>,
    mats: Vec<Mat>,
    statics: Vec<StaticMesh>,
    dyn_stmts: Vec<String>,
    light_stmts: Vec<String>,
    extra_stmts: Vec<String>,
    slots: usize,
    entities: usize,
    lights: usize,
}

impl<'r, 'b, 'a> Analyzer<'r, 'b, 'a> {
    fn new(
        m: &'r Module<'b, 'a>,
        f: &'r Folder<'b, 'a>,
        roles: &'r Roles,
        env: &'r dyn Env,
        assets: Assets,
    ) -> Self {
        Analyzer {
            m,
            f,
            roles,
            env,
            assets,
            at: 0,
            shadows: false,
            geoms: Vec::new(),
            mats: Vec::new(),
            statics: Vec::new(),
            dyn_stmts: Vec::new(),
            light_stmts: Vec::new(),
            extra_stmts: Vec::new(),
            slots: 0,
            entities: 0,
            lights: 0,
        }
    }

    fn bail<T>(&self, at: u32, reason: impl Into<String>) -> R<T> {
        Err(Stop::Fallback {
            at: if at == 0 { self.at } else { at },
            reason: reason.into(),
        })
    }

    /// Non-constant values inside a list callback would have to be kept
    /// per item, so the scene stays on the runtime path.
    fn no_dyn(&self, cx: &Ctx<'_>, at: u32, what: &str) -> R<()> {
        if cx.in_loop {
            return self.bail(at, format!("a non-constant {what} inside a list callback"));
        }
        Ok(())
    }

    fn fold(&self, v: AttrVal<'a>, cx: &Ctx<'_>) -> Option<Value> {
        fold_attr(self.f, v, cx.sc)
    }

    fn val(&self, v: AttrVal<'a>) -> String {
        self.m.val_text(v)
    }

    /// The replacement element for a Canvas.
    fn run(&mut self, el: &'a JSXElement<'a>) -> R<String> {
        self.at = el.span.start;
        let canvas = self.canvas_props(el)?;
        self.children(
            &el.children,
            &Ctx {
                parent: IDENTITY,
                sc: None,
                in_loop: false,
            },
        )?;
        let setup = self.assemble(&canvas);
        let mut out = String::from("<K3dCanvas ");
        for k in &canvas.keep {
            out.push_str(self.m.text(*k));
            out.push(' ');
        }
        out.push_str("setup={(__canvas) => { ");
        out.push_str(&setup);
        let at = out.len();
        out.push_str(" }} />");
        Ok(keep_lines(self.m, el.span, &out, at))
    }

    fn canvas_props(&mut self, el: &'a JSXElement<'a>) -> R<CanvasProps<'a>> {
        let attrs = attributes(&el.opening_element)
            .or_else(|_| self.bail(el.span.start, "a spread prop on <Canvas>"))?;
        let mut c = CanvasProps::default();
        for at in attrs {
            match at.name {
                "class" | "style" | "id" | "role" | "aria-label" | "aria-hidden" => {
                    c.keep.push(at.span)
                }
                "key" => {}
                "shadows" => {
                    self.shadows =
                        !matches!(fold_attr(self.f, at.val, None), Some(Value::Bool(false)));
                    c.view.push(("shadows".into(), self.val(at.val)));
                }
                "bloom" | "ssao" | "antialias" | "toneMapping" => {
                    c.view.push((at.name.into(), self.val(at.val)))
                }
                "camera" => c.camera = Some(at.val),
                "exposure" => c.exposure = Some(at.val),
                "filament" | "filamentUrl" | "materialBase" | "pixelRatio" | "fetchBytes" => {
                    c.opts.push((at.name.into(), self.val(at.val)));
                }
                "onCreated" => c.on_created = Some(at.val),
                other => {
                    return self.bail(
                        at.span.start,
                        format!("the <Canvas> prop \"{other}\" is not known to the compiler"),
                    );
                }
            }
        }
        Ok(c)
    }

    fn children(&mut self, children: &'a [JSXChild<'a>], cx: &Ctx<'_>) -> R<()> {
        for c in children {
            match c {
                JSXChild::Text(t) => {
                    if !t.value.trim().is_empty() {
                        return self.bail(self.at, "text inside a <Canvas>");
                    }
                }
                JSXChild::ExpressionContainer(c) => {
                    let Some(e) = c.expression.as_expression() else {
                        continue;
                    };
                    if matches!(self.f.fold(e, cx.sc), Some(Value::Null | Value::Bool(_))) {
                        continue;
                    }
                    if let Some((list, f)) = map_call(e) {
                        let at = e.span().start;
                        self.unroll(self.f.fold(list, cx.sc), Some(f), at, ".map()", cx)?;
                        continue;
                    }
                    return self.bail(e.span().start, "an expression child inside a <Canvas> (conditionals and lists over signals are not statically known; map over a module-level constant array instead)");
                }
                JSXChild::Spread(s) => {
                    return self.bail(s.span.start, "an expression child inside a <Canvas> (conditionals and lists over signals are not statically known; map over a module-level constant array instead)");
                }
                JSXChild::Element(e) => self.element(e, cx)?,
                JSXChild::Fragment(f) => self.children(&f.children, cx)?,
            }
        }
        Ok(())
    }

    fn element(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        self.at = el.span.start;
        match self.roles.of(self.f, el) {
            Some(Role::For) => return self.for_each(el, cx),
            Some(r @ (Role::OrbitControls | Role::Environment)) => return self.control(r, el, cx),
            _ => {}
        }
        match intrinsic_name(el) {
            Some("group") => self.group(el, cx),
            Some("mesh") => self.mesh(el, cx),
            Some("directionalLight") => self.light(LightKind::Directional, el, cx),
            Some("pointLight") => self.light(LightKind::Point, el, cx),
            Some("spotLight") => self.light(LightKind::Spot, el, cx),
            Some("ambientLight") => self.light(LightKind::Ambient, el, cx),
            Some(name) => self.bail(
                el.span.start,
                format!("the element <{name}> is not a known scene element"),
            ),
            None => self.bail(
                el.span.start,
                format!(
                    "the component <{}> may return scene nodes the compiler cannot see through",
                    tag_name(&el.opening_element.name)
                ),
            ),
        }
    }

    /// The props of a scene element; any other prop (than key and name)
    /// sends the Canvas to the runtime path.
    fn props(&self, el: &'a JSXElement<'a>, allowed: &[&str]) -> R<Props<'a>> {
        let tag = tag_name(&el.opening_element.name);
        let attrs = attributes(&el.opening_element)
            .or_else(|_| self.bail(el.span.start, format!("a spread prop on <{tag}>")))?;
        for at in &attrs {
            if !(at.name == "key" || at.name == "name" || allowed.contains(&at.name)) {
                return self.bail(
                    at.span.start,
                    format!(
                        "the prop \"{}\" on <{tag}> is not supported by the compiler",
                        at.name
                    ),
                );
            }
        }
        Ok(Props(attrs))
    }

    /// A list expression: the callback over a constant array, unrolled.
    fn node(&mut self, e: &'a Expression<'a>, cx: &Ctx<'_>) -> R<()> {
        match e {
            Expression::ParenthesizedExpression(p) => self.node(&p.expression, cx),
            Expression::JSXElement(el) => self.element(el, cx),
            Expression::JSXFragment(f) => self.children(&f.children, cx),
            _ => self.bail(
                e.span().start,
                "a list callback that does not return a scene element directly",
            ),
        }
    }

    fn for_each(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        let p = self.props(el, &["each"])?;
        let Some(each) = p.get("each") else {
            return self.bail(el.span.start, "<For> without an `each` prop");
        };
        let mut f = None;
        for c in &el.children {
            match c {
                JSXChild::Text(t) if t.value.trim().is_empty() => {}
                JSXChild::Text(_) => return self.bail(el.span.start, "text inside <For>"),
                JSXChild::ExpressionContainer(c) if f.is_none() => match &c.expression {
                    JSXExpression::ArrowFunctionExpression(a) => f = Some(&**a),
                    _ => return self.bail(el.span.start, "<For> needs one callback child"),
                },
                _ => return self.bail(el.span.start, "<For> needs one callback child"),
            }
        }
        let list = self.fold(each.val, cx);
        self.unroll(list, f, each.span.start, "<For>", cx)
    }

    /// Expands a callback over a constant array at compile time.
    fn unroll(
        &mut self,
        list: Option<Value>,
        f: Option<&'a ArrowFunctionExpression<'a>>,
        at: u32,
        what: &str,
        cx: &Ctx<'_>,
    ) -> R<()> {
        let Some(Value::Arr(items)) = list else {
            return self.bail(at, format!("{what} over a list that is not a constant array (a signal or computed value is not statically known)"));
        };
        if items.len() > MAX_LOOP_ITEMS {
            return self.bail(
                at,
                format!(
                    "{what} over {} items (the limit is {MAX_LOOP_ITEMS})",
                    items.len()
                ),
            );
        }
        let Some((f, ret)) = f.and_then(|f| Some((f, returned(f)?))) else {
            return self.bail(
                at,
                format!("{what} needs a callback that returns one scene element"),
            );
        };
        let Some(params) = plain_params(f) else {
            return self.bail(
                at,
                format!("{what} callback parameters must be plain names"),
            );
        };
        for (i, item) in items.into_iter().enumerate() {
            let mut vars = Vec::new();
            if let Some((_, s)) = params.first() {
                vars.push((*s, item));
            }
            if let Some((_, s)) = params.get(1) {
                vars.push((*s, Value::Num(i as f64)));
            }
            let sc = Scope {
                parent: cx.sc,
                vars,
            };
            self.node(
                ret,
                &Ctx {
                    parent: cx.parent,
                    sc: Some(&sc),
                    in_loop: true,
                },
            )?;
        }
        Ok(())
    }

    fn transform(&self, p: &Props<'a>, name: &str, cx: &Ctx<'_>) -> R<T<'a>> {
        let Some(at) = p.get(name) else {
            return Ok(T::Absent);
        };
        let Some(x) = self.fold(at.val, cx) else {
            self.no_dyn(cx, at.span.start, name)?;
            return Ok(T::Dynamic(at));
        };
        if let (Value::Num(n), "scale") = (&x, name) {
            return Ok(T::Static([*n; 3]));
        }
        match vec3_of(&x) {
            Some(v) => Ok(T::Static(v)),
            None => self.bail(at.span.start, format!("{name} is not a [x, y, z] array")),
        }
    }

    fn transforms(&self, p: &Props<'a>, cx: &Ctx<'_>) -> R<[T<'a>; 3]> {
        Ok([
            self.transform(p, "position", cx)?,
            self.transform(p, "rotation", cx)?,
            self.transform(p, "scale", cx)?,
        ])
    }

    fn group(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        let p = self.props(el, &["position", "rotation", "scale"])?;
        let [pos, rot, scl] = self.transforms(&p, cx)?;
        for t in [pos, rot, scl] {
            if let T::Dynamic(at) = t {
                return self.bail(at.span.start, "a reactive <group> transform (the runtime composes meshes against a static parent matrix only)");
            }
        }
        let local = math::trs(pos.or([0.0; 3]), rot.or([0.0; 3]), scl.or([1.0; 3]));
        self.children(
            &el.children,
            &Ctx {
                parent: math::mul(&cx.parent, &local),
                ..*cx
            },
        )
    }

    fn mesh(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        let mut allowed = vec![
            "position",
            "rotation",
            "scale",
            "castShadow",
            "receiveShadow",
        ];
        allowed.extend(EVENTS.iter().map(|(p, _)| *p));
        let p = self.props(el, &allowed)?;
        let (mut geo, mut mat) = (None, None);
        for c in &el.children {
            match c {
                JSXChild::Text(t) if t.value.trim().is_empty() => {}
                JSXChild::Text(_) => return self.bail(el.span.start, "text inside <mesh>"),
                JSXChild::Element(child) => {
                    let n = intrinsic_name(child);
                    if n.and_then(geometry_kind).is_some() {
                        if geo.replace(&**child).is_some() {
                            return self.bail(child.span.start, "<mesh> with two geometries");
                        }
                    } else if n.and_then(material_kind).is_some() {
                        if mat.replace(&**child).is_some() {
                            return self.bail(child.span.start, "<mesh> with two materials");
                        }
                    } else {
                        let tag = tag_name(&child.opening_element.name);
                        return self.bail(child.span.start, format!("<{tag}> inside <mesh> (only a geometry and a material are supported)"));
                    }
                }
                JSXChild::ExpressionContainer(c) => {
                    if let Some(e) = c.expression.as_expression() {
                        return self.bail(e.span().start, "an expression child inside <mesh>");
                    }
                }
                _ => return self.bail(el.span.start, "an unsupported child inside <mesh>"),
            }
        }
        let (Some(geo), Some(mat)) = (geo, mat) else {
            return self.bail(
                el.span.start,
                "<mesh> without both a geometry and a material",
            );
        };
        let g = self.geometry(geo, cx)?;
        let m = self.material(mat, cx)?;
        let [pos, rot, scl] = self.transforms(&p, cx)?;
        let flags = self.flags(&p, cx)?;
        let mut events = Vec::new();
        for (prop, dom) in EVENTS {
            if let Some(at) = p.get(prop) {
                self.no_dyn(cx, at.span.start, "event handler")?;
                events.push((dom, self.val(at.val)));
            }
        }
        if pos.is_static() && rot.is_static() && scl.is_static() {
            let local = math::trs(pos.or([0.0; 3]), rot.or([0.0; 3]), scl.or([1.0; 3]));
            self.statics.push(StaticMesh {
                geom: g,
                mat: m,
                matrix: math::mul(&cx.parent, &local),
                flags,
                events,
            });
            return Ok(());
        }
        self.dynamic_mesh(g, m, cx, [pos, rot, scl], flags, events);
        Ok(())
    }

    fn flags(&self, p: &Props<'a>, cx: &Ctx<'_>) -> R<Flags> {
        let mut f = Flags {
            props: Vec::new(),
            key: String::new(),
            is_static: true,
        };
        if !self.shadows {
            return Ok(f);
        }
        for n in ["castShadow", "receiveShadow"] {
            let Some(at) = p.get(n) else { continue };
            match self.fold(at.val, cx) {
                Some(Value::Bool(true)) => {
                    f.props.push((n.into(), "true".into()));
                    f.key.push_str(&n[..1]);
                }
                Some(Value::Bool(false)) => {}
                Some(_) => return self.bail(at.span.start, format!("{n} must be a boolean")),
                None => {
                    self.no_dyn(cx, at.span.start, n)?;
                    f.props.push((n.into(), self.val(at.val)));
                    f.is_static = false;
                }
            }
        }
        Ok(f)
    }

    fn entity(&mut self) -> String {
        self.entities += 1;
        format!("__e{}", self.entities - 1)
    }

    fn dynamic_mesh(
        &mut self,
        g: usize,
        m: usize,
        cx: &Ctx<'_>,
        t: [T<'a>; 3],
        flags: Flags,
        events: Vec<(&'static str, String)>,
    ) {
        let slot = self.slots;
        self.slots += 1;
        let [pos, rot, scl] = t;
        let mut initial = Vec::new();
        if let T::Static(v) = pos {
            initial.push(("pos".to_owned(), num_arr(&v)));
        }
        if let T::Static(v) = rot {
            initial.push(("quat".to_owned(), sig_arr(&math::euler_quat(v))));
        }
        if let T::Static(v) = scl {
            initial.push(("scale".to_owned(), num_arr(&v)));
        }
        let mut args = vec![
            slot.to_string(),
            self.geoms[g].name.clone(),
            self.mats[m].name.clone(),
            mat_arr(&cx.parent),
            obj_lit(initial),
        ];
        if !flags.props.is_empty() {
            args.push(obj_lit(flags.props));
        }
        let call = format!("__scene.dynamicMesh({})", args.join(", "));
        let handle = if events.is_empty() {
            self.dyn_stmts.push(format!("{call};"));
            None
        } else {
            let h = self.entity();
            self.dyn_stmts.push(format!("const {h} = {call};"));
            Some(h)
        };
        for (method, t) in [("pos", pos), ("rot", rot), ("scale", scl)] {
            if let T::Dynamic(at) = t {
                // A literal [x, y, z] is spread into three arguments; any
                // other value is passed whole (an array, or a number for
                // scale).
                let v =
                    literal_vec3(self.m, at.val).map_or_else(|| self.val(at.val), |e| e.join(", "));
                self.dyn_stmts
                    .push(effect(&format!("__scene.{method}({slot}, {v});")));
            }
        }
        if let Some(h) = handle {
            for (dom, handler) in events {
                self.dyn_stmts
                    .push(format!("__scene.on({h}, {}, {handler});", str_lit(dom)));
            }
        }
    }

    fn geometry(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<usize> {
        self.at = el.span.start;
        let p = self.props(el, &["args"])?;
        let mut args = Vec::new();
        if let Some(at) = p.get("args") {
            match self.fold(at.val, cx) {
                None => return self.bail(
                    at.span.start,
                    "reactive geometry args (a geometry is built once; its args must be constants)",
                ),
                Some(Value::Arr(a)) => {
                    for v in a {
                        match v {
                            Value::Num(n) => args.push(n),
                            _ => {
                                return self
                                    .bail(at.span.start, "geometry args holds a non-number");
                            }
                        }
                    }
                }
                Some(_) => return self.bail(at.span.start, "geometry args is not an array"),
            }
        }
        let kind = intrinsic_name(el).and_then(geometry_kind).unwrap_or("box");
        let key = format!("{kind}:{args:?}");
        if let Some(i) = self.geoms.iter().position(|g| g.key == key) {
            return Ok(i);
        }
        self.geoms.push(Geom {
            key,
            name: format!("__g{}", self.geoms.len()),
            call: format!("__scene.geometry({}, {})", str_lit(kind), num_arr(&args)),
        });
        Ok(self.geoms.len() - 1)
    }

    fn add_material(
        &mut self,
        kind: &str,
        params: Vec<(String, String)>,
        constant: bool,
        dyn_params: Vec<(String, String, Conv)>,
    ) -> usize {
        let call = format!(
            "__scene.material({}, {})",
            str_lit(kind),
            obj_lit(params.iter().cloned())
        );
        let key = (constant && dyn_params.is_empty()).then(|| {
            let mut sorted = params.clone();
            sorted.sort();
            format!("{kind}|{sorted:?}")
        });
        if let Some(k) = &key
            && let Some(i) = self.mats.iter().position(|m| m.key.as_ref() == Some(k))
        {
            return i;
        }
        self.mats.push(Mat {
            key,
            name: format!("__m{}", self.mats.len()),
            call,
            dyn_params,
        });
        self.mats.len() - 1
    }

    fn material(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<usize> {
        self.at = el.span.start;
        let tag = intrinsic_name(el).unwrap_or("");
        let kind = material_kind(tag).unwrap_or("standard");
        if kind == "custom" {
            return self.shader_material(el, cx);
        }
        let attrs = attributes(&el.opening_element)
            .or_else(|_| self.bail(el.span.start, format!("a spread prop on <{tag}>")))?;
        let mut params: Vec<(String, String)> = Vec::new();
        let mut dyn_params = Vec::new();
        let mut constant = true;
        let mut transparent = false;
        let mut reactive_opacity = false;
        for at in attrs {
            if at.name == "transparent" {
                match self.fold(at.val, cx) {
                    Some(Value::Bool(b)) => transparent = b,
                    Some(_) => return self.bail(at.span.start, "transparent must be a boolean"),
                    None => {
                        self.no_dyn(cx, at.span.start, "transparent")?;
                        params.push(("transparent".into(), self.val(at.val)));
                        constant = false;
                    }
                }
                continue;
            }
            // Unknown props are dropped, as the runtime path drops them.
            let Some((param, pk)) = material_param(kind, at.name) else {
                continue;
            };
            let Some(x) = self.fold(at.val, cx) else {
                self.no_dyn(cx, at.span.start, at.name)?;
                let conv = match pk {
                    PKind::Color4 => Conv::Color4,
                    PKind::Color3 => Conv::Color3,
                    _ => Conv::None,
                };
                dyn_params.push((param.to_owned(), self.val(at.val), conv));
                reactive_opacity |= param == "opacity";
                continue;
            };
            let v = match (pk, &x) {
                (PKind::Float, Value::Num(n)) => num_lit(*n),
                (PKind::Float, _) => {
                    return self.bail(at.span.start, format!("{} must be a number", at.name));
                }
                (PKind::Url, Value::Str(s)) => str_lit(s),
                (PKind::Url, _) => {
                    return self.bail(
                        at.span.start,
                        format!("{} must be a texture URL string", at.name),
                    );
                }
                (PKind::Color4 | PKind::Color3, _) => {
                    let Some(rgb) = linear_color(&x) else {
                        return self.bail(
                            at.span.start,
                            format!(
                                "{} must be a CSS color string or a 0xRRGGBB number",
                                at.name
                            ),
                        );
                    };
                    if matches!(pk, PKind::Color4) {
                        sig_arr(&[rgb[0], rgb[1], rgb[2], 1.0])
                    } else {
                        sig_arr(&rgb)
                    }
                }
            };
            params.push((param.to_owned(), v));
            if param == "opacity" && x.num().is_some_and(|n| n < 1.0) {
                transparent = true;
            }
        }
        if transparent || reactive_opacity {
            params.push(("transparent".into(), "true".into()));
        }
        Ok(self.add_material(kind, params, constant, dyn_params))
    }

    fn shader_material(&mut self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<usize> {
        let p = self.props(
            el,
            &[
                "vertexShader",
                "fragmentShader",
                "uniforms",
                "shadingModel",
                "transparent",
            ],
        )?;
        self.no_dyn(cx, el.span.start, "shaderMaterial")?;
        let text = |name: &str, required: bool| -> R<String> {
            let Some(at) = p.get(name) else {
                if required {
                    return self.bail(el.span.start, format!("<shaderMaterial> without {name}"));
                }
                return Ok(String::new());
            };
            match self.fold(at.val, cx) {
                Some(Value::Str(s)) => Ok(s),
                _ => self.bail(
                    at.span.start,
                    format!(
                        "{name} is not a static string (inline it or use a module-level const)"
                    ),
                ),
            }
        };
        let frag = text("fragmentShader", true)?;
        let vert = text("vertexShader", false)?;
        let lit = match text("shadingModel", false)?.as_str() {
            "lit" => true,
            "" | "unlit" => false,
            _ => {
                let at = p
                    .get("shadingModel")
                    .map_or(el.span.start, |a| a.span.start);
                return self.bail(at, "shadingModel must be \"lit\" or \"unlit\"");
            }
        };
        let transparent = match p.get("transparent") {
            None => false,
            Some(at) => match self.fold(at.val, cx) {
                Some(Value::Bool(b)) => b,
                _ => {
                    return self.bail(
                        at.span.start,
                        "transparent must be a constant boolean on <shaderMaterial>",
                    );
                }
            },
        };
        let mut uniforms: Vec<(String, &'static str)> = Vec::new();
        let mut init: Vec<(String, String)> = Vec::new();
        let mut dyn_params = Vec::new();
        if let Some(at) = p.get("uniforms") {
            let AttrVal::Expr(Expression::ObjectExpression(o)) = at.val else {
                return self.bail(at.span.start, "uniforms must be an object literal");
            };
            for prop in &o.properties {
                let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                    return self.bail(at.span.start, "uniforms must be a plain object literal");
                };
                let Some(name) = static_key(&prop.key) else {
                    return self.bail(at.span.start, "uniforms must be a plain object literal");
                };
                let valid = name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && name != "true"
                    && name != "false";
                if !valid {
                    return self.bail(
                        at.span.start,
                        format!("\"{name}\" is not a valid uniform name"),
                    );
                }
                let (typ, value) = self.uniform(at.span.start, &name, &prop.value, cx)?;
                uniforms.push((name.clone(), typ));
                match value {
                    Ok(v) => init.push((name, v.js())),
                    Err(expr) => dyn_params.push((name, expr, Conv::None)),
                }
            }
        }
        let src = material_source(&frag, &vert, lit, transparent, &uniforms);
        let url = self
            .env
            .shader(src.as_bytes())
            .map_err(|d| Stop::Hard(self.shader_diag(el, d)))?;
        let mut params = vec![("url".to_owned(), str_lit(&url))];
        if !init.is_empty() {
            params.push(("params".into(), obj_lit(init)));
        }
        if transparent {
            params.push(("transparent".into(), "true".into()));
        }
        Ok(self.add_material("custom", params, true, dyn_params))
    }

    /// One uniforms entry: a constant, or `{ type, value }` whose value may
    /// be reactive (its source then).
    fn uniform(
        &self,
        at: u32,
        name: &str,
        val: &'a Expression<'a>,
        cx: &Ctx<'_>,
    ) -> R<(&'static str, Result<Value, String>)> {
        if let Some(x) = self.f.fold(val, cx.sc) {
            let typ = match &x {
                Value::Num(_) => "float",
                Value::Arr(a) if a.len() == 3 || a.len() == 4 => {
                    if a.iter().any(|v| v.num().is_none()) {
                        return self.bail(at, format!("uniform \"{name}\" holds a non-number"));
                    }
                    if a.len() == 3 { "float3" } else { "float4" }
                }
                _ => {
                    return self.bail(
                        at,
                        format!("uniform \"{name}\" must be a number, [x, y, z] or [x, y, z, w]"),
                    );
                }
            };
            return Ok((typ, Ok(x)));
        }
        let Expression::ObjectExpression(o) = val.without_parentheses() else {
            return self.bail(
                at,
                format!("uniform \"{name}\" is not a constant or a {{type, value}} object"),
            );
        };
        let (mut typ, mut expr) = (None, None);
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return self.bail(
                    at,
                    format!("uniform \"{name}\" is not a constant or a {{type, value}} object"),
                );
            };
            match static_key(&p.key).as_deref() {
                Some("type") => {
                    typ = match self.f.fold(&p.value, cx.sc) {
                        Some(Value::Str(s)) if s == "float" => Some("float"),
                        Some(Value::Str(s)) if s == "float3" => Some("float3"),
                        Some(Value::Str(s)) if s == "float4" => Some("float4"),
                        _ => return self.bail(at, format!("uniform \"{name}\" type must be \"float\", \"float3\" or \"float4\"")),
                    };
                }
                Some("value") => expr = Some(self.m.expr_text(&p.value)),
                other => {
                    return self.bail(
                        at,
                        format!(
                            "uniform \"{name}\" has an unknown field \"{}\"",
                            other.unwrap_or("")
                        ),
                    );
                }
            }
        }
        match (typ, expr) {
            (Some(t), Some(e)) => Ok((t, Err(e))),
            _ => self.bail(at, format!("uniform \"{name}\" needs a type and a value")),
        }
    }

    /// A shader compile failure, placed at the `<shaderMaterial>`.
    fn shader_diag(&self, el: &JSXElement<'_>, mut d: Diagnostic) -> Diagnostic {
        if d.file.is_empty() {
            let (line, col, source) = self.m.position(el.span.start);
            d.file = self.m.path.to_owned();
            d.line = line;
            d.col = col;
            d.source = source;
        }
        d.severity = Severity::Error;
        d
    }

    fn light(&mut self, kind: LightKind, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        let allowed: &[&str] = match kind {
            LightKind::Directional => &["color", "intensity", "position", "target", "castShadow"],
            LightKind::Point => &["color", "intensity", "position", "distance", "castShadow"],
            LightKind::Spot => &[
                "color",
                "intensity",
                "position",
                "target",
                "distance",
                "angle",
                "penumbra",
                "castShadow",
            ],
            LightKind::Ambient => &["color", "intensity"],
        };
        let p = self.props(el, allowed)?;
        let h = format!("__l{}", self.lights);
        self.lights += 1;
        let mut props: Vec<(String, String)> = Vec::new();
        let mut effects: Vec<String> = Vec::new();
        let k = str_lit(kind.as_str());
        match self.num_prop(&p, "intensity", cx)? {
            N::Absent => props.push(("intensity".into(), num_lit(kind.intensity(1.0)))),
            N::Static(v) => props.push(("intensity".into(), num_lit(kind.intensity(v)))),
            N::Dynamic(e) => effects.push(effect(&format!(
                "__scene.setLight({h}, \"intensity\", __k3d.intensity({k}, {e}));"
            ))),
        }
        if let Some(at) = p.get("color") {
            match self.fold(at.val, cx) {
                Some(x) => match linear_color(&x) {
                    Some(rgb) => props.push(("color".into(), sig_arr(&rgb))),
                    None => {
                        return self.bail(
                            at.span.start,
                            "color must be a CSS color string or a 0xRRGGBB number",
                        );
                    }
                },
                None => {
                    self.no_dyn(cx, at.span.start, "color")?;
                    let e = self.val(at.val);
                    effects.push(effect(&format!(
                        "__scene.setLight({h}, \"color\", __k3d.color({e}));"
                    )));
                }
            }
        }
        if let Some(at) = p.get("castShadow")
            && self.shadows
        {
            match self.fold(at.val, cx) {
                Some(Value::Bool(true)) => props.push(("castShadows".into(), "true".into())),
                Some(Value::Bool(false)) => {}
                Some(_) => return self.bail(at.span.start, "castShadow must be a boolean"),
                None => {
                    self.no_dyn(cx, at.span.start, "castShadow")?;
                    props.push(("castShadows".into(), self.val(at.val)));
                }
            }
        }
        if kind != LightKind::Ambient {
            self.light_geometry(kind, &h, &p, cx, &mut props, &mut effects)?;
        }
        let call = format!("__scene.light({k}, {})", obj_lit(props));
        if effects.is_empty() {
            self.light_stmts.push(format!("{call};"));
        } else {
            self.light_stmts.push(format!("const {h} = {call};"));
            self.light_stmts.extend(effects);
        }
        Ok(())
    }

    fn num_prop(&self, p: &Props<'a>, name: &str, cx: &Ctx<'_>) -> R<N> {
        let Some(at) = p.get(name) else {
            return Ok(N::Absent);
        };
        match self.fold(at.val, cx) {
            Some(Value::Num(n)) => Ok(N::Static(n)),
            Some(_) => self.bail(at.span.start, format!("{name} must be a number")),
            None => {
                self.no_dyn(cx, at.span.start, name)?;
                Ok(N::Dynamic(self.val(at.val)))
            }
        }
    }

    fn vec3_prop(&self, p: &Props<'a>, name: &str, cx: &Ctx<'_>) -> R<V3> {
        let Some(at) = p.get(name) else {
            return Ok(V3::Absent);
        };
        match self.fold(at.val, cx) {
            Some(x) => match vec3_of(&x) {
                Some(v) => Ok(V3::Static(v)),
                None => self.bail(at.span.start, format!("{name} is not a [x, y, z] array")),
            },
            None => {
                self.no_dyn(cx, at.span.start, name)?;
                Ok(V3::Dynamic(self.val(at.val)))
            }
        }
    }

    /// Position, direction, falloff and cone of a point, spot or
    /// directional light: computed here from constant inputs, otherwise
    /// by `__k3d.aimLight` in an effect.
    fn light_geometry(
        &self,
        kind: LightKind,
        h: &str,
        p: &Props<'a>,
        cx: &Ctx<'_>,
        props: &mut Vec<(String, String)>,
        effects: &mut Vec<String>,
    ) -> R<()> {
        let pos = match self.vec3_prop(p, "position", cx)? {
            V3::Absent => V3::Static([0.0; 3]),
            v => v,
        };
        let tgt = self.vec3_prop(p, "target", cx)?;
        match (&pos, &tgt) {
            (V3::Static(pos), V3::Static(_) | V3::Absent) => {
                let wp = math::transform_point(&cx.parent, *pos);
                props.push(("position".into(), num_arr(&wp)));
                // The runtime aims a directional light without a target at
                // the origin; a spot light's target defaults to the origin.
                let aim = match tgt {
                    V3::Static(t) => math::transform_point(&cx.parent, t),
                    _ if kind == LightKind::Spot => math::transform_point(&cx.parent, [0.0; 3]),
                    _ => [0.0; 3],
                };
                if kind != LightKind::Point {
                    props.push(("direction".into(), sig_arr(&math::direction(wp, aim))));
                }
            }
            _ => {
                let arg = |v: &V3| match v {
                    V3::Absent => "null".to_owned(),
                    V3::Static(s) => num_arr(s),
                    V3::Dynamic(e) => e.clone(),
                };
                let parent = if cx.parent == IDENTITY {
                    "null".to_owned()
                } else {
                    mat_arr(&cx.parent)
                };
                effects.push(effect(&format!(
                    "__k3d.aimLight(__scene, {h}, {}, {}, {}, {parent});",
                    str_lit(kind.as_str()),
                    arg(&pos),
                    arg(&tgt)
                )));
            }
        }
        if kind == LightKind::Directional {
            return Ok(());
        }
        let fixed =
            |what: &str| format!("a reactive {what} (the cone and falloff are fixed at creation)");
        match self.num_prop(p, "distance", cx)? {
            N::Static(d) if d != 0.0 => props.push(("falloff".into(), num_lit(d))),
            N::Dynamic(_) => {
                let at = p.get("distance").map_or(0, |a| a.span.start);
                return self.bail(at, fixed(&format!("{} distance", kind.as_str())));
            }
            _ => {}
        }
        if kind == LightKind::Spot {
            let mut angle = std::f64::consts::PI / 3.0;
            let mut penumbra = 0.0;
            for (name, slot) in [("angle", &mut angle), ("penumbra", &mut penumbra)] {
                match self.num_prop(p, name, cx)? {
                    N::Static(v) => *slot = v,
                    N::Dynamic(_) => {
                        let at = p.get(name).map_or(0, |a| a.span.start);
                        return self.bail(at, fixed(&format!("spotLight {name}")));
                    }
                    N::Absent => {}
                }
            }
            props.push(("outer".into(), num_lit(angle)));
            props.push(("inner".into(), num_lit(angle * (1.0 - penumbra))));
        }
        Ok(())
    }

    /// `<OrbitControls>` and `<Environment>` attach to the scene through
    /// calls to the runtime component functions.
    fn control(&mut self, role: Role, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<()> {
        let remote = role.control_name();
        self.no_dyn(cx, el.span.start, &format!("<{remote}>"))?;
        let allowed: &[&str] = if role == Role::OrbitControls {
            &[
                "target",
                "enableZoom",
                "enablePan",
                "enableRotate",
                "autoRotate",
                "autoRotateSpeed",
                "minDistance",
                "maxDistance",
            ]
        } else {
            &["preset", "files", "background", "intensity"]
        };
        let attrs = attributes(&el.opening_element)
            .or_else(|_| self.bail(el.span.start, format!("a spread prop on <{remote}>")))?;
        let mut entries = Vec::new();
        for at in attrs {
            if at.name == "key" {
                continue;
            }
            if !allowed.contains(&at.name) {
                return self.bail(
                    at.span.start,
                    format!(
                        "the prop \"{}\" on <{remote}> is not supported by the compiler",
                        at.name
                    ),
                );
            }
            let key = prop_key(at.name);
            match self.fold(at.val, cx) {
                Some(x) => entries.push(format!("{key}: {}", x.js())),
                // The controller re-reads its props every frame: keep them live.
                None if role == Role::OrbitControls => {
                    entries.push(format!("get {key}() {{ return {}; }}", self.val(at.val)));
                }
                None => entries.push(format!("{key}: {}", self.val(at.val))),
            }
        }
        let obj = if entries.is_empty() {
            "{}".to_owned()
        } else {
            format!("{{ {} }}", entries.join(", "))
        };
        let tag = tag_name(&el.opening_element.name);
        self.extra_stmts.push(format!("{}({obj});", callee(&tag)));
        Ok(())
    }

    /// The body of the setup function.
    fn assemble(&mut self, c: &CanvasProps<'a>) -> String {
        let mut opts: Vec<(String, String)> = Vec::new();
        if self.slots > 0 {
            opts.push(("slots".into(), self.slots.to_string()));
        }
        if !c.view.is_empty() {
            opts.push(("view".into(), obj_lit(c.view.iter().cloned())));
        }
        let mut camera = vec![
            format!("aperture: {}", num_lit(math::DEFAULT_APERTURE)),
            format!("shutter: {}", num_lit(math::DEFAULT_SHUTTER)),
            format!("iso: {}", num_lit(math::DEFAULT_ISO)),
        ];
        match c.camera {
            Some(AttrVal::Expr(Expression::ObjectExpression(o))) => {
                camera.extend(
                    o.properties
                        .iter()
                        .map(|p| self.m.text(p.span()).to_owned()),
                );
            }
            Some(v) => camera.push(format!("...{}", self.val(v))),
            None => {}
        }
        if let Some(e) = c.exposure {
            camera.push(format!("exposure: {}", self.val(e)));
        }
        opts.push(("camera".into(), format!("{{ {} }}", camera.join(", "))));
        if !self.assets.filament_url.is_empty() {
            opts.push(("filamentUrl".into(), str_lit(&self.assets.filament_url)));
        }
        if !self.assets.material_base.is_empty() {
            opts.push(("materialBase".into(), str_lit(&self.assets.material_base)));
        }
        opts.extend(c.opts.iter().cloned());
        let mut body = vec![format!(
            "const __scene = __k3d.scene(__canvas, {});",
            obj_lit(opts)
        )];
        for g in &self.geoms {
            body.push(format!("const {} = {};", g.name, g.call));
        }
        for m in &self.mats {
            body.push(format!("const {} = {};", m.name, m.call));
            for (key, expr, conv) in &m.dyn_params {
                let v = match conv {
                    Conv::None => expr.clone(),
                    Conv::Color3 => format!("__k3d.color({expr})"),
                    Conv::Color4 => format!("__k3d.color({expr}).concat(1)"),
                };
                body.push(effect(&format!(
                    "__scene.setMaterialParam({}, {}, {v});",
                    m.name,
                    str_lit(key)
                )));
            }
        }
        body.extend(self.static_stmts());
        body.append(&mut self.dyn_stmts);
        body.append(&mut self.light_stmts);
        body.append(&mut self.extra_stmts);
        if let Some(v) = c.on_created {
            body.push(format!("{}(__scene);", callee(&self.val(v))));
        }
        body.join(" ")
    }

    /// The fully static meshes. Two or more with the same geometry,
    /// material and flags and no handlers become one instanced call.
    fn static_stmts(&mut self) -> Vec<String> {
        let statics = std::mem::take(&mut self.statics);
        let mut order: Vec<(usize, usize, String, Vec<usize>)> = Vec::new();
        let mut singles = Vec::new();
        for (i, s) in statics.iter().enumerate() {
            if !s.events.is_empty() || !s.flags.is_static {
                singles.push(i);
                continue;
            }
            match order
                .iter_mut()
                .find(|(g, m, k, _)| *g == s.geom && *m == s.mat && *k == s.flags.key)
            {
                Some(group) => group.3.push(i),
                None => order.push((s.geom, s.mat, s.flags.key.clone(), vec![i])),
            }
        }
        let mut out = Vec::new();
        let single = |this: &mut Self, s: &StaticMesh, out: &mut Vec<String>| {
            let mut args = vec![
                this.geoms[s.geom].name.clone(),
                this.mats[s.mat].name.clone(),
                mat_arr(&s.matrix),
            ];
            if !s.flags.props.is_empty() {
                args.push(obj_lit(s.flags.props.iter().cloned()));
            }
            let call = format!("__scene.staticMesh({})", args.join(", "));
            if s.events.is_empty() {
                out.push(format!("{call};"));
                return;
            }
            let h = this.entity();
            out.push(format!("const {h} = {call};"));
            for (dom, handler) in &s.events {
                out.push(format!("__scene.on({h}, {}, {handler});", str_lit(dom)));
            }
        };
        for (g, m, _, members) in &order {
            if members.len() < 2 {
                single(self, &statics[members[0]], &mut out);
                continue;
            }
            let elems: Vec<String> = members
                .iter()
                .flat_map(|i| statics[*i].matrix.iter().map(|v| f32_lit(*v)))
                .collect();
            let mut args = vec![
                self.geoms[*g].name.clone(),
                self.mats[*m].name.clone(),
                members.len().to_string(),
                format!("new Float32Array([{}])", elems.join(", ")),
            ];
            let flags = &statics[members[0]].flags;
            if !flags.props.is_empty() {
                args.push(obj_lit(flags.props.iter().cloned()));
            }
            out.push(format!("__scene.instanced({});", args.join(", ")));
        }
        for i in singles {
            single(self, &statics[i], &mut out);
        }
        out
    }
}

#[derive(Default)]
struct CanvasProps<'a> {
    keep: Vec<Span>,
    view: Vec<(String, String)>,
    camera: Option<AttrVal<'a>>,
    exposure: Option<AttrVal<'a>>,
    opts: Vec<(String, String)>,
    on_created: Option<AttrVal<'a>>,
}

enum N {
    Absent,
    Static(f64),
    Dynamic(String),
}

enum V3 {
    Absent,
    Static([f64; 3]),
    Dynamic(String),
}

/// The Filament `.mat` source of a `<shaderMaterial>`.
pub(super) fn material_source(
    frag: &str,
    vert: &str,
    lit: bool,
    transparent: bool,
    uniforms: &[(String, &str)],
) -> String {
    let mut b = String::from("material {\n    name : krate_custom,\n");
    b.push_str(if lit {
        "    shadingModel : lit,\n"
    } else {
        "    shadingModel : unlit,\n"
    });
    b.push_str(if transparent {
        "    blending : transparent,\n"
    } else {
        "    blending : opaque,\n"
    });
    b.push_str("    requires : [ uv0 ]");
    if !uniforms.is_empty() {
        b.push_str(",\n    parameters : [\n");
        for (i, (name, typ)) in uniforms.iter().enumerate() {
            b.push_str(&format!("        {{ type : {typ}, name : \"{name}\" }}"));
            if i + 1 < uniforms.len() {
                b.push(',');
            }
            b.push('\n');
        }
        b.push_str("    ]");
    }
    b.push_str("\n}\n");
    if !vert.trim().is_empty() {
        b.push_str("\nvertex {\n    void materialVertex(inout MaterialVertexInputs material) {\n");
        b.push_str(vert);
        b.push_str("\n    }\n}\n");
    }
    b.push_str("\nfragment {\n    void material(inout MaterialInputs material) {\n        prepareMaterial(material);\n");
    b.push_str(frag);
    b.push('\n');
    if transparent && !lit {
        b.push_str("        material.baseColor.rgb *= material.baseColor.a;\n");
    }
    b.push_str("    }\n}\n");
    b
}
