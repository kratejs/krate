import { describe, expect, it } from 'vitest';
import ts from 'typescript';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

// Type-level tests for @krate/runtime/react-types: an app that keeps
// React-typed code must type-check in both JSX modes once the bridge is
// imported, and a plain Krate app (no React types) must be unaffected.

const root = resolve(__dirname, '..').replace(/\\/g, '/');
const jsxTypes = resolve(__dirname, 'jsx-types.ts');
const bridge = `${root}/types/react-types.d.ts`;
const stubDir = resolve(root, 'test-fixtures/react-stub');
// Optionally run against the real @types/react: KRATE_REACT_TYPES=/path/to/node_modules
const realTypes = process.env.KRATE_REACT_TYPES;
const virtual = `${root}/__react_fixture__.tsx`;

type Mode = 'react-jsx' | 'preserve';

function check(source: string, opts: { mode: Mode; react: boolean; bridge: boolean; real?: boolean }): string[] {
  const react = opts.react;
  const typeRoots = react ? [opts.real ? resolve(realTypes!, '@types') : stubDir] : [];
  const options: ts.CompilerOptions = {
    strict: true,
    noEmit: true,
    skipLibCheck: true,
    jsx: opts.mode === 'react-jsx' ? ts.JsxEmit.ReactJSX : ts.JsxEmit.Preserve,
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    lib: ['lib.es2022.d.ts', 'lib.dom.d.ts'],
    types: [],
    typeRoots,
    paths: {
      ...(react && opts.real ? { react: [resolve(realTypes!, '@types/react/index.d.ts')], 'react/jsx-runtime': [resolve(realTypes!, '@types/react/jsx-runtime.d.ts')] } : {}),
      ...(react && !opts.real ? { react: [resolve(stubDir, 'react/index.d.ts')], 'react/jsx-runtime': [resolve(stubDir, 'react/jsx-runtime.d.ts')] } : {}),
      ...(opts.mode === 'preserve' ? { '@krate/runtime/jsx-runtime': [resolve(__dirname, 'jsx-runtime.ts')] } : {}),
    },
    ...(opts.mode === 'preserve' ? { jsxImportSource: '@krate/runtime' } : {}),
  };
  if (react) options.baseUrl = root;
  const host = ts.createCompilerHost(options);
  const readFile = host.readFile.bind(host);
  const fileExists = host.fileExists.bind(host);
  const getSourceFile = host.getSourceFile.bind(host);
  host.fileExists = (f) => f === virtual || fileExists(f);
  host.readFile = (f) => (f === virtual ? source : readFile(f));
  host.getSourceFile = (f, lang, onError, shouldCreate) =>
    f === virtual ? ts.createSourceFile(f, source, lang) : getSourceFile(f, lang, onError, shouldCreate);
  const files = [jsxTypes, virtual, ...(opts.bridge ? [bridge] : [])];
  const program = ts.createProgram(files, options, host);
  return ts
    .getPreEmitDiagnostics(program)
    .filter((d) => !d.file || d.file.fileName === virtual || d.file.fileName === bridge)
    .map((d) => `${d.file ? d.file.fileName.split('/').pop() : ''}: TS${d.code} ${ts.flattenDiagnosticMessageText(d.messageText, '\n')}`);
}

const reactApp = `
import type { ReactNode } from 'react';
function Card(p: { label: ReactNode; children?: ReactNode }) { return <section>{p.label}{p.children}</section>; }
export default function Home() {
  return (
    <Card label={<b>x</b>}>
      <Link href="/">home</Link>
      <div>hi</div>
      <Head><title>t</title></Head>
    </Card>
  );
}
`;

const nodeApp = `
import type { ReactNode } from 'react';
function Wrap(p: { children?: ReactNode }): ReactNode { return p.children; }
async function save(fd: FormData) { 'use server'; }
export default function Home() {
  return <Wrap><form action={save}><button formAction={save}>go</button></form></Wrap>;
}
`;

const imageApp = `
export default function Home() {
  return (
    <main>
      <Image src="/a.png" alt="a" width={32} height={32} />
      <Link href="/">home</Link>
    </main>
  );
}
`;

// React's Key can be widened by other packages (canary types add a unique
// symbol); props typed with it are spread onto intrinsic elements.
const keyApp = `
import type * as R from 'react';
declare module 'react' {
  interface DO_NOT_USE_OR_YOU_WILL_BE_FIRED_EXPERIMENTAL_KEY_TYPES { readonly optimisticKey: unique symbol }
}
export const A = (p: R.Attributes & { className?: string }) => <div {...p} />;
export const B = (p: R.Attributes & { className?: string }) => <svg {...p}><path d="M0 0" /></svg>;
`;

const popoverApp = `
export const A = () => <div popover="hint">x</div>;
`;

const plainApp = `
function Item(props: { text: string }) { return <p>{props.text}</p>; }
export default function Home() {
  return <main>{['a'].map((text) => <Item key={text} text={text} />)}<Link href="/">home</Link><Head><title>t</title></Head><div>hi</div></main>;
}
`;

