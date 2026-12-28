//! `@krate/three`: the provably static parts of a `<Canvas>` become one
//! `<K3CompiledScene build={(__t) => {...}} />` per parent; the build
//! function makes the three.js objects directly (see
//! packages/three/src/engine/compiled.ts):
//!
//! - identical geometries and materials become one shared instance;
//! - static transforms become matrices computed here;
//! - two or more static meshes with the same geometry, material and props
//!   become one InstancedMesh filled from a Float32Array;
//! - a reactive position, rotation or scale becomes an effect that writes
//!   the object (or one instance matrix) directly.
//!
//! An element is compiled only when every prop and child is understood;
//! everything else stays JSX on the reconciler, which is the reference
//! behavior. `<Canvas compile={false}>` skips the pass.

use std::collections::HashMap;

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use oxc_syntax::symbol::SymbolId;

use super::fold::{Folder, Scope, Value, arr_lit, f32_lit, num_lit, obj_lit, prec_lit, str_lit};
use super::math::{self, IDENTITY, Mat4};
use super::{
    AttrVal, Module, apply, attributes, callee, fold_attr, imported_name, intrinsic_name,
    keep_lines, literal_vec3, map_call, plain_params, returned, value_imports,
};

const COMPILED_MODULE: &str = "@krate/three/engine/compiled";
const MAX_LOOP_ITEMS: usize = 4096;

/// The analysis of an element stopped: it stays JSX.
struct Bail;
type R<T> = Result<T, Bail>;

fn geometry_kind(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "boxGeometry" => "box",
        "sphereGeometry" => "sphere",
        "planeGeometry" => "plane",
        "cylinderGeometry" => "cylinder",
        "torusGeometry" => "torus",
        "circleGeometry" => "circle",
        _ => return None,
    })
}

fn is_material(tag: &str) -> bool {
    matches!(
        tag,
        "meshStandardMaterial"
            | "meshPhysicalMaterial"
            | "meshBasicMaterial"
            | "meshLambertMaterial"
            | "meshPhongMaterial"
    )
}

/// Constant material props an instance is shared for. Anything else (maps,
/// functions, reactive values) keeps the mesh on the reconciler.
fn is_material_prop(p: &str) -> bool {
    matches!(
        p,
        "color"
            | "roughness"
            | "metalness"
            | "opacity"
            | "transparent"
            | "wireframe"
            | "flatShading"
            | "emissive"
            | "emissiveIntensity"
            | "envMapIntensity"
            | "side"
            | "depthWrite"
            | "depthTest"
            | "visible"
            | "alphaTest"
            | "toneMapped"
            | "fog"
            | "clearcoat"
            | "clearcoatRoughness"
            | "transmission"
            | "ior"
            | "thickness"
            | "reflectivity"
            | "shininess"
            | "specular"
            | "name"
    )
}

/// Constant object props applied through applyProps.
fn is_object_prop(p: &str) -> bool {
    matches!(
        p,
        "name" | "visible" | "castShadow" | "receiveShadow" | "renderOrder" | "frustumCulled"
    )
}

fn is_event(p: &str) -> bool {
    matches!(
        p,
        "onClick"
            | "onDoubleClick"
            | "onContextMenu"
            | "onWheel"
            | "onPointerOver"
            | "onPointerOut"
            | "onPointerEnter"
            | "onPointerLeave"
            | "onPointerMove"
            | "onPointerDown"
            | "onPointerUp"
            | "onPointerCancel"
    )
}

fn is_transform(p: &str) -> bool {
    matches!(p, "position" | "rotation" | "scale")
}

const TRANSFORMS: [&str; 3] = ["position", "rotation", "scale"];

/// A reactive transform prop: its source, and the three element sources
/// when it is a literal `[x, y, z]`.
#[derive(Clone)]
struct DynVec {
    text: String,
    elems: Option<Vec<String>>,
}

/// One transform prop of a group or mesh.
#[derive(Clone)]
enum TV {
    Absent,
    Static([f64; 3]),
    Dynamic(DynVec),
}

impl TV {
    fn or(&self, def: [f64; 3]) -> [f64; 3] {
        match self {
            TV::Static(v) => *v,
            _ => def,
        }
    }
}

#[derive(Clone)]
struct Geom {
    kind: &'static str,
    args: Vec<f64>,
    key: String,
}

#[derive(Clone)]
struct Mat {
    tag: String,
    props: Vec<(String, Value)>,
    key: String,
}

