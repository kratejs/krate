//! The cases of Go's scene3d_test.go, three_test.go and shader_test.go.
//! Every rewritten module must parse and keep its line count.

use std::cell::RefCell;

use krate_diag::{Diagnostic, Severity};

use super::*;

#[derive(Default)]
struct FakeEnv {
    assets: Option<Result<Assets, String>>,
    shader_error: Option<Diagnostic>,
    shaders: RefCell<Vec<String>>,
}

impl Env for FakeEnv {
    fn assets(&self) -> Result<Assets, String> {
        self.assets.clone().unwrap_or_else(|| Ok(Assets::default()))
    }
    fn shader(&self, mat: &[u8]) -> Result<String, Diagnostic> {
        if let Some(d) = &self.shader_error {
            return Err(d.clone());
        }
        self.shaders
            .borrow_mut()
            .push(String::from_utf8_lossy(mat).into_owned());
        Ok(format!("/assets/3d/{}.filamat", matc::shader_hash(mat)))
    }
}

struct Out {
    out: String,
    orig: String,
    changed: bool,
    diags: Vec<Diagnostic>,
}

fn checked(src: String, code: Option<String>, diags: Vec<Diagnostic>) -> Out {
    if let Some(c) = &code {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, c, SourceType::tsx()).parse();
        assert!(
            !ret.diagnostics.has_errors(),
            "output does not parse: {:?}\n{c}",
            ret.diagnostics
        );
        assert_eq!(
            c.lines().count(),
            src.lines().count(),
            "line count changed:\n{c}"
        );
    }
    Out {
        changed: code.is_some(),
        out: code.unwrap_or_else(|| src.clone()),
        orig: src,
        diags,
    }
}

const HEADER: &str = "import { Canvas, OrbitControls, Environment } from \"@krate/3d\";\nimport { createSignal, For } from \"@krate/runtime\";\n";

fn k3d_raw(env: &FakeEnv, src: &str) -> Out {
    let mut diags = Vec::new();
    let code = with_module("page.tsx", src, |m| k3d::rewrite(m, env, &mut diags));
    checked(src.to_owned(), code, diags)
}

fn k3d_env(env: &FakeEnv, body: &str) -> Out {
    k3d_raw(env, &format!("{HEADER}{body}"))
}

fn k3d(body: &str) -> Out {
    k3d_env(&FakeEnv::default(), body)
}

fn page(scene: &str, pre: &str) -> String {
    format!(
        "{pre}\nexport default function Page() {{\n  const [rotY, setRotY] = createSignal(0);\n  return ({scene});\n}}\n"
    )
}

impl Out {
    fn has(&self, subs: &[&str]) {
        for s in subs {
            assert!(
                self.out.contains(s),
                "output does not contain {s:?}:\n{}",
                self.out
            );
        }
    }
    fn lacks(&self, subs: &[&str]) {
        for s in subs {
            assert!(
                !self.out.contains(s),
                "output contains {s:?}:\n{}",
                self.out
            );
        }
    }
    fn count(&self, s: &str) -> usize {
        self.out.matches(s).count()
    }
    fn compiled(&self) {
        assert!(self.changed, "not compiled: {:?}\n{}", self.diags, self.out);
    }
    fn fallback(&self, reason: &str) {
        assert!(
            !self.changed,
            "expected the Canvas to stay untouched:\n{}",
            self.out
        );
        assert_eq!(self.out, self.orig);
        assert_eq!(self.diags.len(), 1, "{:?}", self.diags);
        let d = &self.diags[0];
        assert!(
            d.code.as_str() == "KR8701" && d.is_warning() && !d.hint.is_empty() && d.line > 0,
            "bad diagnostic: {d:?}"
        );
        assert!(
            d.message.contains(reason),
            "{:?} does not mention {reason:?}",
            d.message
        );
    }
}

fn arrays_after(out: &str, marker: &str) -> Vec<Vec<f64>> {
    let mut res = Vec::new();
    let mut rest = out;
    while let Some(i) = rest.find(marker) {
        rest = &rest[i..];
        let (j, k) = (rest.find('[').expect("["), rest.find(']').expect("]"));
        res.push(
            rest[j + 1..k]
                .split(',')
                .map(|s| s.trim().parse::<f64>().expect("number"))
                .collect(),
        );
        rest = &rest[k..];
    }
    res
}

fn want_matrix(got: &[f64], want: [f64; 16]) {
    assert_eq!(got.len(), 16, "{got:?}");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() < 1e-5,
            "element {i} = {g}, want {w}\ngot {got:?}"
        );
    }
}

#[test]
fn static_flattening_nested_groups() {
    let r = k3d(&page(
        r#"<Canvas>
      <group position={[0, 1, 0]} rotation={[0, Math.PI / 2, 0]} scale={2}>
        <mesh position={[1, 0, 0]}><boxGeometry /><meshStandardMaterial /></mesh>
        <group position={[0, 0, H]}>
          <mesh><boxGeometry args={[2, 2, 2]} /><meshStandardMaterial /></mesh>
        </group>
      </group>
    </Canvas>"#,
        "const H = 1;",
    ));
    r.compiled();
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    r.has(&["K3dCanvas", "setup={", "__k3d.scene(__canvas"]);
    r.lacks(&["<group", "<mesh", "<Canvas", "dynamicMesh"]);
    let ms = arrays_after(&r.out, "staticMesh(");
    assert_eq!(ms.len(), 2, "{}", r.out);
    want_matrix(
        &ms[0],
        [
            0., 0., -2., 0., 0., 2., 0., 0., 2., 0., 0., 0., 0., 1., -2., 1.,
        ],
    );
    want_matrix(
        &ms[1],
        [
            0., 0., -2., 0., 0., 2., 0., 0., 2., 0., 0., 0., 2., 1., 0., 1.,
        ],
    );
}

#[test]
fn static_folds_module_constants() {
    let r = k3d(&page(
        "<Canvas><mesh position={[X * 2, -Y, 0]} rotation={[TURN / 4, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
        "const X = 1.5;\nconst Y = X + 1;\nconst TURN = 2 * Math.PI;",
    ));
    r.compiled();
    want_matrix(
        &arrays_after(&r.out, "staticMesh(")[0],
        [
            1., 0., 0., 0., 0., 0., 1., 0., 0., -1., 0., 0., 3., -2.5, 0., 1.,
        ],
    );
}

