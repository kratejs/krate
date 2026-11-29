// Building and writing styles and SVG attributes from motion values:
// individual transforms are combined in a fixed order, numbers get their
// default unit, CSS variables are set with setProperty. Ported from
// framer-motion and motion-dom (MIT, Copyright (c) 2018 Framer B.V.), see
// NOTICE.

import { getDefaultValueType, getValueAsType, numberValueTypes, px } from './values.js';

export const transformPropOrder = [
  'transformPerspective',
  'x',
  'y',
  'z',
  'translateX',
  'translateY',
  'translateZ',
  'scale',
  'scaleX',
  'scaleY',
  'rotate',
  'rotateX',
  'rotateY',
  'rotateZ',
  'skew',
  'skewX',
  'skewY',
];
export const transformProps: Set<string> = new Set(transformPropOrder);
export const positionalKeys: Set<string> = new Set(['width', 'height', 'top', 'left', 'right', 'bottom', ...transformPropOrder]);

export const isCSSVar = (name: string): boolean => name.startsWith('--');

export const camelToDash = (s: string): string => s.replace(/([a-z])([A-Z])/gu, '$1-$2').toLowerCase();

export interface RenderState {
  style: Record<string, any>;
  transform: Record<string, any>;
  transformOrigin: Record<string, any>;
  vars: Record<string, any>;
  attrs: Record<string, any>;
}

export const createRenderState = (): RenderState => ({ style: {}, transform: {}, transformOrigin: {}, vars: {}, attrs: {} });

export type TransformTemplate = (transform: Record<string, any>, generated: string) => string;

const translateAlias: Record<string, string> = { x: 'translateX', y: 'translateY', z: 'translateZ', transformPerspective: 'perspective' };

/** Builds a CSS transform from individual transform values, in Motion's order. */
export function buildTransform(latest: Record<string, any>, transform: Record<string, any>, template?: TransformTemplate): string {
  let out = '';
  let isDefault = true;
  for (const key of transformPropOrder) {
    const value = latest[key];
    if (value === undefined) continue;
    const valueIsDefault = typeof value === 'number' ? value === (key.startsWith('scale') ? 1 : 0) : parseFloat(value) === 0;
    if (!valueIsDefault || template) {
      const asType = getValueAsType(value, numberValueTypes[key]);
      if (!valueIsDefault) {
        isDefault = false;
        out += `${translateAlias[key] || key}(${asType}) `;
      }
      if (template) transform[key] = asType;
    }
  }
  out = out.trim();
  if (template) out = template(transform, isDefault ? '' : out);
  else if (isDefault) out = 'none';
  return out;
}

export function buildHTMLStyles(state: RenderState, latest: Record<string, any>, template?: TransformTemplate): void {
  const { style, vars, transformOrigin } = state;
  let hasTransform = false;
  let hasOrigin = false;
  for (const key in latest) {
    const value = latest[key];
    if (transformProps.has(key)) {
      hasTransform = true;
      continue;
    }
    if (isCSSVar(key)) {
      vars[key] = value;
      continue;
    }
    const asType = getValueAsType(value, numberValueTypes[key]);
    if (key.startsWith('origin')) {
      hasOrigin = true;
      transformOrigin[key] = asType;
    } else {
      style[key] = asType;
    }
  }
  if (!latest.transform) {
    if (hasTransform || template) style.transform = buildTransform(latest, state.transform, template);
    else if (style.transform) style.transform = 'none';
  }
  if (hasOrigin) {
    const { originX = '50%', originY = '50%', originZ = 0 } = transformOrigin;
    style.transformOrigin = `${originX} ${originY} ${originZ}`;
  }
}

/** Attributes always written in camel case. */
export const camelCaseAttributes: Set<string> = new Set([
  'baseFrequency',
  'diffuseConstant',
  'kernelMatrix',
  'kernelUnitLength',
  'keySplines',
  'keyTimes',
  'limitingConeAngle',
  'markerHeight',
  'markerWidth',
  'numOctaves',
  'targetX',
  'targetY',
  'surfaceScale',
  'specularConstant',
  'specularExponent',
  'stdDeviation',
  'tableValues',
  'viewBox',
  'gradientTransform',
  'pathLength',
  'startOffset',
  'textLength',
  'lengthAdjust',
]);

/** pathLength/pathSpacing/pathOffset (0-1 of the path) as stroke-dasharray/offset over a pathLength of 1. */
export function buildSVGPath(attrs: Record<string, any>, length: number, spacing = 1, offset = 0, dashCase = true): void {
  attrs.pathLength = 1;
  attrs[dashCase ? 'stroke-dashoffset' : 'strokeDashoffset'] = px.transform!(-offset);
  attrs[dashCase ? 'stroke-dasharray' : 'strokeDasharray'] = `${px.transform!(length)} ${px.transform!(spacing)}`;
}

export function buildSVGAttrs(
  state: RenderState,
  { attrX, attrY, attrScale, pathLength, pathSpacing = 1, pathOffset = 0, ...latest }: Record<string, any>,
  isSVGTag: boolean,
  template?: TransformTemplate,
  styleProp?: Record<string, any>,
): void {
  buildHTMLStyles(state, latest, template);
  if (isSVGTag) {
    if (state.style.viewBox) state.attrs.viewBox = state.style.viewBox;
    return;
  }
  state.attrs = state.style;
  state.style = {};
  const { attrs, style } = state;
  if (attrs.transform) {
    style.transform = attrs.transform;
    delete attrs.transform;
  }
  if (style.transform || attrs.transformOrigin) {
    style.transformOrigin = attrs.transformOrigin ?? '50% 50%';
    delete attrs.transformOrigin;
  }
  if (style.transform) {
    style.transformBox = styleProp?.transformBox ?? 'fill-box';
    delete attrs.transformBox;
  }
  if (attrX !== undefined) attrs.x = attrX;
  if (attrY !== undefined) attrs.y = attrY;
  if (attrScale !== undefined) attrs.scale = attrScale;
  if (pathLength !== undefined) buildSVGPath(attrs, pathLength, pathSpacing, pathOffset, false);
}