impl Mat {
    /// A transparent material is sorted per object, so it is never
    /// instanced.
    fn opaque(&self) -> bool {
        !self.props.iter().any(|(k, v)| match (k.as_str(), v) {
            ("transparent", Value::Bool(true)) => true,
            ("opacity", Value::Num(n)) => *n < 1.0,
            _ => false,
        })
    }
}

/// A `.map` over a constant array whose items are meshes of one geometry
/// and material with reactive transforms: one InstancedMesh, written by
/// one effect per item.
struct Dyn<'a> {
    geo: Geom,
    mat: Mat,
    props: Vec<(String, Value)>,
    count: usize,
    parent: Mat4,
    list: String,
    params: Vec<&'a str>,
    t: [Option<DynVec>; 3],
}

/// A compiled group or mesh.
struct Node<'a> {
    mesh: bool,
    t: [TV; 3],
    props: Vec<(String, Value)>,
    events: Vec<(String, String)>,
    geo: Option<Geom>,
    mat: Option<Mat>,
    kids: Vec<Node<'a>>,
    /// All own transform props are constant.
    static_local: bool,
    /// The ancestors' too, so `world` is relative to the compiled root.
    chain_static: bool,
    plain: bool,
    local: Mat4,
    world: Mat4,
    dynamic: Option<Box<Dyn<'a>>>,
    /// Folded into an InstancedMesh.
    instanced: bool,
}

impl Node<'_> {
    fn empty() -> Self {
        Node {
            mesh: false,
            t: [TV::Absent, TV::Absent, TV::Absent],
            props: Vec::new(),
            events: Vec::new(),
            geo: None,
            mat: None,
            kids: Vec::new(),
            static_local: false,
            chain_static: false,
            plain: false,
            local: [0.0; 16],
            world: [0.0; 16],
            dynamic: None,
            instanced: false,
        }
    }

    /// A static, anonymous, handler-free, opaque mesh whose whole ancestor
    /// chain is static and carries no props of its own.
    fn instance_key(&self) -> Option<String> {
        let (Some(g), Some(m)) = (&self.geo, &self.mat) else {
            return None;
        };
        if !self.mesh
            || self.dynamic.is_some()
            || !self.chain_static
            || !self.plain
            || !self.events.is_empty()
            || !m.opaque()
            || self.props.iter().any(|(k, _)| k == "name")
        {
            return None;
        }
        Some(format!("{}#{}#{}", g.key, m.key, props_key(&self.props)))
    }

    /// A plain group left with nothing to hold.
    fn vanishes(&self) -> bool {
        !self.mesh
            && self.dynamic.is_none()
            && self.props.is_empty()
            && self
                .kids
                .iter()
                .all(|k| k.instanced || k.dynamic.is_some() || k.vanishes())
    }
}

fn props_key(props: &[(String, Value)]) -> String {
    props
        .iter()
        .map(|(k, v)| format!("{k}={}", v.js()))
        .collect::<Vec<_>>()
        .join("|")
}

fn props_obj(props: &[(String, Value)]) -> String {
    obj_lit(props.iter().map(|(k, v)| (k.clone(), v.js())))
}

#[derive(Clone, Copy)]
struct Ctx<'s> {
    parent: Mat4,
    chain_static: bool,
    plain: bool,
    sc: Option<&'s Scope<'s>>,
    in_loop: bool,
}

const ROOT: Ctx<'static> = Ctx {
    parent: IDENTITY,
    chain_static: true,
    plain: true,
    sc: None,
    in_loop: false,
};