// What @krate/components is made of, used from an app with React types.
const krateApp = `
import type { ReactNode } from 'react';
declare const Ctx: { Provider: (props: { value: string; children?: any }) => Node };
declare function Slot(props: { children?: unknown }): Node | null;
function Row(props: { children?: ReactNode }) { return <tr>{props.children}</tr>; }
export const A = () => <Ctx.Provider value="x"><Slot><b>x</b></Slot></Ctx.Provider>;
export const B = () => <tbody>{[1, 2].map((n) => <Row key={n}><td>{n}</td></Row>)}</tbody>;
`;

// Each case runs the TypeScript compiler.
describe('@krate/runtime/react-types', { timeout: 60_000 }, () => {
  it('ships its source declaration file', () => {
    expect(existsSync(bridge)).toBe(true);
    expect(existsSync(resolve(stubDir, 'react/index.d.ts'))).toBe(true);
  });

  const modes: Mode[] = ['react-jsx', 'preserve'];
  for (const mode of modes) {
    describe(`jsx: ${mode}`, () => {
      it('fails without the bridge (the reported bug)', () => {
        const errors = check(reactApp, { mode, react: true, bridge: false });
        expect(errors.length).toBeGreaterThan(0);
        expect(errors.join('\n')).toMatch(mode === 'react-jsx' ? /TS2786/ : /TS2322/);
      });

      it('type-checks with the bridge', () => {
        expect(check(reactApp, { mode, react: true, bridge: true })).toEqual([]);
      });
    });
  }

  for (const mode of modes) {
    it(`accepts ReactNode components and function form actions (jsx: ${mode})`, () => {
      expect(check(nodeApp, { mode, react: true, bridge: true })).toEqual([]);
    });
  }

  it('accepts components that return a Node, and key on any component (jsx: preserve)', () => {
    expect(check(krateApp, { mode: 'preserve', react: true, bridge: true })).toEqual([]);
  });

  // The global <Image> is the DOM Image constructor (its instance type carries
  // __jsxProps). The bridge's ElementType must accept it in the preserve mode
  // that `krate migrate nextjs` writes. Under react-jsx the DOM constructor has
  // no `props` member to type its attributes, so the built-in <Image> is not
  // usable there with or without the bridge.
  it('accepts the global <Image> with the bridge (jsx: preserve)', () => {
    expect(check(imageApp, { mode: 'preserve', react: true, bridge: true })).toEqual([]);
  });

  it('accepts a widened React Key spread onto intrinsic elements (jsx: preserve)', () => {
    expect(check(keyApp, { mode: 'preserve', react: true, bridge: true })).toEqual([]);
  });

  it('accepts popover="hint"', () => {
    expect(check(popoverApp, { mode: 'preserve', react: false, bridge: false })).toEqual([]);
  });

  it('still rejects wrong <Image> props with the bridge', () => {
    const bad = `export const A = () => <Image src={3} alt="a" />;`;
    expect(check(bad, { mode: 'preserve', react: true, bridge: true }).length).toBeGreaterThan(0);
  });

  it('leaves plain Krate apps (no React types) unchanged', () => {
    expect(check(plainApp, { mode: 'preserve', react: false, bridge: false })).toEqual([]);
  });

  it('keeps Krate event types strict without the bridge', () => {
    const ok = `export const A = () => <button onClick={(e) => e.currentTarget.disabled}>x</button>;`;
    const bad = `export const A = () => <button onClick={(e: string) => e}>x</button>;`;
    expect(check(ok, { mode: 'preserve', react: false, bridge: false })).toEqual([]);
    expect(check(bad, { mode: 'preserve', react: false, bridge: false }).length).toBeGreaterThan(0);
  });

  describe.skipIf(!realTypes)('against the real @types/react', () => {
    const spreadApp = `
import type * as R from 'react';
import { Suspense } from 'react';
export const A = (p: R.ComponentProps<'div'>) => <div {...p} />;
export const B = (p: R.ComponentProps<'button'>) => <button {...p} />;
export const C = (p: R.ComponentProps<'input'>) => <input {...p} />;
export const D = (p: R.ComponentProps<'svg'>) => <svg {...p} />;
export const E = (p: R.ComponentProps<'a'>) => <a {...p} />;
export const F = (p: R.ComponentProps<'li'>) => <li {...p} />;
export const G = (p: R.ComponentProps<'th'>) => <th {...p} />;
async function save(fd: FormData) { 'use server'; }
export const H = () => <Suspense fallback={<i />}><form action={save}><button formAction={save}>x</button></form></Suspense>;
`;
    for (const mode of modes) {
      it(`jsx: ${mode} accepts React-typed props spread onto intrinsic elements`, () => {
        expect(check(spreadApp, { mode, react: true, bridge: true, real: true })).toEqual([]);
      });
    }

    for (const mode of modes) {
      it(`jsx: ${mode} fails without and passes with the bridge`, () => {
        expect(check(reactApp, { mode, react: true, bridge: false, real: true }).length).toBeGreaterThan(0);
        expect(check(reactApp, { mode, react: true, bridge: true, real: true })).toEqual([]);
      });
    }
  });
});