#[test]
fn shadowed_const_is_not_folded() {
    let r = k3d(r#"
const X = 1;
export default function Page(props) {
  const X = props.x;
  return <Canvas><mesh position={[X, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh></Canvas>;
}"#);
    r.has(&["dynamicMesh", "__scene.pos(0, X, 0, 0)"]);
    r.lacks(&["staticMesh"]);
}

#[test]
fn reactive_transforms_get_slots_and_effects() {
    let r = k3d(&page(
        r##"<Canvas>
      <group position={[0, 1, 0]}>
        <mesh position={[2, 0, 0]}><boxGeometry /><meshStandardMaterial color="orange" /></mesh>
        <mesh rotation={[0, rotY(), 0]} position={[rotY(), 1, 0]} scale={2} onClick={() => setRotY(rotY() + 0.5)}>
          <sphereGeometry args={[1, 32, 16]} />
          <meshStandardMaterial color="#4488ff" roughness={0.4} />
        </mesh>
      </group>
    </Canvas>"##,
        "",
    ));
    r.compiled();
    r.has(&[
        "slots: 1",
        "__scene.staticMesh(__g0, __m0, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 2, 1, 0, 1]);",
        "__scene.dynamicMesh(0, __g1, __m1, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 1, 0, 1], { scale: [2, 2, 2] });",
        "__scene.pos(0, rotY(), 1, 0)",
        "__scene.rot(0, 0, rotY(), 0)",
        r#"__scene.on(__e0, "click", () => setRotY(rotY() + 0.5))"#,
    ]);
    assert_eq!(r.count("__k3d.effect("), 2, "{}", r.out);
    r.lacks(&["__scene.scale("]);
}

#[test]
fn non_literal_reactive_vector_passed_whole() {
    let r = k3d(&page(
        "<Canvas><mesh position={pos()} scale={s()}><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
        "declare const pos: () => number[]; declare const s: () => number;",
    ));
    r.has(&["__scene.pos(0, pos())", "__scene.scale(0, s())"]);
}

#[test]
fn mixed_static_and_dynamic_siblings() {
    let r = k3d(&page(
        r#"<Canvas>
      <mesh position={[0, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>
      <mesh position={[rotY(), 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>
      <mesh position={[0, 3, 0]}><boxGeometry /><meshBasicMaterial /></mesh>
    </Canvas>"#,
        "",
    ));
    r.has(&[
        "__scene.instanced(__g0, __m0, 2, new Float32Array([",
        "__scene.dynamicMesh(0, __g0, __m0",
    ]);
    assert_eq!(r.count("__scene.geometry("), 1);
    assert_eq!(r.count("__scene.material("), 1);
}

#[test]
fn dedupe() {
    let r = k3d(&page(
        r##"<Canvas>
      <mesh position={[1, 0, 0]}><boxGeometry args={[1, 1, 1]} /><meshStandardMaterial color="red" roughness={0.5} /></mesh>
      <mesh position={[0, 1, 0]} onClick={f}><boxGeometry /><meshStandardMaterial roughness={0.5} color="#f00" /></mesh>
      <mesh position={[0, 0, 1]} onClick={f}><boxGeometry args={[2, 1, 1]} /><meshStandardMaterial color="red" roughness={0.6} /></mesh>
    </Canvas>"##,
        "declare const f: () => void;",
    ));
    assert_eq!(r.count("__scene.geometry("), 3, "{}", r.out);
    assert_eq!(r.count("__scene.material("), 2, "{}", r.out);
}

fn float32(out: &str) -> Vec<f64> {
    let start = out.find("new Float32Array([").expect("instanced") + "new Float32Array([".len();
    let end = start + out[start..].find(']').expect("]");
    out[start..end]
        .split(',')
        .map(|s| s.trim().parse().expect("number"))
        .collect()
}

#[test]
fn auto_instancing_repeated_jsx() {
    let r = k3d(&page(
        r#"<Canvas>
      <mesh position={[0, 0, 0]}><boxGeometry /><meshStandardMaterial color="red" /></mesh>
      <mesh position={[1, 0, 0]}><boxGeometry /><meshStandardMaterial color="red" /></mesh>
      <mesh position={[2, 0, 0]}><boxGeometry /><meshStandardMaterial color="red" /></mesh>
    </Canvas>"#,
        "",
    ));
    r.has(&["__scene.instanced(__g0, __m0, 3, new Float32Array(["]);
    r.lacks(&["staticMesh", "dynamicMesh"]);
    let nums = float32(&r.out);
    assert_eq!(nums.len(), 48);
    for i in 0..3 {
        assert_eq!(nums[i * 16 + 12], i as f64);
    }
}

#[test]
fn auto_instancing_map_over_const_array() {
    let r = k3d(&page(
        r#"<Canvas>
{GRID.map((p, i) => (
        <mesh position={[p.x, p.y * 2, i]} scale={0.5}><sphereGeometry args={[1, 8, 8]} /><meshStandardMaterial color="gold" /></mesh>
      ))}
    </Canvas>"#,
        "const GRID = [{ x: 1, y: 1 }, { x: 2, y: 2 }, { x: 3, y: 3 }, { x: 4, y: 4 }];",
    ));
    r.compiled();
    r.has(&["__scene.instanced(__g0, __m0, 4, new Float32Array(["]);
    r.lacks(&[".map(", "staticMesh"]);
    assert_eq!(r.count("__scene.geometry("), 1);
    let nums = float32(&r.out);
    assert_eq!(&nums[3 * 16 + 12..3 * 16 + 15], &[4.0, 8.0, 3.0]);
}

#[test]
fn events_keep_meshes_individual() {
    let r = k3d(&page(
        r#"<Canvas>
      <mesh onClick={a} onPointerOver={b} onPointerOut={b} onPointerMove={b} onPointerDown={b} onPointerUp={b}><boxGeometry /><meshBasicMaterial /></mesh>
      <mesh position={[1, 0, 0]} onClick={a}><boxGeometry /><meshBasicMaterial /></mesh>
    </Canvas>"#,
        "declare const a: () => void; declare const b: () => void;",
    ));
    r.lacks(&["instanced"]);
    r.has(&[
        "const __e0 = __scene.staticMesh(",
        r#"__scene.on(__e0, "click", a)"#,
        r#""pointerover", b"#,
        r#""pointerout", b"#,
        r#""pointermove", b"#,
        r#""pointerdown", b"#,
        r#""pointerup", b"#,
        r#"__scene.on(__e1, "click", a)"#,
    ]);
}

#[test]
fn material_colors() {
    for (color, want) in [
        (r#""orange""#, "[1, 0.376262, 0, 1]"),
        (r##""#4488ff""##, "[0.0578054, 0.246201, 1, 1]"),
        ("{0x4488ff}", "[0.0578054, 0.246201, 1, 1]"),
        (r##""#f80""##, "[1, 0.246201, 0, 1]"),
        (r#""rgb(255, 0, 0)""#, "[1, 0, 0, 1]"),
        (r#""nonsense""#, "[1, 1, 1, 1]"),
        (r#""white""#, "[1, 1, 1, 1]"),
    ] {
        let r = k3d(&page(
            &format!(
                "<Canvas><mesh><boxGeometry /><meshStandardMaterial color={color} /></mesh></Canvas>"
            ),
            "",
        ));
        r.has(&[&format!("baseColor: {want}")]);
    }
}

#[test]
fn material_params_and_transparency() {
    let r = k3d(&page(
        r#"<Canvas>
      <mesh><boxGeometry /><meshPhysicalMaterial color="black" emissive="red" metalness={0.2} clearcoat={1} opacity={0.5} /></mesh>
      <mesh position={[1, 0, 0]}><boxGeometry /><meshStandardMaterial transparent map="/t.png" /></mesh>
      <mesh position={[2, 0, 0]}><boxGeometry /><meshStandardMaterial color={c()} emissive={e()} roughness={rough()} opacity={o()} /></mesh>
    </Canvas>"#,
        "declare const c: () => string; declare const e: () => string; declare const rough: () => number; declare const o: () => number;",
    ));
    r.has(&[
        r#"__scene.material("physical", { baseColor: [0, 0, 0, 1], emissive: [1, 0, 0], metallic: 0.2, clearcoat: 1, opacity: 0.5, transparent: true })"#,
        r#"__scene.material("standard", { baseColorMap: "/t.png", transparent: true })"#,
        r#"__scene.material("standard", { transparent: true })"#,
        r#"__scene.setMaterialParam(__m2, "baseColor", __k3d.color(c()).concat(1))"#,
        r#"__scene.setMaterialParam(__m2, "emissive", __k3d.color(e()))"#,
        r#"__scene.setMaterialParam(__m2, "roughness", rough())"#,
        r#"__scene.setMaterialParam(__m2, "opacity", o())"#,
    ]);
}

#[test]
fn light_calibration() {
    let r = k3d(&page(
        r##"<Canvas shadows>
      <directionalLight intensity={1.5} position={[0, 4, 0]} color="#ffffff" castShadow />
      <pointLight intensity={2} position={[1, 2, 3]} distance={10} />
      <spotLight intensity={1} position={[0, 5, 0]} angle={0.5} penumbra={0.2} target={[0, 0, 0]} castShadow={false} />
      <ambientLight intensity={0.5} color="red" />
      <directionalLight />
    </Canvas>"##,
        "",
    ));
    let point = fold::js_number(2.0 * 4.0 * std::f64::consts::PI * 1000.0);
    let spot = fold::js_number(4.0 * std::f64::consts::PI * 1000.0);
    r.has(&[
        r#"__scene.light("directional", { intensity: 165000, color: [1, 1, 1], castShadows: true, position: [0, 4, 0], direction: [0, -1, 0] })"#,
        &format!(r#"__scene.light("point", {{ intensity: {point}, position: [1, 2, 3], falloff: 10 }})"#),
        &format!(r#"__scene.light("spot", {{ intensity: {spot}, position: [0, 5, 0], direction: [0, -1, 0], outer: 0.5, inner: 0.4 }})"#),
        r#"__scene.light("ambient", { intensity: 15000, color: [1, 0, 0] })"#,
        r#"__scene.light("directional", { intensity: 110000, position: [0, 0, 0], direction: [0, 0, 0] })"#,
    ]);
}

#[test]
fn shadow_flags() {
    let r = k3d(&page(
        "<Canvas><directionalLight position={[0, 1, 0]} castShadow /><mesh castShadow receiveShadow><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
        "",
    ));
    r.lacks(&["castShadow: true", "castShadows"]);
    let r = k3d(&page(
        "<Canvas shadows><mesh castShadow receiveShadow><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
        "",
    ));
    r.has(&["{ castShadow: true, receiveShadow: true }"]);
}

#[test]
fn reactive_light_props() {
    let r = k3d(&page(
        r#"<Canvas>
      <directionalLight intensity={rotY()} color={col()} position={[rotY(), 5, 0]} />
      <spotLight position={[0, 5, 0]} target={tgt()} />
    </Canvas>"#,
        "declare const col: () => string; declare const tgt: () => number[];",
    ));
    r.has(&[
        r#"__scene.setLight(__l0, "intensity", __k3d.intensity("directional", rotY()))"#,
        r#"__scene.setLight(__l0, "color", __k3d.color(col()))"#,
        r#"__k3d.aimLight(__scene, __l0, "directional", [rotY(), 5, 0], null, null)"#,
        r#"__k3d.aimLight(__scene, __l1, "spot", [0, 5, 0], tgt(), null)"#,
    ]);
}

#[test]
fn canvas_props() {
    let r = k3d(&page(
        r#"<Canvas shadows bloom ssao={{ radius: 1 }} antialias="taa" toneMapping="filmic" exposure={0.5}
        camera={{ position: [0, 2, 6], target: [0, 1, 0], fov: 50 }} class="stage" style={{ height: "400px" }} id="c"
        pixelRatio={1} onCreated={ready}>
      <mesh><boxGeometry /><meshBasicMaterial /></mesh>
    </Canvas>"#,
        "declare const ready: (s: unknown) => void;",
    ));
    r.has(&[
        r#"class="stage""#,
        r#"id="c""#,
        r#"style={{ height: "400px" }}"#,
        r#"view: { shadows: true, bloom: true, ssao: { radius: 1 }, antialias: "taa", toneMapping: "filmic" }"#,
        "camera: { aperture: 16, shutter: 0.008, iso: 100, position: [0, 2, 6], target: [0, 1, 0], fov: 50, exposure: 0.5 }",
        "pixelRatio: 1",
        "ready(__scene)",
    ]);
}

#[test]
fn canvas_defaults_and_controls() {
    let r = k3d(&page(
        r#"<Canvas><OrbitControls autoRotate target={[0, 1, 0]} minDistance={rotY()} /><Environment preset="studio" intensity={rotY()} /></Canvas>"#,
        "",
    ));
    r.has(&[
        "camera: { aperture: 16, shutter: 0.008, iso: 100 }",
        "OrbitControls({ autoRotate: true, target: [0, 1, 0], get minDistance() { return rotY(); } })",
        r#"Environment({ preset: "studio", intensity: rotY() })"#,
    ]);
    r.lacks(&["slots:"]);
}

#[test]
fn only_krate_3d_canvas_is_compiled() {
    let r = k3d_raw(
        &FakeEnv::default(),
        "import { Canvas } from \"@krate/three\";\nexport default function P() { return <Canvas><mesh position={[0,0,0]}/></Canvas>; }",
    );
    assert!(!r.changed && r.diags.is_empty());
}

#[test]
fn aliased_import_and_canvas_import_pruned() {
    let r = k3d_raw(
        &FakeEnv::default(),
        "import { Canvas as Stage } from \"@krate/3d/runtime\";\nexport default function P() { return <Stage><mesh><boxGeometry /><meshBasicMaterial /></mesh></Stage>; }",
    );
    r.compiled();
    r.has(&[r#"from "@krate/3d/runtime/compiled""#]);
    r.lacks(&[r#"from "@krate/3d/runtime";"#, "Stage"]);
}

#[test]
fn fallbacks() {
    for (name, scene, pre, reason) in [
        (
            "spread on mesh",
            "<Canvas><mesh {...p}><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
            "declare const p: object;",
            "spread prop on <mesh>",
        ),
        (
            "spread on canvas",
            "<Canvas {...p}><mesh><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
            "declare const p: object;",
            "spread prop on <Canvas>",
        ),
        (
            "unknown component",
            "<Canvas><Robot /></Canvas>",
            "declare const Robot: () => null;",
            "component <Robot>",
        ),
        (
            "unknown element",
            "<Canvas><torus /></Canvas>",
            "",
            "<torus>",
        ),
        (
            "reactive group",
            "<Canvas><group position={[rotY(), 0, 0]}><mesh><boxGeometry /><meshBasicMaterial /></mesh></group></Canvas>",
            "",
            "reactive <group> transform",
        ),
        (
            "map over signal",
            "<Canvas>{list().map((p) => <mesh position={[p, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>)}</Canvas>",
            "declare const list: () => number[];",
            "not a constant array",
        ),
        (
            "for over signal",
            "<Canvas><For each={list()}>{(p) => <mesh position={[p, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>}</For></Canvas>",
            "declare const list: () => number[];",
            "not a constant array",
        ),
        (
            "reactive inside for",
            "<Canvas><For each={[1, 2]}>{(p) => <mesh position={[p, rotY(), 0]}><boxGeometry /><meshBasicMaterial /></mesh>}</For></Canvas>",
            "",
            "inside a list callback",
        ),
        (
            "reactive geometry args",
            "<Canvas><mesh><boxGeometry args={[rotY(), 1, 1]} /><meshBasicMaterial /></mesh></Canvas>",
            "",
            "reactive geometry args",
        ),
        (
            "expression child",
            "<Canvas>{rotY() > 1 && <mesh><boxGeometry /><meshBasicMaterial /></mesh>}</Canvas>",
            "",
            "expression child",
        ),
        (
            "map reactive inside",
            "<Canvas>{LIST.map((x) => <mesh position={[x, rotY(), 0]}><boxGeometry /><meshBasicMaterial /></mesh>)}</Canvas>",
            "const LIST = [1, 2];",
            "inside a list callback",
        ),
        (
            "map with block body",
            "<Canvas>{LIST.map((x) => { const y = x; return <mesh position={[y, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>; })}</Canvas>",
            "const LIST = [1, 2];",
            "returns one scene element",
        ),
        (
            "mesh without material",
            "<Canvas><mesh><boxGeometry /></mesh></Canvas>",
            "",
            "without both a geometry and a material",
        ),
        (
            "unknown canvas prop",
            "<Canvas frameloop=\"never\"><mesh><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
            "",
            "\"frameloop\"",
        ),
        (
            "dynamic shader source",
            "<Canvas><mesh><boxGeometry /><shaderMaterial fragmentShader={src()} /></mesh></Canvas>",
            "declare const src: () => string;",
            "not a static string",
        ),
        (
            "nested mesh",
            "<Canvas><mesh><boxGeometry /><meshBasicMaterial /><mesh><boxGeometry /><meshBasicMaterial /></mesh></mesh></Canvas>",
            "",
            "inside <mesh>",
        ),
        (
            "bad vector",
            "<Canvas><mesh position={[1, 2]}><boxGeometry /><meshBasicMaterial /></mesh></Canvas>",
            "",
            "not a [x, y, z] array",
        ),
        (
            "reactive spot angle",
            "<Canvas><spotLight angle={rotY()} /></Canvas>",
            "",
            "reactive spotLight angle",
        ),
        ("text child", "<Canvas>hello</Canvas>", "", "text inside"),
    ] {
        krate_diag::errln!("case {name}");
        k3d(&page(scene, pre)).fallback(reason);
    }
}

#[test]
fn fallback_only_affects_that_canvas() {
    let r = k3d(r#"
export function A() { return <Canvas><mesh><boxGeometry /><meshBasicMaterial /></mesh></Canvas>; }
export function B() { return <Canvas><Robot /></Canvas>; }
"#);
    r.compiled();
    assert_eq!(r.diags.len(), 1);
    r.has(&[
        "K3dCanvas",
        "<Canvas>",
        r#"import { Canvas, OrbitControls, Environment } from "@krate/3d""#,
    ]);
    assert!(r.diags[0].source.contains("Robot"), "{:?}", r.diags[0]);
}

#[test]
fn for_component_over_const_array() {
    let r = k3d(&page(
        "<Canvas><For each={[1, 2, 3]}>{(x) => <mesh position={[x, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>}</For></Canvas>",
        "",
    ));
    r.has(&["__scene.instanced(__g0, __m0, 3,"]);
    r.lacks(&["<For"]);
    let r = k3d(&page(
        r#"<Canvas>
      <For each={[0, 1]}>{(i) => (
        <For each={[0, 1]}>{(j) => <><mesh position={[i, j, 0]}><boxGeometry /><meshBasicMaterial /></mesh></>}</For>
      )}</For>
    </Canvas>"#,
        "",
    ));
    r.has(&["__scene.instanced(__g0, __m0, 4,"]);
}

#[test]
fn assets_reach_the_scene() {
    let a = Assets {
        filament_url: "/base/assets/3d/filament-1.53.4/filament.js".into(),
        material_base: "/base/assets/3d/materials-1.53.4".into(),
    };
    let env = FakeEnv {
        assets: Some(Ok(a)),
        ..Default::default()
    };
    let r = k3d_env(
        &env,
        &page(
            "<Canvas><mesh><boxGeometry /><meshStandardMaterial /></mesh></Canvas>",
            "",
        ),
    );
    r.compiled();
    r.has(&[
        r#"filamentUrl: "/base/assets/3d/filament-1.53.4/filament.js""#,
        r#"materialBase: "/base/assets/3d/materials-1.53.4""#,
    ]);
    // A Canvas left to the runtime gets the same URLs as props.
    let fb = k3d_env(
        &env,
        &page(
            "<Canvas><Unknown /></Canvas>",
            "declare const Unknown: () => null;",
        ),
    );
    fb.has(&[
        r#"filamentUrl={"/base/assets/3d/filament-1.53.4/filament.js"}"#,
        r#"materialBase={"/base/assets/3d/materials-1.53.4"}"#,
    ]);
    assert_eq!(fb.diags.len(), 1);
}

#[test]
fn missing_filament_warns() {
    let env = FakeEnv {
        assets: Some(Err("the `filament` package is not installed".into())),
        ..Default::default()
    };
    let r = k3d_env(
        &env,
        &page(
            "<Canvas><mesh><boxGeometry /><meshStandardMaterial /></mesh></Canvas>",
            "",
        ),
    );
    r.compiled();
    assert_eq!(r.diags.len(), 1, "{:?}", r.diags);
    let d = &r.diags[0];
    assert!(
        d.code.as_str() == "KR8702" && d.is_warning() && d.hint.contains("install filament"),
        "{d:?}"
    );
    r.lacks(&["filamentUrl"]);
}

const SHADER_SCENE: &str = r#"<Canvas>
  <mesh>
    <boxGeometry />
    <shaderMaterial
      fragmentShader={FRAG}
      vertexShader="material.worldPosition.y += materialParams.amp * sin(materialParams.t);"
      uniforms={{ amp: 0.2, tint: [1, 0.5, 0.25], t: { type: "float", value: rotY() } }}
    />
  </mesh>
  <mesh position={[2, 0, 0]}>
    <boxGeometry />
    <shaderMaterial
      fragmentShader={FRAG}
      vertexShader="material.worldPosition.y += materialParams.amp * sin(materialParams.t);"
      uniforms={{ amp: 0.2, tint: [1, 0.5, 0.25], t: { type: "float", value: rotY() } }}
    />
  </mesh>
</Canvas>"#;

const FRAG: &str = "const FRAG = `material.baseColor = vec4(materialParams.tint, 1.0);`;";

#[test]
fn shader_material_compiles() {
    let env = FakeEnv::default();
    let r = k3d_env(&env, &page(SHADER_SCENE, FRAG));
    r.compiled();
    let mats = env.shaders.borrow();
    let mat = &mats[0];
    for want in [
        "shadingModel : unlit,",
        "blending : opaque,",
        "requires : [ uv0 ]",
        "{ type : float, name : \"amp\" }",
        "{ type : float3, name : \"tint\" }",
        "{ type : float, name : \"t\" }",
        "void materialVertex(inout MaterialVertexInputs material) {",
        "material.worldPosition.y += materialParams.amp * sin(materialParams.t);",
        "void material(inout MaterialInputs material) {",
        "prepareMaterial(material);",
        "material.baseColor = vec4(materialParams.tint, 1.0);",
    ] {
        assert!(mat.contains(want), "{want:?} missing:\n{mat}");
    }
    let hash = matc::shader_hash(mat.as_bytes());
    r.has(&[
        &format!(r#"__scene.material("custom", {{ url: "/assets/3d/{hash}.filamat", params: {{ amp: 0.2, tint: [1, 0.5, 0.25] }} }})"#),
        r#"__scene.setMaterialParam(__m0, "t", rotY())"#,
        r#"__scene.setMaterialParam(__m1, "t", rotY())"#,
    ]);
}

#[test]
fn shader_material_shared_when_static() {
    let r = k3d(&page(
        r#"<Canvas>
      <mesh><boxGeometry /><shaderMaterial fragmentShader="material.baseColor = vec4(1.0);" /></mesh>
      <mesh position={[1, 0, 0]}><boxGeometry /><shaderMaterial fragmentShader="material.baseColor = vec4(1.0);" /></mesh>
    </Canvas>"#,
        "",
    ));
    assert_eq!(r.count(r#"__scene.material("custom""#), 1, "{}", r.out);
    r.has(&["__scene.instanced(__g0, __m0, 2,"]);
}

#[test]
fn shader_material_sources() {
    let src = k3d::material_source("material.baseColor = vec4(1.0);", "", true, true, &[]);
    for want in [
        "shadingModel : lit,",
        "blending : transparent,",
        "requires : [ uv0 ]\n}",
    ] {
        assert!(src.contains(want), "{want:?}:\n{src}");
    }
    assert!(
        !src.contains("parameters")
            && !src.contains("vertex {")
            && !src.contains("*= material.baseColor.a")
    );
    let unlit = k3d::material_source("x;", "", false, true, &[]);
    assert!(unlit.contains("material.baseColor.rgb *= material.baseColor.a;"));

    let env = FakeEnv::default();
    let r = k3d_env(
        &env,
        &page(
            r#"<Canvas><mesh><boxGeometry /><shaderMaterial transparent shadingModel="lit" fragmentShader="material.baseColor = vec4(1.0, 0.0, 0.0, 0.5);" /></mesh></Canvas>"#,
            "",
        ),
    );
    r.has(&["transparent: true"]);
    let mats = env.shaders.borrow();
    assert!(mats[0].contains("blending : transparent,") && mats[0].contains("shadingModel : lit,"));
}

#[test]
fn shader_failure_is_a_positioned_error() {
    let env = FakeEnv {
        shader_error: Some(
            Diagnostic::error("matc failed").with_hint("set KRATE_FILAMENT_MATC to a matc binary"),
        ),
        ..Default::default()
    };
    let r = k3d_env(
        &env,
        &page(
            r#"<Canvas><mesh><boxGeometry /><shaderMaterial fragmentShader="material.baseColor = vec4(1.0);" /></mesh></Canvas>"#,
            "",
        ),
    );
    assert!(!r.changed);
    assert_eq!(r.diags.len(), 1);
    let d = &r.diags[0];
    assert!(
        d.severity == Severity::Error
            && d.file == "page.tsx"
            && d.line > 0
            && d.hint.contains("KRATE_FILAMENT_MATC"),
        "{d:?}"
    );
}

#[test]
fn shader_bad_uniforms_fall_back() {
    for u in [
        r#"{ "bad-name": 1 }"#,
        r#"{ a: "str" }"#,
        "{ a: [1, 2] }",
        r#"{ a: { type: "mat4", value: 1 } }"#,
        "{ ...o }",
    ] {
        let env = FakeEnv::default();
        let r = k3d_env(
            &env,
            &page(
                &format!(
                    r#"<Canvas><mesh><boxGeometry /><shaderMaterial fragmentShader="x;" uniforms={{{u}}} /></mesh></Canvas>"#
                ),
                "declare const o: object;",
            ),
        );
        assert!(!r.changed && r.diags.len() == 1, "{u}: {:?}", r.diags);
        assert!(env.shaders.borrow().is_empty(), "{u}");
    }
}

fn fold_src(src: &str) -> Option<fold::Value> {
    let text = format!("const __x = {src};");
    with_module("e.ts", &text, |m| {
        let f = fold::Folder::new(m.program, m.semantic.scoping());
        let Statement::VariableDeclaration(d) = &m.program.body[0] else {
            return None;
        };
        f.fold(d.declarations[0].init.as_ref()?, None)
    })
}

#[test]
fn fold_arithmetic() {
    for (src, want) in [
        ("Math.PI / 2", std::f64::consts::PI / 2.0),
        ("-Math.PI", -std::f64::consts::PI),
        ("2 ** 3 + 1", 9.0),
        ("Math.max(1, 4) * 2", 8.0),
        ("[1, 2, 3][1]", 2.0),
        ("0x10 + 1_000", 1016.0),
        ("(1 + 2) * 3", 9.0),
        ("true ? 5 : 6", 5.0),
        ("Math.sqrt(16) % 3", 1.0),
        ("Math.round(2.5)", 3.0),
        ("'ab'.length", 2.0),
        ("[1, 2, 3].length", 3.0),
        ("Math.min(Math.PI, 3) / 3", 1.0),
    ] {
        match fold_src(src) {
            Some(fold::Value::Num(n)) => assert!((n - want).abs() < 1e-9, "{src} = {n}"),
            other => panic!("{src} = {other:?}"),
        }
    }
    for src in [
        "foo()",
        "x + 1",
        "Math.random()",
        "a.b",
        "[...a]",
        "{ a: f() }",
    ] {
        assert_eq!(fold_src(src), None, "{src} must not fold");
    }
    // A local `Math` is not the global one.
    assert_eq!(fold_src("((Math) => Math.PI)({ PI: 1 })"), None);
}

const THREE_HEADER: &str = "import { Canvas, useFrame } from \"@krate/three\";\nimport { OrbitControls } from \"@krate/three/drei\";\nimport { createSignal } from \"@krate/runtime\";\n";

fn three_raw(src: &str) -> Out {
    let code = with_module("page.tsx", src, three::rewrite);
    checked(src.to_owned(), code, Vec::new())
}

fn three_scene(scene: &str, pre: &str) -> Out {
    three_raw(&format!(
        "{THREE_HEADER}{pre}\nexport default function Page() {{\n  const [rotY, setRotY] = createSignal(0);\n  let ref;\n  return ({scene});\n}}\n"
    ))
}

/// Printed code made comparable: no spaces, single quotes.
fn squash(s: &str) -> String {
    s.replace(' ', "").replace('"', "'")
}

impl Out {
    fn t_has(&self, subs: &[&str]) {
        for s in subs {
            assert!(
                squash(&self.out).contains(&squash(s)),
                "output does not contain {s:?}:\n{}",
                self.out
            );
        }
    }
    fn t_lacks(&self, subs: &[&str]) {
        for s in subs {
            assert!(
                !squash(&self.out).contains(&squash(s)),
                "output contains {s:?}:\n{}",
                self.out
            );
        }
    }
    fn t_count(&self, s: &str) -> usize {
        squash(&self.out).matches(&squash(s)).count()
    }
    fn untouched(&self) {
        assert!(
            !self.changed && self.out == self.orig,
            "expected no change:\n{}",
            self.out
        );
    }
}

/// Every 16-number array literal of the output.
fn matrices(out: &str) -> Vec<Vec<f64>> {
    let mut res = Vec::new();
    let mut rest = out;
    while let Some(i) = rest.find('[') {
        rest = &rest[i + 1..];
        let Some(end) = rest.find(']') else { break };
        let nums: Option<Vec<f64>> = rest[..end]
            .split(',')
            .map(|s| s.trim().parse().ok())
            .collect();
        if let Some(n) = nums.filter(|n| n.len() == 16) {
            res.push(n);
        }
    }
    res
}

fn bx(extra: &str) -> String {
    format!(
        r#"<mesh {extra}><boxGeometry args={{[1, 1, 1]}} /><meshStandardMaterial color="orange" roughness={{0.4}} /></mesh>"#
    )
}

#[test]
fn three_shares_geometry_and_material() {
    let r = three_scene(
        &format!(
            r#"<Canvas>{}{}<mesh name="c"><sphereGeometry args={{[1, 8, 8]}} /><meshStandardMaterial color="orange" roughness={{0.4}} /></mesh></Canvas>"#,
            bx(r#"name="a" position={[1, 0, 0]}"#),
            bx(r#"name="b" position={[2, 0, 0]}"#)
        ),
        "",
    );
    r.compiled();
    r.t_has(&[
        "K3CompiledScene",
        "__t.geo('box', [1,1,1])",
        "__t.geo('sphere', [1,8,8])",
    ]);
    assert_eq!(r.t_count("__t.geo("), 2);
    assert_eq!(r.t_count("__t.mat("), 1, "{}", r.out);
    assert_eq!(r.t_count("__t.mesh("), 3);
    r.t_lacks(&["<mesh", "boxGeometry"]);
}

#[test]
fn three_static_matrices() {
    let r = three_scene(
        r#"<Canvas>
      <group name="g" position={[0, 1, 0]} rotation={[0, Math.PI / 2, 0]} scale={2}>
        <mesh name="m" position={[1, 0, 0]}><boxGeometry /><meshBasicMaterial /></mesh>
      </group>
    </Canvas>"#,
        "",
    );
    r.compiled();
    let ms = matrices(&r.out);
    assert_eq!(ms.len(), 3, "{}", r.out);
    want_matrix(
        &ms[0],
        [
            0., 0., -2., 0., 0., 2., 0., 0., 2., 0., 0., 0., 0., 1., 0., 1.,
        ],
    );
    want_matrix(
        &ms[1],
        [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 1., 0., 0., 1.,
        ],
    );
    want_matrix(
        &ms[2],
        [
            0., 0., -2., 0., 0., 2., 0., 0., 2., 0., 0., 0., 0., 1., -2., 1.,
        ],
    );
    r.t_has(&[
        "__t.group(__t.root, [",
        "{name:'g',position:[0,1,0],rotation:[0,1.5707963267948966,0],scale:[2,2,2]}",
        "<K3CompiledScene top build",
    ]);
}

#[test]
fn three_instances_repeated_meshes() {
    let r = three_scene(
        &format!(
            "<Canvas>{}{}{}<mesh><sphereGeometry /><meshStandardMaterial /></mesh></Canvas>",
            bx("position={[1, 0, 0]}"),
            bx("position={[0, 2, 0]}"),
            bx("position={[0, 0, 3]} scale={2}")
        ),
        "",
    );
    r.t_has(&[
        "__t.mesh(__t.root, __g0, __m0, true)",
        "__t.instances(__t.root, __g1, __m1, new Float32Array([",
    ]);
    assert_eq!(r.t_count("__t.instances("), 1);
    let nums = float32(&r.out);
    assert_eq!(nums.len(), 48);
    assert_eq!(
        (nums[12], nums[29], nums[32], nums[46]),
        (1.0, 2.0, 2.0, 3.0)
    );
}

#[test]
fn three_instances_map_over_const_array() {
    let r = three_scene(
        r#"<Canvas>{GRID.map((p, i) => (
      <mesh position={[p.x, 0, p.z * 2]}><boxGeometry args={[1, 1, 1]} /><meshStandardMaterial color={i > 100 ? "red" : "blue"} /></mesh>
    ))}</Canvas>"#,
        "const GRID = [{ x: 0, z: 0 }, { x: 1, z: 1 }, { x: 2, z: 2 }, { x: 3, z: 3 }];",
    );
    r.t_has(&["__t.instances(", "new Float32Array(["]);
    r.t_lacks(&["GRID.map", "__t.mesh(", "dynamicInstances"]);
    let nums = float32(&r.out);
    assert_eq!((nums.len(), nums[12 + 48], nums[14 + 48]), (64, 3.0, 6.0));
}

#[test]
fn three_not_instanced_when_it_would_change_behavior() {
    let transparent = bx("").replace("roughness={0.4}", "transparent opacity={0.5}");
    for (name, scene) in [
        (
            "handler",
            format!("{}{}", bx("onClick={() => {}}"), bx("onClick={() => {}}")),
        ),
        (
            "name",
            format!("{}{}", bx(r#"name="a""#), bx(r#"name="b""#)),
        ),
        ("transparent", format!("{transparent}{transparent}")),
        (
            "reactive",
            format!(
                "{}{}",
                bx("rotation={[0, rotY(), 0]}"),
                bx("rotation={[0, rotY(), 0]}")
            ),
        ),
        (
            "named group",
            format!(r#"<group name="g">{}{}</group>"#, bx(""), bx("")),
        ),
        ("one", bx("")),
    ] {
        let r = three_scene(&format!("<Canvas>{scene}</Canvas>"), "");
        assert!(r.changed, "{name}: not compiled");
        r.t_lacks(&["__t.instances(", "dynamicInstances"]);
        assert!(r.t_count("__t.mesh(") >= 1, "{name}: {}", r.out);
    }
}

#[test]
fn three_reactive_transforms_are_direct_writes() {
    let r = three_scene(
        r#"<Canvas>
      <mesh name="m" position={[x(), 1, 0]} rotation={[0, rotY(), 0]} scale={s()}><boxGeometry /><meshBasicMaterial /></mesh>
    </Canvas>"#,
        "const x = () => 1, s = () => 2;",
    );
    r.t_has(&[
        "__t.fx(()=>{",
        "__o0.position.set(x(), 1, 0)",
        "__o0.rotation.set(0, rotY(), 0)",
        "__t.vec(__o0.scale, s())",
        "__t.mesh(__t.root, __g0, __m0, null",
    ]);
    assert!(matrices(&r.out).is_empty(), "{}", r.out);
}

#[test]
fn three_reactive_instance_matrices() {
    let r = three_scene(
        r#"<Canvas>
      <group position={[0, 2, 0]}>{RING.map((a) => (
        <mesh position={[Math.cos(a) * 2, 0, Math.sin(a) * 2]} rotation={[0, rotY() + a, 0]}>
          <boxGeometry args={[0.3, 0.3, 0.3]} /><meshStandardMaterial color="purple" />
        </mesh>
      ))}</group>
    </Canvas>"#,
        "const RING = [0, 1, 2, 3];",
    );
    r.t_has(&[
        "__t.dynamicInstances(__t.root, __g0, __m0, 4, [",
        "RING.forEach((a, __i)=>",
        "__w0.setv(__i, Math.cos(a) * 2, 0, Math.sin(a) * 2, 0, rotY() + a, 0, 1, 1, 1)",
    ]);
    r.t_lacks(&["RING.map", "<mesh", "__t.group("]);
    let ms = matrices(&r.out);
    assert!(ms.len() == 1 && (ms[0][13] - 2.0).abs() < 1e-9, "{ms:?}");
}

#[test]
fn three_reactive_instance_with_scalar_scale() {
    let r = three_scene(
        "<Canvas>{RING.map((a) => (\n        <mesh position={[a, 0, 0]} scale={0.5 + wave()}><boxGeometry /><meshBasicMaterial /></mesh>\n      ))}</Canvas>",
        "const RING = [0, 1];\nconst wave = () => 0;",
    );
    r.t_has(&["__w0.set(__i, [a, 0, 0], undefined, 0.5 + wave())"]);
}

#[test]
fn three_events_keep_meshes_individual() {
    let r = three_scene(
        &format!(
            "<Canvas>{}{}</Canvas>",
            bx("position={[1, 0, 0]} onClick={() => setRotY(1)} onPointerOver={over}"),
            bx("position={[2, 0, 0]}")
        ),
        "const over = () => {};",
    );
    r.t_has(&["{onClick:()=>setRotY(1),onPointerOver:over}"]);
    r.t_lacks(&["__t.instances("]);
    assert_eq!(r.t_count("__t.mesh("), 2);
}

#[test]
fn three_ineligible_stays_jsx() {
    let pre = "const obj = {}, geo = {}, mat = {}, tex = {}, RING = [1, 2], items = () => [1], show = () => true, c = () => 'red', w = () => 1, go = () => {};\nconst Thing = () => null;";
    for (name, scene) in [
        ("ref", bx("ref={ref}")),
        ("spread props", bx("{...props}")),
        ("unknown element", "<Thing />".into()),
        ("drei component", "<OrbitControls />".into()),
        ("component child", "<group><Thing /></group>".into()),
        ("attach", r#"<mesh><boxGeometry attach="geometry" /><meshStandardMaterial /></mesh>"#.into()),
        ("primitive", "<primitive object={obj} />".into()),
        ("dispose null", "<mesh><boxGeometry /><meshStandardMaterial dispose={null} /></mesh>".into()),
        ("reactive args", "<mesh><boxGeometry args={[w(), 1, 1]} /><meshStandardMaterial /></mesh>".into()),
        ("reactive color", "<mesh><boxGeometry /><meshStandardMaterial color={c()} /></mesh>".into()),
        ("texture map", "<mesh><boxGeometry /><meshStandardMaterial map={tex} /></mesh>".into()),
        ("extra child", "<mesh><boxGeometry /><meshStandardMaterial /><pointLight /></mesh>".into()),
        ("two geometries", "<mesh><boxGeometry /><sphereGeometry /><meshStandardMaterial /></mesh>".into()),
        ("no material", "<mesh><boxGeometry /></mesh>".into()),
        ("unknown prop", bx("userData={{ a: 1 }}")),
        ("pierced prop", bx("position-x={1}")),
        ("object prop", "<mesh geometry={geo} material={mat} />".into()),
        ("light", "<ambientLight intensity={1} />".into()),
        ("number position", bx("position={1}")),
        ("signal list", format!("{{items().map((i) => {})}}", bx(""))),
        ("conditional", format!("{{show() && {}}}", bx(""))),
        ("text", "text".into()),
        ("reactive in list", "{RING.map((a) => <mesh position={[a, 0, 0]} onClick={() => go(a)}><boxGeometry /><meshStandardMaterial /></mesh>)}".into()),
    ] {
        krate_diag::errln!("case {name}");
        three_scene(&format!("<Canvas>{scene}</Canvas>"), pre).untouched();
    }
}

#[test]
fn three_compiles_only_the_eligible_part() {
    let r = three_scene(
        &format!(
            "<Canvas>\n      <ambientLight intensity={{1}} />\n      {}\n      {}\n      <Thing />\n      <group name=\"holder\" ref={{ref}}>{}</group>\n    </Canvas>",
            bx(r#"name="plain""#),
            bx(r#"name="byref" ref={ref}"#),
            bx(r#"name="inner""#)
        ),
        "const Thing = () => null;",
    );
    r.compiled();
    r.t_has(&[
        "<ambientLight",
        "<Thing",
        "ref={ref}",
        "name=\"byref\"",
        "name=\"holder\"",
        "{name:'plain'",
        "{name:'inner'",
    ]);
    assert_eq!(r.t_count("<K3CompiledScene"), 2);
    assert_eq!(r.t_count("top"), 1, "{}", r.out);
}

#[test]
fn three_group_with_handler_stays_jsx_but_its_children_compile() {
    let r = three_scene(
        &format!(
            "<Canvas><group onClick={{() => {{}}}}>{}</group></Canvas>",
            bx(r#"name="kid""#)
        ),
        "",
    );
    r.t_has(&["<group onClick", "<K3CompiledScene build"]);
    r.t_lacks(&["top"]);
}

#[test]
fn three_compile_prop() {
    let scene = |attr: &str| format!("<Canvas {attr}>{}</Canvas>", bx(""));
    three_scene(&scene("compile={false}"), "").untouched();
    three_scene(&scene("compile={flag()}"), "const flag = () => false;").untouched();
    three_scene(&scene("compile={OFF}"), "const OFF = false;").untouched();
    for attr in ["", "compile", "compile={true}"] {
        assert!(
            three_scene(&scene(attr), "").changed,
            "Canvas {attr:?} was not compiled"
        );
    }
}

#[test]
fn three_only_krate_three_canvas() {
    let other = format!(
        "import {{ Canvas }} from \"@react-three/fiber\";\nexport default function P() {{ return <Canvas>{}</Canvas>; }}",
        bx("")
    );
    assert!(!three_raw(&other).changed);
    let ns = format!(
        "import * as K from \"@krate/three\";\nexport default function P() {{ return <K.Canvas>{}</K.Canvas>; }}",
        bx("")
    );
    assert!(three_raw(&ns).changed);
}

#[test]
fn three_import_and_mixed_siblings() {
    let r = three_scene(&format!("<Canvas>{}</Canvas>", bx("")), "");
    r.t_has(&[
        r#"import { CompiledScene as K3CompiledScene } from "@krate/three/engine/compiled""#,
    ]);
    three_scene("<Canvas><Thing /></Canvas>", "const Thing = () => null;").untouched();

    let r = three_scene(
        &format!(
            "<Canvas>{}<ambientLight />{}</Canvas>",
            bx("position={[1, 0, 0]}"),
            bx("position={[2, 0, 0]}")
        ),
        "",
    );
    assert_eq!(r.t_count("<K3CompiledScene"), 1);
    r.t_has(&["__t.instances(", "<ambientLight"]);
}

#[test]
fn both_passes_on_one_module() {
    let src = "import { Canvas as C3 } from \"@krate/3d\";\nimport { Canvas as T } from \"@krate/three\";\nexport const A = () => <C3><mesh><boxGeometry /><meshBasicMaterial /></mesh></C3>;\nexport const B = () => <T><mesh><boxGeometry /><meshBasicMaterial /></mesh></T>;\n";
    let (code, diags) = rewrite("page.tsx", src, &FakeEnv::default());
    let code = code.expect("compiled");
    assert!(diags.is_empty(), "{diags:?}");
    assert!(
        code.contains("K3dCanvas") && code.contains("K3CompiledScene"),
        "{code}"
    );
    assert_eq!(code.lines().count(), src.lines().count());
}