/// Compiles the static parts of the module's `@krate/three` Canvases.
pub(super) fn rewrite(m: &Module<'_, '_>) -> Option<String> {
    let mut canvas: HashMap<(SymbolId, bool), ()> = HashMap::new();
    for (decl, src) in value_imports(m.program) {
        if src != "@krate/three" {
            continue;
        }
        for s in decl.specifiers.iter().flatten() {
            if let Some(sym) = s.local().symbol_id.get() {
                match imported_name(s) {
                    Some("Canvas") => {
                        canvas.insert((sym, false), ());
                    }
                    Some("*") => {
                        canvas.insert((sym, true), ());
                    }
                    _ => {}
                }
            }
        }
    }
    if canvas.is_empty() {
        return None;
    }
    let f = Folder::new(m.program, m.semantic.scoping());
    let is_canvas = |el: &JSXElement<'_>| match &el.opening_element.name {
        JSXElementName::IdentifierReference(id) => f
            .symbol(id)
            .is_some_and(|s| canvas.contains_key(&(s, false))),
        JSXElementName::MemberExpression(mem) => {
            mem.property.name == "Canvas"
                && matches!(&mem.object, JSXMemberExpressionObject::IdentifierReference(id)
                    if f.symbol(id).is_some_and(|s| canvas.contains_key(&(s, true))))
        }
        _ => false,
    };
    let mut c = Compiler {
        m,
        f: &f,
        count: 0,
        edits: Vec::new(),
    };
    for el in m.outermost(is_canvas) {
        if compile_enabled(&f, el) {
            c.children(&el.children, true);
        }
    }
    if c.count == 0 {
        return None;
    }
    let first = m
        .program
        .body
        .first()
        .map_or(m.src.len() as u32, |s| s.span().start);
    c.edits.push((
        Span::new(first, first),
        format!(
            "import {{ CompiledScene as K3CompiledScene }} from {}; ",
            str_lit(COMPILED_MODULE)
        ),
    ));
    Some(apply(m.src, c.edits))
}

/// `compile` absent or the constant true. Any other value (false, or an
/// expression the compiler cannot read) keeps the Canvas on the runtime
/// path.
fn compile_enabled(f: &Folder<'_, '_>, el: &JSXElement<'_>) -> bool {
    for item in &el.opening_element.attributes {
        if let JSXAttributeItem::Attribute(a) = item
            && matches!(&a.name, JSXAttributeName::Identifier(id) if id.name == "compile")
        {
            let val = match &a.value {
                None => AttrVal::True,
                Some(JSXAttributeValue::StringLiteral(s)) => AttrVal::Str(s),
                Some(JSXAttributeValue::ExpressionContainer(c)) => {
                    match c.expression.as_expression() {
                        Some(e) => AttrVal::Expr(e),
                        None => return false,
                    }
                }
                Some(v) => AttrVal::Other(v.span()),
            };
            return fold_attr(f, val, None) == Some(Value::Bool(true));
        }
    }
    true
}

struct Compiler<'r, 'b, 'a> {
    m: &'r Module<'b, 'a>,
    f: &'r Folder<'b, 'a>,
    count: usize,
    edits: Vec<(Span, String)>,
}

