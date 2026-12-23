import { RuleTester } from 'eslint';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

RuleTester.describe = describe;
RuleTester.it = it;

const tester = new RuleTester({ languageOptions: { ecmaVersion: 2022, sourceType: 'module', parserOptions: { ecmaFeatures: { jsx: true } } } });
const setup = 'import { createSignal, createMemo, createResource, createEffect } from "@krate/runtime"; const [count, setCount] = createSignal(0); const double = createMemo(() => count() * 2); const [user] = createResource("a", load);';
const hole = (name: string) => `\${${name}}`;
const code = (body: string) => `${setup} ${body}`;

tester.run('call-signals', plugin.rules['call-signals'], {
  valid: [
    code('count() + 1;'),
    code('const view = <Child count={count} />;'),
    code('watch(count);'),
    code('if (user.loading) stop();'),
    code('user.error && report(user.error);'),
    code('if (user["loading"]) stop();'),
    code('typeof count === "function";'),
    code('const same = count === other;'),
    'const [count] = useState(0); count + 1;',
    'import { createSignal } from "other"; const [count] = createSignal(0); count + 1;',
    code('function f(count) { return count + 1; }'),
    code('setCount((count) => count + 1);'),
  ],
  invalid: [
    ['count + 1;', 'count() + 1;'],
    ['if (count) go();', 'if (count()) go();'],
    [`const t = \`${hole('double')} items\`;`, `const t = \`${hole('double()')} items\`;`],
    ['!count;', '!count();'],
    ['count === 1;', 'count() === 1;'],
    ['count ? 1 : 2;', 'count() ? 1 : 2;'],
    ['count && go();', 'count() && go();'],
    ['user.name;', 'user().name;'],
    ['user["name"];', 'user()["name"];'],
    ['function render(createSignal) { return count + 1; }', 'function render(createSignal) { return count() + 1; }'],
    ['double.toFixed(2);', 'double().toFixed(2);'],
    ['const all = [...count];', 'const all = [...count()];'],
  ].map(([bad, good]) => ({ code: code(bad), output: code(good), errors: [{ messageId: 'call' }] })),
});

tester.run('no-signal-mutation', plugin.rules['no-signal-mutation'], {
  valid: [code('setCount([...count(), 1]);'), code('count().slice().length;'), code('const copy = [...count()]; copy.push(1);'), code('other().push(1);')],
  invalid: ['count().push(1);', 'count().name = "x";', 'count().a.b++;', 'delete count().a;', 'user().tags.sort();'].map((body) => ({ code: code(body), errors: [{ messageId: 'mutate' }] })),
});

tester.run('no-async-effect', plugin.rules['no-async-effect'], {
  valid: [code('createEffect(() => { load(count()); });'), 'function createEffect() {} createEffect(async () => {});'],
  invalid: ['createEffect(async () => { await load(); });', 'const v = createMemo(async function () { return 1; });'].map((body) => ({ code: code(body), errors: [{ messageId: 'async' }] })),
});

tester.run('no-set-in-memo', plugin.rules['no-set-in-memo'], {
  valid: [code('createEffect(() => { setCount(1); });'), code('const go = createMemo(() => () => setCount(1));')],
  invalid: [{ code: code('const v = createMemo(() => { setCount(1); return 1; });'), errors: [{ messageId: 'set' }] }],
});

describe('recommended config', () => {
  it('turns every rule on', () => {
    expect(Object.keys(plugin.configs.recommended.rules!)).toEqual(Object.keys(plugin.rules).map((name) => `@krate/${name}`));
  });
});
