package motionjsx

// helperSource is added to every module that renders motion elements. The
// build evaluates these functions to render an element's initial state into
// its static HTML (they use only what compile-time evaluation runs: loops
// over Object.keys, typeof, string building), and the hydration script runs
// them once, untracked, to write the same style. They mirror
// makeLatestValues, buildHTMLStyles and buildSVGAttrs of
// packages/motion/src/engine.
const helperSource = `
function __kmTarget(initial, animate, variants, custom, inherited, inheritedAnimate, presenceInitial, inherit) {
  let init = initial;
  let anim = animate;
  const labelled = typeof initial === "string" || Array.isArray(initial) || typeof animate === "string" || Array.isArray(animate);
  if (variants && !labelled && inherit !== false) {
    if (init === undefined) init = inherited;
    if (anim === undefined) anim = inheritedAnimate;
  }
  const blocked = presenceInitial === false || init === false;
  const source = blocked ? anim : init;
  const out = {};
  if (!source || typeof source === "boolean") return out;
  const list = Array.isArray(source) ? source : [source];
  for (const entry of list) {
    let def = entry;
    if (typeof def === "function") def = def(custom, {}, {});
    if (typeof def === "string") def = variants ? variants[def] : undefined;
    if (typeof def === "function") def = def(custom, {}, {});
    if (!def || typeof def !== "object") continue;
    for (const key of Object.keys(def)) {
      if (key === "transition" || key === "transitionEnd") continue;
      let v = def[key];
      if (Array.isArray(v)) v = v[blocked ? v.length - 1 : 0];
      if (v !== null && v !== undefined) out[key] = v;
    }
    const end = def.transitionEnd;
    if (end && typeof end === "object") {
      for (const key of Object.keys(end)) out[key] = end[key];
    }
  }
  return out;
}

function __kmUnit(key, v) {
  if (typeof v !== "number") return v;
  if (key === "rotate" || key === "rotateX" || key === "rotateY" || key === "rotateZ" || key === "skew" || key === "skewX" || key === "skewY") return v + "deg";
  if (key === "scale" || key === "scaleX" || key === "scaleY" || key === "scaleZ" || key === "opacity" || key === "zIndex" || key === "fillOpacity" || key === "strokeOpacity" || key === "numOctaves") return v;
  if (key === "originX" || key === "originY") return v * 100 + "%";
  const px = ["x", "y", "z", "translateX", "translateY", "translateZ", "perspective", "transformPerspective", "distance", "originZ", "width", "maxWidth", "height", "maxHeight", "top", "right", "bottom", "left", "padding", "paddingTop", "paddingRight", "paddingBottom", "paddingLeft", "margin", "marginTop", "marginRight", "marginBottom", "marginLeft", "borderWidth", "borderTopWidth", "borderRightWidth", "borderBottomWidth", "borderLeftWidth", "borderRadius", "radius", "borderTopLeftRadius", "borderTopRightRadius", "borderBottomRightRadius", "borderBottomLeftRadius", "backgroundPositionX", "backgroundPositionY"];
  for (const name of px) {
    if (name === key) return v + "px";
  }
  return v;
}

function __kmTransform(latest) {
  const order = ["transformPerspective", "x", "y", "z", "translateX", "translateY", "translateZ", "scale", "scaleX", "scaleY", "rotate", "rotateX", "rotateY", "rotateZ", "skew", "skewX", "skewY"];
  let out = "";
  let any = false;
  for (const key of order) {
    const v = latest[key];
    if (v === undefined) continue;
    any = true;
    const isDefault = typeof v === "number" ? v === (key === "scale" || key === "scaleX" || key === "scaleY" ? 1 : 0) : parseFloat(v) === 0;
    if (isDefault) continue;
    let name = key;
    if (key === "x") name = "translateX";
    if (key === "y") name = "translateY";
    if (key === "z") name = "translateZ";
    if (key === "transformPerspective") name = "perspective";
    out = out + (out ? " " : "") + name + "(" + __kmUnit(key, v) + ")";
  }
  if (!any) return undefined;
  return out ? out : "none";
}

function __kmIsTransform(key) {
  const keys = ["transformPerspective", "x", "y", "z", "translateX", "translateY", "translateZ", "scale", "scaleX", "scaleY", "rotate", "rotateX", "rotateY", "rotateZ", "skew", "skewX", "skewY"];
  for (const k of keys) {
    if (k === key) return true;
  }
  return false;
}

function __kmStyle(style, latest, svg) {
  const out = {};
  if (typeof style === "string") {
    for (const part of style.split(";")) {
      const i = part.indexOf(":");
      if (i > 0) out[part.slice(0, i).trim()] = part.slice(i + 1).trim();
    }
  } else if (style && typeof style === "object") {
    for (const key of Object.keys(style)) {
      const v = style[key];
      if (v !== null && typeof v === "object") continue;
      out[key] = v;
    }
  }
  const values = {};
  for (const key of Object.keys(out)) {
    if (__kmIsTransform(key) || key === "originX" || key === "originY" || key === "originZ") {
      values[key] = out[key];
      out[key] = undefined;
    }
  }
  for (const key of Object.keys(latest)) values[key] = latest[key];
  let hasOrigin = false;
  for (const key of Object.keys(values)) {
    if (__kmIsTransform(key)) continue;
    if (key === "originX" || key === "originY" || key === "originZ") {
      hasOrigin = true;
      continue;
    }
    if (svg) continue;
    if (key === "pathLength" || key === "pathOffset" || key === "pathSpacing" || key === "attrX" || key === "attrY" || key === "attrScale") continue;
    out[key] = __kmUnit(key, values[key]);
  }
  const t = values.transform === undefined ? __kmTransform(values) : values.transform;
  if (t !== undefined) out.transform = t;
  if (hasOrigin) {
    const ox = values.originX === undefined ? "50%" : __kmUnit("originX", values.originX);
    const oy = values.originY === undefined ? "50%" : __kmUnit("originY", values.originY);
    const oz = values.originZ === undefined ? 0 : __kmUnit("originZ", values.originZ);
    out.transformOrigin = ox + " " + oy + " " + oz;
  }
  if (svg && t !== undefined && t !== "none") {
    if (!hasOrigin) out.transformOrigin = "50% 50%";
    if (out.transformBox === undefined) out.transformBox = "fill-box";
  }
  return out;
}

function __kmAttrs(latest, svgTag) {
  const out = {};
  for (const key of Object.keys(latest)) {
    if (__kmIsTransform(key) || key === "originX" || key === "originY" || key === "originZ") continue;
    if (key === "pathLength" || key === "pathOffset" || key === "pathSpacing") continue;
    if (svgTag && key !== "viewBox") continue;
    let name = key;
    if (key === "attrX") name = "x";
    if (key === "attrY") name = "y";
    if (key === "attrScale") name = "scale";
    out[name] = latest[key];
  }
  if (!svgTag && latest.pathLength !== undefined) {
    const spacing = latest.pathSpacing === undefined ? 1 : latest.pathSpacing;
    const offset = latest.pathOffset === undefined ? 0 : latest.pathOffset;
    out.pathLength = 1;
    out.strokeDashoffset = -offset + "px";
    out.strokeDasharray = latest.pathLength + "px " + spacing + "px";
  }
  return out;
}

function __kmDom(props) {
  const out = {};
  if (!props || typeof props !== "object") return out;
  const motionKeys = ["animate", "exit", "variants", "initial", "style", "values", "transition", "transformTemplate", "custom", "inherit", "onBeforeLayoutMeasure", "onAnimationStart", "onAnimationComplete", "onUpdate", "onDragStart", "onDrag", "onDragEnd", "onMeasureDragConstraints", "onDirectionLock", "onDragTransitionEnd", "onHoverStart", "onHoverEnd", "onViewportEnter", "onViewportLeave", "globalTapTarget", "ignoreStrict", "viewport"];
  for (const key of Object.keys(props)) {
    if (key === "children" || key === "ref") continue;
    let skip = key.startsWith("while") || key.startsWith("layout") || key.startsWith("onTap") || key.startsWith("onPan") || key.startsWith("onLayout") || (key.startsWith("drag") && key !== "draggable");
    for (const name of motionKeys) {
      if (name === key) skip = true;
    }
    if (!skip) out[key] = props[key];
  }
  return out;
}
`