impl<'a> Compiler<'_, '_, 'a> {
    /// Rewrites a children list: the compiled children become one
    /// element where the first of them was. `top` is true for the
    /// Canvas's own list, whose compiled subtree sits directly in the scene.
    fn children(&mut self, list: &'a [JSXChild<'a>], top: bool) {
        let mut compiled: Vec<Node<'a>> = Vec::new();
        let mut taken: Vec<Span> = Vec::new();
        for ch in list {
            match ch {
                JSXChild::Element(el) => {
                    let name = intrinsic_name(el);
                    if matches!(name, Some("mesh" | "group"))
                        && let Ok(n) = self.element(el, &ROOT)
                    {
                        compiled.push(n);
                        taken.push(el.span);
                        continue;
                    }
                    if name.is_some() {
                        self.children(&el.children, false);
                    }
                }
                JSXChild::ExpressionContainer(c) => {
                    if let Some(e) = c.expression.as_expression()
                        && let Ok(nodes) = self.map_expr(e, &ROOT)
                    {
                        compiled.extend(nodes);
                        taken.push(c.span);
                    }
                }
                JSXChild::Fragment(f) => self.children(&f.children, top),
                _ => {}
            }
        }
        let Some((first, rest)) = taken.split_first() else {
            return;
        };
        self.count += 1;
        let text = compiled_element(&mut compiled, top);
        let at = text.len() - " }} />".len();
        self.edits
            .push((*first, keep_lines(self.m, *first, &text, at)));
        for span in rest {
            self.edits.push((*span, keep_lines(self.m, *span, "", 0)));
        }
    }

    fn element(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<Node<'a>> {
        match intrinsic_name(el) {
            Some("group") => self.group(el, cx),
            Some("mesh") => self.mesh(el, cx),
            _ => Err(Bail),
        }
    }

    /// The props of an element; spreads, `ref` and every prop `allowed`
    /// rejects abort.
    fn attrs(
        &self,
        el: &'a JSXElement<'a>,
        allowed: impl Fn(&str) -> bool,
    ) -> R<Vec<(&'a str, AttrVal<'a>)>> {
        let attrs = attributes(&el.opening_element).map_err(|_| Bail)?;
        let mut out = Vec::new();
        for a in attrs {
            if a.name == "key" {
                continue;
            }
            if !allowed(a.name) {
                return Err(Bail);
            }
            out.push((a.name, a.val));
        }
        Ok(out)
    }

    fn dyn_vec(&self, v: AttrVal<'a>) -> DynVec {
        DynVec {
            text: self.m.val_text(v),
            elems: literal_vec3(self.m, v),
        }
    }

    fn vec(&self, p: &[(&str, AttrVal<'a>)], name: &str, cx: &Ctx<'_>) -> R<TV> {
        let Some((_, v)) = p.iter().rev().find(|(n, _)| *n == name) else {
            return Ok(TV::Absent);
        };
        let Some(x) = fold_attr(self.f, *v, cx.sc) else {
            if cx.in_loop {
                return Err(Bail);
            }
            return Ok(TV::Dynamic(self.dyn_vec(*v)));
        };
        match (&x, name) {
            (Value::Num(n), "scale") => Ok(TV::Static([*n; 3])),
            (Value::Arr(a), _) if a.len() == 3 => {
                let n = |i: usize| a[i].num().ok_or(Bail);
                Ok(TV::Static([n(0)?, n(1)?, n(2)?]))
            }
            // A number position, a four-element euler, ...: r3f's own handling.
            _ => Err(Bail),
        }
    }

    /// The constant props `allowed` accepts, sorted by name.
    fn const_props(
        &self,
        p: &[(&str, AttrVal<'a>)],
        allowed: fn(&str) -> bool,
        cx: &Ctx<'_>,
    ) -> R<Vec<(String, Value)>> {
        let mut out: Vec<(String, Value)> = Vec::new();
        for (name, v) in p {
            if !allowed(name) {
                continue;
            }
            match fold_attr(self.f, *v, cx.sc) {
                Some(x @ (Value::Num(_) | Value::Str(_) | Value::Bool(_))) => {
                    out.retain(|(k, _)| k != name);
                    out.push(((*name).to_owned(), x));
                }
                _ => return Err(Bail),
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn transforms(&self, n: &mut Node<'a>, p: &[(&str, AttrVal<'a>)], cx: &Ctx<'_>) -> R<()> {
        for (i, name) in TRANSFORMS.iter().enumerate() {
            n.t[i] = self.vec(p, name, cx)?;
        }
        n.static_local = !n.t.iter().any(|t| matches!(t, TV::Dynamic(_)));
        n.chain_static = cx.chain_static && n.static_local;
        if n.static_local {
            n.local = math::trs(
                n.t[0].or([0.0; 3]),
                n.t[1].or([0.0; 3]),
                n.t[2].or([1.0; 3]),
            );
            n.world = math::mul(&cx.parent, &n.local);
        }
        Ok(())
    }

    fn group(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<Node<'a>> {
        let p = self.attrs(el, |n| is_transform(n) || is_object_prop(n))?;
        let mut n = Node::empty();
        n.props = self.const_props(&p, is_object_prop, cx)?;
        self.transforms(&mut n, &p, cx)?;
        n.plain = cx.plain && n.props.is_empty();
        let kid = Ctx {
            parent: n.world,
            chain_static: n.chain_static,
            plain: n.plain,
            ..*cx
        };
        n.kids = self.child_nodes(&el.children, &kid)?;
        Ok(n)
    }

    fn child_nodes(&self, list: &'a [JSXChild<'a>], cx: &Ctx<'_>) -> R<Vec<Node<'a>>> {
        let mut out = Vec::new();
        for ch in list {
            match ch {
                JSXChild::Text(t) if t.value.trim().is_empty() => {}
                JSXChild::ExpressionContainer(c) => {
                    let Some(e) = c.expression.as_expression() else {
                        continue;
                    };
                    if matches!(self.f.fold(e, cx.sc), Some(Value::Null | Value::Bool(_))) {
                        continue;
                    }
                    out.extend(self.map_expr(e, cx)?);
                }
                JSXChild::Element(el) => out.push(self.element(el, cx)?),
                JSXChild::Fragment(f) => out.extend(self.child_nodes(&f.children, cx)?),
                _ => return Err(Bail),
            }
        }
        Ok(out)
    }

    fn mesh(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<Node<'a>> {
        let p = self.attrs(el, |n| is_transform(n) || is_object_prop(n) || is_event(n))?;
        let mut n = Node::empty();
        n.mesh = true;
        n.props = self.const_props(&p, is_object_prop, cx)?;
        for (name, v) in &p {
            if is_event(name) {
                if cx.in_loop {
                    return Err(Bail);
                }
                n.events.retain(|(k, _)| k != name);
                n.events.push(((*name).to_owned(), self.m.val_text(*v)));
            }
        }
        n.events.sort();
        self.transforms(&mut n, &p, cx)?;
        n.plain = cx.plain;
        let (g, m) = self.mesh_parts(el, cx)?;
        n.geo = Some(g);
        n.mat = Some(m);
        Ok(n)
    }

    /// The one geometry and one material a mesh is made of.
    fn mesh_parts(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<(Geom, Mat)> {
        let (mut geo, mut mat) = (None, None);
        for ch in &el.children {
            match ch {
                JSXChild::Text(t) if t.value.trim().is_empty() => {}
                JSXChild::Element(c) => {
                    let name = intrinsic_name(c).ok_or(Bail)?;
                    if geometry_kind(name).is_some() && geo.is_none() {
                        geo = Some(&**c);
                    } else if is_material(name) && mat.is_none() {
                        mat = Some(&**c);
                    } else {
                        return Err(Bail);
                    }
                }
                _ => return Err(Bail),
            }
        }
        Ok((
            self.geometry(geo.ok_or(Bail)?, cx)?,
            self.material(mat.ok_or(Bail)?, cx)?,
        ))
    }

    fn geometry(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<Geom> {
        let p = self.attrs(el, |n| n == "args")?;
        let kind = intrinsic_name(el).and_then(geometry_kind).ok_or(Bail)?;
        let mut args = Vec::new();
        if let Some((_, v)) = p.last() {
            let Some(Value::Arr(a)) = fold_attr(self.f, *v, cx.sc) else {
                return Err(Bail);
            };
            for x in a {
                args.push(x.num().ok_or(Bail)?);
            }
        }
        let key = format!(
            "{kind}:{}",
            args.iter()
                .map(|a| num_lit(*a))
                .collect::<Vec<_>>()
                .join(",")
        );
        Ok(Geom { kind, args, key })
    }

    fn material(&self, el: &'a JSXElement<'a>, cx: &Ctx<'_>) -> R<Mat> {
        let p = self.attrs(el, is_material_prop)?;
        let tag = intrinsic_name(el).ok_or(Bail)?.to_owned();
        let props = self.const_props(&p, is_material_prop, cx)?;
        let key = format!("{tag}|{}", props_key(&props));
        Ok(Mat { tag, props, key })
    }

    /// `{LIST.map((item, i) => <mesh/>)}` over a constant array: unrolled
    /// at compile time or, when it returns a mesh with reactive
    /// transforms, one dynamic InstancedMesh.
    fn map_expr(&self, e: &'a Expression<'a>, cx: &Ctx<'_>) -> R<Vec<Node<'a>>> {
        let (list_e, f) = map_call(e).ok_or(Bail)?;
        let Some(Value::Arr(items)) = self.f.fold(list_e, cx.sc) else {
            return Err(Bail);
        };
        if items.len() > MAX_LOOP_ITEMS {
            return Err(Bail);
        }
        let ret = returned(f).ok_or(Bail)?;
        let params = plain_params(f).ok_or(Bail)?;
        let scope_for = |i: usize| {
            let mut vars = Vec::new();
            if let Some((_, s)) = params.first() {
                vars.push((*s, items[i].clone()));
            }
            if let Some((_, s)) = params.get(1) {
                vars.push((*s, Value::Num(i as f64)));
            }
            Scope {
                parent: cx.sc,
                vars,
            }
        };
        if let Some(mesh) = mesh_return(ret)
            && items.len() >= 2
            && self.reactive_item(mesh, &scope_for(0))
        {
            let d = self.dynamic(mesh, &params, list_e, items.len(), &scope_for, cx)?;
            let mut n = Node::empty();
            n.dynamic = Some(Box::new(d));
            return Ok(vec![n]);
        }
        let mut out = Vec::new();
        for i in 0..items.len() {
            let sc = scope_for(i);
            let item = Ctx {
                sc: Some(&sc),
                in_loop: true,
                ..*cx
            };
            out.extend(self.returned(ret, &item)?);
        }
        Ok(out)
    }

    fn returned(&self, e: &'a Expression<'a>, cx: &Ctx<'_>) -> R<Vec<Node<'a>>> {
        match e {
            Expression::ParenthesizedExpression(p) => self.returned(&p.expression, cx),
            Expression::JSXElement(el) => Ok(vec![self.element(el, cx)?]),
            Expression::JSXFragment(f) => self.child_nodes(&f.children, cx),
            _ => Err(Bail),
        }
    }

    /// Whether a transform prop of the mesh does not fold for an item.
    fn reactive_item(&self, mesh: &'a JSXElement<'a>, sc: &Scope<'_>) -> bool {
        attributes(&mesh.opening_element)
            .unwrap_or_default()
            .iter()
            .any(|a| is_transform(a.name) && fold_attr(self.f, a.val, Some(sc)).is_none())
    }

    /// A `.map` of reactive meshes. Every item must resolve to the same
    /// geometry, material and constant props, and the ancestors must be
    /// static plain groups: the instances are composed against one matrix.
    /// The callback runs in the browser, so it cannot sit inside a list
    /// that was unrolled here (its variables would not exist there).
    fn dynamic<'s>(
        &self,
        mesh: &'a JSXElement<'a>,
        params: &[(&'a str, SymbolId)],
        list_e: &'a Expression<'a>,
        count: usize,
        scope_for: &dyn Fn(usize) -> Scope<'s>,
        cx: &Ctx<'_>,
    ) -> R<Dyn<'a>> {
        if !cx.chain_static || !cx.plain || cx.in_loop {
            return Err(Bail);
        }
        let p = self.attrs(mesh, |n| is_transform(n) || is_object_prop(n))?;
        if p.iter().any(|(n, _)| *n == "name") {
            return Err(Bail);
        }
        let first = scope_for(0);
        let mut shared: Option<(Geom, Mat, Vec<(String, Value)>)> = None;
        for i in 0..count {
            let sc = scope_for(i);
            let item = Ctx {
                chain_static: true,
                plain: true,
                sc: Some(&sc),
                in_loop: true,
                ..*cx
            };
            let props = self.const_props(&p, is_object_prop, &item)?;
            let (g, m) = self.mesh_parts(mesh, &item)?;
            match &shared {
                None => shared = Some((g, m, props)),
                Some((g0, m0, p0)) => {
                    if g.key != g0.key || m.key != m0.key || props_key(&props) != props_key(p0) {
                        return Err(Bail);
                    }
                }
            }
            // A prop is reactive for every item or for none.
            for (name, v) in &p {
                if is_transform(name)
                    && fold_attr(self.f, *v, Some(&sc)).is_some()
                        != fold_attr(self.f, *v, Some(&first)).is_some()
                {
                    return Err(Bail);
                }
            }
        }
        let (geo, mat, props) = shared.ok_or(Bail)?;
        if !mat.opaque() {
            return Err(Bail);
        }
        let t = TRANSFORMS.map(|name| {
            p.iter()
                .rev()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| self.dyn_vec(*v))
        });
        Ok(Dyn {
            geo,
            mat,
            props,
            count,
            parent: cx.parent,
            list: callee(&self.m.expr_text(list_e)),
            params: params.iter().map(|(n, _)| *n).collect(),
            t,
        })
    }
}

/// The `<mesh>` a callback returns directly.
fn mesh_return<'a>(e: &'a Expression<'a>) -> Option<&'a JSXElement<'a>> {
    match e.without_parentheses() {
        Expression::JSXElement(el) if intrinsic_name(el) == Some("mesh") => Some(el),
        _ => None,
    }
}

/// `<K3CompiledScene top build={...} />` for the nodes.
fn compiled_element(nodes: &mut [Node<'_>], top: bool) -> String {
    let groups = collect_instances(nodes);
    let mut e = Emitter::default();
    for n in nodes.iter() {
        e.node(n, "__t.root");
    }
    for g in &groups {
        e.instanced(g);
    }
    let mut body = e.decls;
    body.append(&mut e.body);
    format!(
        "<K3CompiledScene {}build={{(__t) => {{ {} }}}} />",
        if top { "top " } else { "" },
        body.join(" ")
    )
}

/// The static meshes that share a geometry, material and props.
struct InstGroup {
    key: String,
    geo: Geom,
    mat: Mat,
    props: Vec<(String, Value)>,
    mats: Vec<Mat4>,
}

/// Marks the static meshes that repeat and returns their groups.
fn collect_instances(nodes: &mut [Node<'_>]) -> Vec<InstGroup> {
    fn walk(list: &[Node<'_>], out: &mut Vec<InstGroup>) {
        for n in list {
            walk(&n.kids, out);
            let Some(key) = n.instance_key() else {
                continue;
            };
            match out.iter_mut().find(|g| g.key == key) {
                Some(g) => g.mats.push(n.world),
                None => out.push(InstGroup {
                    key,
                    geo: n.geo.clone().expect("mesh"),
                    mat: n.mat.clone().expect("mesh"),
                    props: n.props.clone(),
                    mats: vec![n.world],
                }),
            }
        }
    }
    fn mark(list: &mut [Node<'_>], keys: &[String]) {
        for n in list {
            mark(&mut n.kids, keys);
            if n.instance_key().is_some_and(|k| keys.contains(&k)) {
                n.instanced = true;
            }
        }
    }
    let mut groups = Vec::new();
    walk(nodes, &mut groups);
    groups.retain(|g| g.mats.len() >= 2);
    let keys: Vec<String> = groups.iter().map(|g| g.key.clone()).collect();
    mark(nodes, &keys);
    groups
}

/// A matrix argument: `true` for the identity.
fn mat_lit(m: &Mat4) -> String {
    if *m == IDENTITY {
        "true".into()
    } else {
        arr_lit(m.iter().map(|v| prec_lit(*v)))
    }
}

/// Drops trailing `null` arguments after index `keep`, which the runtime
/// treats as absent.
fn trim_tail(args: &mut Vec<String>, keep: usize) {
    while args.len() > keep && args.last().is_some_and(|a| a == "null") {
        args.pop();
    }
}

/// Drops an `undefined` world matrix that ends the arguments.
fn trim_world(args: &mut Vec<String>, idx: usize) {
    if args.len() == idx + 1 && args[idx] == "undefined" {
        args.pop();
    }
}

/// The body of one build function.
#[derive(Default)]
struct Emitter {
    geo_var: Vec<String>,
    mat_var: Vec<String>,
    decls: Vec<String>,
    body: Vec<String>,
    objects: usize,
    writers: usize,
}

impl Emitter {
    fn geometry(&mut self, g: &Geom) -> String {
        if let Some(i) = self.geo_var.iter().position(|k| *k == g.key) {
            return format!("__g{i}");
        }
        let name = format!("__g{}", self.geo_var.len());
        self.geo_var.push(g.key.clone());
        let mut args = vec![str_lit(g.kind)];
        if !g.args.is_empty() {
            args.push(arr_lit(g.args.iter().map(|a| num_lit(*a))));
        }
        self.decls
            .push(format!("const {name} = __t.geo({});", args.join(", ")));
        name
    }

    fn material(&mut self, m: &Mat) -> String {
        if let Some(i) = self.mat_var.iter().position(|k| *k == m.key) {
            return format!("__m{i}");
        }
        let name = format!("__m{}", self.mat_var.len());
        self.mat_var.push(m.key.clone());
        let mut args = vec![str_lit(&m.tag)];
        if !m.props.is_empty() {
            args.push(props_obj(&m.props));
        }
        self.decls
            .push(format!("const {name} = __t.mat({});", args.join(", ")));
        name
    }

    fn node(&mut self, n: &Node<'_>, parent: &str) {
        if let Some(d) = &n.dynamic {
            self.dynamic(d);
            return;
        }
        if n.instanced {
            return;
        }
        if n.vanishes() {
            // Reactive instanced meshes below it still live at the root.
            for k in &n.kids {
                self.node(k, parent);
            }
            return;
        }
        // The constant props, then the constant transform props, applied
        // through applyProps so the object holds the values the author wrote.
        let mut props = n.props.clone();
        for (name, t) in TRANSFORMS.iter().zip(&n.t) {
            if let TV::Static(v) = t {
                props.push((
                    (*name).to_owned(),
                    Value::Arr(v.iter().map(|x| Value::Num(*x)).collect()),
                ));
            }
        }
        let props_arg = if props.is_empty() {
            "null".to_owned()
        } else {
            props_obj(&props)
        };
        let local = if n.static_local {
            mat_lit(&n.local)
        } else {
            "null".into()
        };
        let world = match (n.chain_static, n.static_local && n.world == n.local) {
            (false, _) => "null".into(),
            // The runtime reads an omitted world matrix as the local one.
            (true, true) => "undefined".into(),
            (true, false) => mat_lit(&n.world),
        };
        let call = if n.mesh {
            let geo = self.geometry(n.geo.as_ref().expect("mesh"));
            let mat = self.material(n.mat.as_ref().expect("mesh"));
            let handlers = if n.events.is_empty() {
                "null".into()
            } else {
                obj_lit(n.events.iter().cloned())
            };
            let mut args = vec![
                parent.to_owned(),
                geo,
                mat,
                local,
                world,
                props_arg,
                handlers,
            ];
            trim_tail(&mut args, 5);
            trim_world(&mut args, 4);
            format!("__t.mesh({})", args.join(", "))
        } else {
            let mut args = vec![parent.to_owned(), local, world, props_arg];
            trim_tail(&mut args, 3);
            trim_world(&mut args, 2);
            format!("__t.group({})", args.join(", "))
        };
        if n.kids.is_empty() && n.static_local {
            self.body.push(format!("{call};"));
            return;
        }
        let name = format!("__o{}", self.objects);
        self.objects += 1;
        self.body.push(format!("const {name} = {call};"));
        for (field, t) in TRANSFORMS.iter().zip(&n.t) {
            if let TV::Dynamic(v) = t {
                let write = match &v.elems {
                    Some(elems) => format!("{name}.{field}.set({});", elems.join(", ")),
                    None => format!("__t.vec({name}.{field}, {});", v.text),
                };
                self.body.push(format!("__t.fx(() => {{ {write} }});"));
            }
        }
        for k in &n.kids {
            self.node(k, &name);
        }
    }

    fn instanced(&mut self, g: &InstGroup) {
        let elems: Vec<String> = g
            .mats
            .iter()
            .flat_map(|m| m.iter().map(|v| f32_lit(*v)))
            .collect();
        let mut args = vec![
            "__t.root".to_owned(),
            self.geometry(&g.geo),
            self.material(&g.mat),
            format!("new Float32Array([{}])", elems.join(", ")),
        ];
        if !g.props.is_empty() {
            args.push(props_obj(&g.props));
        }
        self.body
            .push(format!("__t.instances({});", args.join(", ")));
    }

    /// One InstancedMesh and one effect per item writing its matrix.
    fn dynamic(&mut self, d: &Dyn<'_>) {
        let w = format!("__w{}", self.writers);
        self.writers += 1;
        let parent = if d.parent == IDENTITY {
            "null".to_owned()
        } else {
            arr_lit(d.parent.iter().map(|v| prec_lit(*v)))
        };
        let mut args = vec![
            "__t.root".to_owned(),
            self.geometry(&d.geo),
            self.material(&d.mat),
            d.count.to_string(),
            parent,
        ];
        if !d.props.is_empty() {
            args.push(props_obj(&d.props));
        }
        trim_tail(&mut args, 4);
        self.body.push(format!(
            "const {w} = __t.dynamicInstances({});",
            args.join(", ")
        ));
        let mut names = vec!["__item", "__i"];
        for (i, p) in d.params.iter().enumerate() {
            names[i] = p;
        }
        let idx = names[1];
        // setv takes nine numbers when every transform is absent or a
        // literal [x, y, z]; set takes whole values otherwise.
        let literal: Option<Vec<String>> =
            d.t.iter()
                .zip([0.0, 0.0, 1.0])
                .map(|(t, def)| match t {
                    None => Some(vec![num_lit(def); 3]),
                    Some(v) => v.elems.clone(),
                })
                .collect::<Option<Vec<_>>>()
                .map(|parts| parts.concat());
        let write = match literal {
            Some(nums) => format!("{w}.setv({idx}, {});", nums.join(", ")),
            None => {
                let parts: Vec<String> =
                    d.t.iter()
                        .map(|t| {
                            t.as_ref()
                                .map_or_else(|| "undefined".to_owned(), |v| v.text.clone())
                        })
                        .collect();
                format!("{w}.set({idx}, {});", parts.join(", "))
            }
        };
        self.body.push(format!(
            "{}.forEach(({}, {idx}) => {{ __t.fx(() => {{ {write} }}); }});",
            d.list, names[0]
        ));
    }
}