export function setStyle(el: HTMLElement | SVGElement, name: string, value: any): void {
  if (isCSSVar(name)) el.style.setProperty(name, value);
  else (el.style as any)[name] = value;
}

export function renderHTML(el: HTMLElement | SVGElement, state: RenderState): void {
  const s = el.style as any;
  for (const key in state.style) s[key] = state.style[key];
  for (const key in state.vars) s.setProperty(key, state.vars[key]);
}

export function renderSVG(el: SVGElement, state: RenderState): void {
  renderHTML(el, state);
  for (const key in state.attrs) {
    const v = state.attrs[key];
    el.setAttribute(!camelCaseAttributes.has(key) ? camelToDash(key) : key, v);
  }
}

export const lowercaseSVGElements = [
  'animate',
  'circle',
  'defs',
  'desc',
  'ellipse',
  'g',
  'image',
  'line',
  'filter',
  'marker',
  'mask',
  'metadata',
  'path',
  'pattern',
  'polygon',
  'polyline',
  'rect',
  'stop',
  'switch',
  'symbol',
  'svg',
  'text',
  'tspan',
  'use',
  'view',
];

/** Whether a tag name renders an SVG element (and gets attributes instead of styles). */
export function isSVGComponent(tag: unknown): boolean {
  if (typeof tag !== 'string' || tag.includes('-')) return false;
  return lowercaseSVGElements.indexOf(tag) > -1 || /[A-Z]/u.test(tag);
}

const radToDeg = (rad: number): number => (rad * 180) / Math.PI;
const rebaseAngle = (a: number): number => {
  a %= 360;
  return a < 0 ? a + 360 : a;
};
const rotate2d = (v: number[]): number => rebaseAngle(radToDeg(Math.atan2(v[1], v[0])));
const matrix2d: Record<string, number | ((v: number[]) => number)> = {
  x: 4,
  y: 5,
  translateX: 4,
  translateY: 5,
  scaleX: 0,
  scaleY: 3,
  scale: (v) => (Math.abs(v[0]) + Math.abs(v[3])) / 2,
  rotate: rotate2d,
  rotateZ: rotate2d,
  skewX: (v) => radToDeg(Math.atan(v[1])),
  skewY: (v) => radToDeg(Math.atan(v[2])),
  skew: (v) => (Math.abs(v[1]) + Math.abs(v[2])) / 2,
};
const scaleX3 = (v: number[]): number => Math.sqrt(v[0] * v[0] + v[1] * v[1]);
const scaleY3 = (v: number[]): number => Math.sqrt(v[4] * v[4] + v[5] * v[5]);
const matrix3d: Record<string, number | ((v: number[]) => number)> = {
  x: 12,
  y: 13,
  z: 14,
  translateX: 12,
  translateY: 13,
  translateZ: 14,
  scaleX: scaleX3,
  scaleY: scaleY3,
  scale: (v) => (scaleX3(v) + scaleY3(v)) / 2,
  rotateX: (v) => rebaseAngle(radToDeg(Math.atan2(v[6], v[5]))),
  rotateY: (v) => rebaseAngle(radToDeg(Math.atan2(-v[2], v[0]))),
  rotateZ: rotate2d,
  rotate: rotate2d,
  skewX: (v) => radToDeg(Math.atan(v[4])),
  skewY: (v) => radToDeg(Math.atan(v[1])),
  skew: (v) => (Math.abs(v[1]) + Math.abs(v[4])) / 2,
};

export const defaultTransformValue = (name: string): number => (name.includes('scale') ? 1 : 0);

/** Reads one transform value (x, scale, rotate, ...) out of a computed `matrix()`/`matrix3d()`. */
export function parseValueFromTransform(transform: string | undefined, name: string): number {
  if (!transform || transform === 'none') return defaultTransformValue(name);
  const m3 = transform.match(/^matrix3d\(([-\d.e\s,]+)\)$/u);
  const parsers = m3 ? matrix3d : matrix2d;
  const match = m3 || transform.match(/^matrix\(([-\d.e\s,]+)\)$/u);
  if (!match) return defaultTransformValue(name);
  const parser = parsers[name];
  const values = match[1].split(',').map((s) => parseFloat(s.trim()));
  if (parser === undefined) return defaultTransformValue(name);
  return typeof parser === 'function' ? parser(values) : values[parser];
}

/** The current value of `key` on an element, read from its computed style or attributes. */
export function readDOMValue(el: Element, key: string, isSVG: boolean): any {
  if (transformProps.has(key)) {
    if (isSVG) {
      const t = getDefaultValueType(key);
      return t ? t.default || 0 : 0;
    }
    return parseValueFromTransform(getComputedStyle(el).transform, key);
  }
  if (isSVG && !(key in (el as HTMLElement).style)) {
    return el.getAttribute(!camelCaseAttributes.has(key) ? camelToDash(key) : key);
  }
  const cs = getComputedStyle(el);
  const v = (isCSSVar(key) ? cs.getPropertyValue(key) : (cs as any)[key]) || 0;
  return typeof v === 'string' ? v.trim() : v;
}
