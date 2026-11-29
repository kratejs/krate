// Value types (numbers, units, colors, complex strings), mixers and
// interpolation. Ported from motion-dom (MIT, Copyright (c) 2018 Framer
// B.V.), see NOTICE.

import { clamp, MotionGlobalConfig, mixNumber, noop, pipe, progress, warnOnce, type Easing } from './utils.js';

export interface ValueType {
  test: (v: any) => boolean;
  parse: (v: any) => any;
  transform?: (v: any) => any;
  createTransformer?: (template: string) => (v: any) => string;
  default?: any;
  getAnimatableNone?: (v: any) => any;
}

export interface RGBA {
  red: number;
  green: number;
  blue: number;
  alpha: number;
}

export interface HSLA {
  hue: number;
  saturation: number;
  lightness: number;
  alpha: number;
}

export const floatRegex = /-?(?:\d+(?:\.\d+)?|\.\d+)/gu;
export const colorRegex = /(?:#[\da-f]{3,8}|(?:rgb|hsl)a?\((?:-?[\d.]+%?[,\s]+){2}-?[\d.]+%?\s*(?:[,/]\s*)?(?:\b\d+(?:\.\d+)?|\.\d+)?%?\))/giu;
const singleColorRegex = /^(?:#[\da-f]{3,8}|(?:rgb|hsl)a?\((?:-?[\d.]+%?[,\s]+){2}-?[\d.]+%?\s*(?:[,/]\s*)?(?:\b\d+(?:\.\d+)?|\.\d+)?%?\))$/iu;

/** Rounds to five decimals to avoid exponents in CSS. */
export const sanitize = (v: number): number => Math.round(v * 100000) / 100000;

export const number: ValueType = { test: (v) => typeof v === 'number', parse: parseFloat, transform: (v) => v };
export const alpha: ValueType = { ...number, transform: (v) => clamp(0, 1, v) };
export const scale: ValueType = { ...number, default: 1 };
export const int: ValueType = { ...number, transform: Math.round };

const createUnitType = (unit: string): ValueType => ({
  test: (v) => typeof v === 'string' && v.endsWith(unit) && v.split(' ').length === 1,
  parse: parseFloat,
  transform: (v) => `${v}${unit}`,
});
export const degrees: ValueType = /*@__PURE__*/ createUnitType('deg');
export const percent: ValueType = /*@__PURE__*/ createUnitType('%');
export const px: ValueType = /*@__PURE__*/ createUnitType('px');
export const vh: ValueType = /*@__PURE__*/ createUnitType('vh');
export const vw: ValueType = /*@__PURE__*/ createUnitType('vw');
export const progressPercentage: ValueType = {
  ...percent,
  parse: (v) => percent.parse(v) / 100,
  transform: (v) => percent.transform!(v * 100),
};
export const auto: ValueType = { test: (v) => v === 'auto', parse: (v) => v };

const isColorString =
  (type: string, testProp?: string) =>
  (v: any): boolean =>
    Boolean((typeof v === 'string' && singleColorRegex.test(v) && v.startsWith(type)) || (testProp && v != null && Object.prototype.hasOwnProperty.call(v, testProp)));

const splitColor =
  (a: string, b: string, c: string) =>
  (v: any): any => {
    if (typeof v !== 'string') return v;
    const [x, y, z, al] = v.match(floatRegex) as string[];
    return { [a]: parseFloat(x), [b]: parseFloat(y), [c]: parseFloat(z), alpha: al !== undefined ? parseFloat(al) : 1 };
  };

const rgbUnit = (v: number): number => Math.round(clamp(0, 255, v));

export const rgba: ValueType = {
  test: isColorString('rgb', 'red'),
  parse: splitColor('red', 'green', 'blue'),
  transform: ({ red, green, blue, alpha: a = 1 }: RGBA) =>
    'rgba(' + rgbUnit(red) + ', ' + rgbUnit(green) + ', ' + rgbUnit(blue) + ', ' + sanitize(clamp(0, 1, a)) + ')',
};

function parseHex(v: string): RGBA {
  let r = '';
  let g = '';
  let b = '';
  let a = '';
  if (v.length > 5) {
    r = v.substring(1, 3);
    g = v.substring(3, 5);
    b = v.substring(5, 7);
    a = v.substring(7, 9);
  } else {
    r = v.substring(1, 2);
    g = v.substring(2, 3);
    b = v.substring(3, 4);
    a = v.substring(4, 5);
    r += r;
    g += g;
    b += b;
    a += a;
  }
  return { red: parseInt(r, 16), green: parseInt(g, 16), blue: parseInt(b, 16), alpha: a ? parseInt(a, 16) / 255 : 1 };
}

export const hex: ValueType = { test: isColorString('#'), parse: parseHex, transform: rgba.transform };

export const hsla: ValueType = {
  test: isColorString('hsl', 'hue'),
  parse: splitColor('hue', 'saturation', 'lightness'),
  transform: ({ hue, saturation, lightness, alpha: a = 1 }: HSLA) =>
    'hsla(' + Math.round(hue) + ', ' + percent.transform!(sanitize(saturation)) + ', ' + percent.transform!(sanitize(lightness)) + ', ' + sanitize(clamp(0, 1, a)) + ')',
};

export const color: ValueType = {
  test: (v) => rgba.test(v) || hex.test(v) || hsla.test(v),
  parse: (v) => (rgba.test(v) ? rgba.parse(v) : hsla.test(v) ? hsla.parse(v) : hex.parse(v)),
  transform: (v) => (typeof v === 'string' ? v : Object.prototype.hasOwnProperty.call(v, 'red') ? rgba.transform!(v) : hsla.transform!(v)),
  getAnimatableNone: (v) => {
    const parsed = color.parse(v);
    parsed.alpha = 0;
    return color.transform!(parsed);
  },
};

function hueToRgb(p: number, q: number, t: number): number {
  if (t < 0) t += 1;
  if (t > 1) t -= 1;
  if (t < 1 / 6) return p + (q - p) * 6 * t;
  if (t < 1 / 2) return q;
  if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
  return p;
}

export function hslaToRgba({ hue, saturation, lightness, alpha: a }: HSLA): RGBA {
  hue /= 360;
  saturation /= 100;
  lightness /= 100;
  let red = 0;
  let green = 0;
  let blue = 0;
  if (!saturation) {
    red = green = blue = lightness;
  } else {
    const q = lightness < 0.5 ? lightness * (1 + saturation) : lightness + saturation - lightness * saturation;
    const p = 2 * lightness - q;
    red = hueToRgb(p, q, hue + 1 / 3);
    green = hueToRgb(p, q, hue);
    blue = hueToRgb(p, q, hue - 1 / 3);
  }
  return { red: Math.round(red * 255), green: Math.round(green * 255), blue: Math.round(blue * 255), alpha: a };
}

const NUMBER = 'number';
const COLOR = 'color';
const VAR = 'var';
const SPLIT = '$' + '{}';
const complexRegex =
  /var\s*\(\s*--(?:[\w-]+\s*|[\w-]+\s*,(?:\s*[^)(\s]|\s*\((?:[^)(]|\([^)(]*\))*\))+\s*)\)|#[\da-f]{3,8}|(?:rgb|hsl)a?\((?:-?[\d.]+%?[,\s]+){2}-?[\d.]+%?\s*(?:[,/]\s*)?(?:\b\d+(?:\.\d+)?|\.\d+)?%?\)|-?(?:\d+(?:\.\d+)?|\.\d+)/giu;

export interface ComplexInfo {
  values: any[];
  split: string[];
  indexes: { color: number[]; number: number[]; var: number[] };
  types: string[];
}

export function analyseComplexValue(value: string | number): ComplexInfo {
  const original = value.toString();
  const values: any[] = [];
  const indexes = { color: [] as number[], number: [] as number[], var: [] as number[] };
  const types: string[] = [];
  let i = 0;
  const tokenised = original.replace(complexRegex, (parsed) => {
    if (color.test(parsed)) {
      indexes.color.push(i);
      types.push(COLOR);
      values.push(color.parse(parsed));
    } else if (parsed.startsWith('var(')) {
      indexes.var.push(i);
      types.push(VAR);
      values.push(parsed);
    } else {
      indexes.number.push(i);
      types.push(NUMBER);
      values.push(parseFloat(parsed));
    }
    ++i;
    return SPLIT;
  });
  return { values, split: tokenised.split(SPLIT), indexes, types };
}

function createTransformer(source: string): (v: any[]) => string {
  const { split, types } = analyseComplexValue(source);
  const n = split.length;
  return (v) => {
    let out = '';
    for (let i = 0; i < n; i++) {
      out += split[i];
      if (v[i] !== undefined) {
        const type = types[i];
        if (type === NUMBER) out += sanitize(v[i]);
        else if (type === COLOR) out += color.transform!(v[i]);
        else out += v[i];
      }
    }
    return out;
  };
}

const convertNumbersToZero = (v: any): any => (typeof v === 'number' ? 0 : color.test(v) ? color.getAnimatableNone!(v) : v);

export const complex: ValueType = {
  test: (v) => isNaN(v) && typeof v === 'string' && (v.match(floatRegex)?.length || 0) + (v.match(colorRegex)?.length || 0) > 0,
  parse: (v) => analyseComplexValue(v).values,
  createTransformer,
  getAnimatableNone: (v) => createTransformer(v)(analyseComplexValue(v).values.map(convertNumbersToZero)),
};

const maxDefaults = new Set(['brightness', 'contrast', 'saturate', 'opacity']);
function applyDefaultFilter(v: string): string {
  const [name, value] = v.slice(0, -1).split('(');
  if (name === 'drop-shadow') return v;
  const [num] = value.match(floatRegex) || [];
  if (!num) return v;
  const unit = value.replace(num, '');
  let dflt = maxDefaults.has(name) ? 1 : 0;
  if (num !== value) dflt *= 100;
  return name + '(' + dflt + unit + ')';
}
const functionRegex = /\b([a-z-]*)\(.*?\)/gu;

export const filter: ValueType = {
  ...complex,
  getAnimatableNone: (v: string) => {
    const fns = v.match(functionRegex);
    return fns ? fns.map(applyDefaultFilter).join(' ') : v;
  },
};

export const transformValueTypes: Record<string, ValueType> = {
  rotate: degrees,
  rotateX: degrees,
  rotateY: degrees,
  rotateZ: degrees,
  scale,
  scaleX: scale,
  scaleY: scale,
  scaleZ: scale,
  skew: degrees,
  skewX: degrees,
  skewY: degrees,
  distance: px,
  translateX: px,
  translateY: px,
  translateZ: px,
  x: px,
  y: px,
  z: px,
  perspective: px,
  transformPerspective: px,
  opacity: alpha,
  originX: progressPercentage,
  originY: progressPercentage,
  originZ: px,
};

export const numberValueTypes: Record<string, ValueType> = {
  borderWidth: px,
  borderTopWidth: px,
  borderRightWidth: px,
  borderBottomWidth: px,
  borderLeftWidth: px,
  borderRadius: px,
  radius: px,
  borderTopLeftRadius: px,
  borderTopRightRadius: px,
  borderBottomRightRadius: px,
  borderBottomLeftRadius: px,
  width: px,
  maxWidth: px,
  height: px,
  maxHeight: px,
  top: px,
  right: px,
  bottom: px,
  left: px,
  padding: px,
  paddingTop: px,
  paddingRight: px,
  paddingBottom: px,
  paddingLeft: px,
  margin: px,
  marginTop: px,
  marginRight: px,
  marginBottom: px,
  marginLeft: px,
  backgroundPositionX: px,
  backgroundPositionY: px,
  ...transformValueTypes,
  zIndex: int,
  fillOpacity: alpha,
  strokeOpacity: alpha,
  numOctaves: int,
};

export const defaultValueTypes: Record<string, ValueType> = {
  ...numberValueTypes,
  color,
  backgroundColor: color,
  outlineColor: color,
  fill: color,
  stroke: color,
  borderColor: color,
  borderTopColor: color,
  borderRightColor: color,
  borderBottomColor: color,
  borderLeftColor: color,
  filter,
  WebkitFilter: filter,
};

export const getDefaultValueType = (key: string): ValueType | undefined => defaultValueTypes[key];

const testValueType = (v: any) => (type: ValueType) => type.test(v);
export const dimensionValueTypes: ValueType[] = [number, px, percent, degrees, vw, vh, auto];
export const findDimensionValueType = (v: any): ValueType | undefined => dimensionValueTypes.find(testValueType(v));
const valueTypes: ValueType[] = [...dimensionValueTypes, color, complex];
export const findValueType = (v: any): ValueType | undefined => valueTypes.find(testValueType(v));

/** Returns `value` as the type's CSS string (a number gets its unit). */
export const getValueAsType = (value: any, type?: ValueType): any => (type && type.transform && typeof value === 'number' ? type.transform(value) : value);

/** A zero-ish version of a value ("none" to animate from). */
export function getAnimatableNone(key: string, value: any): any {
  let t = getDefaultValueType(key);
  if (t !== filter) t = complex;
  return t.getAnimatableNone ? t.getAnimatableNone(value) : undefined;
}

const isCSSVariableToken = (v: unknown): boolean => typeof v === 'string' && v.trim().startsWith('var(--');

export type Mixer<T = any> = (p: number) => T;

export function mixImmediate<T>(a: T, b: T): Mixer<T> {
  return (p) => (p > 0 ? b : a);
}

const invisibleValues = new Set(['none', 'hidden']);

function mixVisibility(origin: string, target: string): Mixer<string> {
  if (invisibleValues.has(origin)) return (p) => (p <= 0 ? origin : target);
  return (p) => (p >= 1 ? target : origin);
}

const mixLinearColor = (from: number, to: number, v: number): number => {
  const fromExpo = from * from;
  const expo = v * (to * to - fromExpo) + fromExpo;
  return expo < 0 ? 0 : Math.sqrt(expo);
};

function asRGBA(c: any): RGBA | false {
  const type = [hex, rgba, hsla].find((t) => t.test(c));
  warnOnce(Boolean(type), `'${c}' is not an animatable color. Use the equivalent color code instead.`);
  if (!type) return false;
  let model = type.parse(c);
  if (type === hsla) model = hslaToRgba(model);
  return model;
}

/** Mixes two colors in linear RGB space. */
export function mixColor(from: any, to: any): Mixer<string> {
  const a = asRGBA(from);
  const b = asRGBA(to);
  if (!a || !b) return mixImmediate(from, to);
  const blended = { ...a };
  return (v) => {
    blended.red = mixLinearColor(a.red, b.red, v);
    blended.green = mixLinearColor(a.green, b.green, v);
    blended.blue = mixLinearColor(a.blue, b.blue, v);
    blended.alpha = mixNumber(a.alpha, b.alpha, v);
    return rgba.transform!(blended);
  };
}

function numberMixer(a: number, b: number): Mixer<number> {
  return (p) => mixNumber(a, b, p);
}

export function getMixer(a: any): (a: any, b: any) => Mixer {
  if (typeof a === 'number') return numberMixer;
  if (typeof a === 'string') return isCSSVariableToken(a) ? mixImmediate : color.test(a) ? mixColor : mixComplex;
  if (Array.isArray(a)) return mixArray;
  if (typeof a === 'object') return color.test(a) ? mixColor : mixObject;
  return mixImmediate;
}

export function mixArray(a: any[], b: any[]): Mixer<any[]> {
  const out = [...a];
  const n = out.length;
  const blend = a.map((v, i) => getMixer(v)(v, b[i]));
  return (p) => {
    for (let i = 0; i < n; i++) out[i] = blend[i](p);
    return out;
  };
}

export function mixObject(a: Record<string, any>, b: Record<string, any>): Mixer<Record<string, any>> {
  const out = { ...a, ...b };
  const blend: Record<string, Mixer> = {};
  for (const key in out) {
    if (a[key] !== undefined && b[key] !== undefined) blend[key] = getMixer(a[key])(a[key], b[key]);
  }
  return (v) => {
    for (const key in blend) out[key] = blend[key](v);
    return out;
  };
}

function matchOrder(origin: ComplexInfo, target: ComplexInfo): any[] {
  const ordered: any[] = [];
  const pointers: Record<string, number> = { color: 0, var: 0, number: 0 };
  for (let i = 0; i < target.values.length; i++) {
    const type = target.types[i] as 'color' | 'var' | 'number';
    const idx = origin.indexes[type][pointers[type]];
    ordered[i] = origin.values[idx] ?? 0;
    pointers[type]++;
  }
  return ordered;
}

/** Mixes two strings that hold the same sequence of numbers and colors (shadows, gradients, filters). */
export function mixComplex(origin: string, target: string): Mixer<string> {
  const template = createTransformer(target);
  const o = analyseComplexValue(origin);
  const t = analyseComplexValue(target);
  const ok = o.indexes.var.length === t.indexes.var.length && o.indexes.color.length === t.indexes.color.length && o.indexes.number.length >= t.indexes.number.length;
  if (ok) {
    if ((invisibleValues.has(origin) && !t.values.length) || (invisibleValues.has(target) && !o.values.length)) return mixVisibility(origin, target);
    return pipe(mixArray(matchOrder(o, t), t.values), template);
  }
  warnOnce(false, `Complex values '${origin}' and '${target}' too different to mix. Falling back to instant transition.`);
  return mixImmediate(origin, target);
}

/** `mix(from, to, p)` for numbers, or `mix(from, to)` returning a mixer for any animatable value. */
export function mix<T>(from: T, to: T): Mixer<T>;
export function mix(from: number, to: number, p: number): number;
export function mix(from: any, to: any, p?: number): any {
  if (typeof from === 'number' && typeof to === 'number' && typeof p === 'number') return mixNumber(from, to, p);
  return getMixer(from)(from, to);
}

export interface InterpolateOptions<T> {
  clamp?: boolean;
  ease?: Easing | Easing[];
  mixer?: (from: T, to: T) => Mixer<T>;
}

function createMixers(output: any[], ease?: Easing | Easing[], custom?: (a: any, b: any) => Mixer): Mixer[] {
  const mixers: Mixer[] = [];
  const factory = custom || MotionGlobalConfig.mix || mix;
  for (let i = 0; i < output.length - 1; i++) {
    let m = factory(output[i], output[i + 1]) as Mixer;
    if (ease) {
      const e = Array.isArray(ease) ? ease[i] || noop : ease;
      m = pipe(e, m);
    }
    mixers.push(m);
  }
  return mixers;
}

/** Maps a numeric input range to an output range of numbers, colors or complex strings. */
export function interpolate<T>(input: number[], output: T[], { clamp: isClamp = true, ease, mixer }: InterpolateOptions<T> = {}): (v: number) => T {
  const n = input.length;
  if (n !== output.length) throw new Error('@krate/motion: both input and output ranges must be the same length');
  if (n === 1) return () => output[0];
  if (n === 2 && output[0] === output[1]) return () => output[1];
  const zeroDelta = input[0] === input[1];
  if (input[0] > input[n - 1]) {
    input = [...input].reverse();
    output = [...output].reverse();
  }
  const mixers = createMixers(output, ease, mixer as any);
  const numMixers = mixers.length;
  const interpolator = (v: number): T => {
    if (zeroDelta && v < input[0]) return output[0];
    let i = 0;
    if (numMixers > 1) {
      for (; i < input.length - 2; i++) if (v < input[i + 1]) break;
    }
    return mixers[i](progress(input[i], input[i + 1], v));
  };
  return isClamp ? (v) => interpolator(clamp(input[0], input[n - 1], v)) : interpolator;
}

/**
 * `transform(value, input, output, options)` maps one value; `transform(input,
 * output, options)` returns the mapping function.
 */
export function transform<T>(input: number[], output: T[], options?: InterpolateOptions<T>): (v: number) => T;
export function transform<T>(value: number, input: number[], output: T[], options?: InterpolateOptions<T>): T;
export function transform(...args: any[]): any {
  const immediate = !Array.isArray(args[0]);
  const off = immediate ? 0 : -1;
  const fn = interpolate(args[1 + off], args[2 + off], args[3 + off]);
  return immediate ? fn(args[0]) : fn;
}
