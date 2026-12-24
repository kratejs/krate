//! The diagnostic codes. A code keeps its meaning forever: a new problem gets
//! a new code, and a code nothing reports any more stays here (tests compare
//! with the codes of the last Go release). After a change, run
//! `KRATE_UPDATE_DOCS=1 cargo test -p krate-diag --test it docs_page` for the
//! reference page.

use crate::CodeInfo;

/// Every registered code, sorted by code.
pub static CODES: &[CodeInfo] = &[
    CodeInfo {
        code: "KR1001",
        title: "Syntax error",
        explanation: "The file could not be parsed as JavaScript, TypeScript or JSX, so nothing after this point was read. The usual causes are a bracket, brace, quote or JSX tag that is opened and not closed, sometimes many lines before the reported position. When the hint names where something was opened, start there. Fix the first error of a file first: later ones often come from it.",
    },
    CodeInfo {
        code: "KR1002",
        title: "Import could not be resolved",
        explanation: "No file or installed package has the name that is imported. For a path (`./x`, `../x` or an alias such as `@/x`), check the spelling, upper and lower case (they matter on Linux) and the `paths` of tsconfig.json. For a package, install it with your package manager; in a monorepo it has to be a dependency of this app, not only of the workspace. When the import is optional, load it with `import()` and handle the failure.",
    },
    CodeInfo {
        code: "KR1003",
        title: "Page has no component",
        explanation: "A file under the pages directory is a route, and its default export is the component Krate renders for it. This file exports no component, or several without a default one. Add `export default function Page() { ... }`. A file that is not a page belongs outside the pages directory, or gets a name that starts with an underscore.",
    },
    CodeInfo {
        code: "KR1004",
        title: "@krate/runtime is not installed",
        explanation: "Pages run on `@krate/runtime`, and it was not found in node_modules of the project or its parents. Run your package manager's install, and add `@krate/runtime` to package.json when it is missing there. In a checkout of Krate itself the package also has to be built. `KRATE_RUNTIME_DIST` points a build at another copy.",
    },
    CodeInfo {
        code: "KR1005",
        title: "Config file could not be read",
        explanation: "krate.config.ts (or a file it imports) has a syntax error or fails while it is evaluated, so no command that needs the project's settings can run. Fix the reported position. `krate config` prints the settings once the file loads.",
    },
    CodeInfo {
        code: "KR1006",
        title: "generateStaticParams failed",
        explanation: "The function that lists the pages of a dynamic route runs while the site is built, and it threw or returned something else than an array of params objects. It cannot read a request (`headers()`, `cookies()`), and what it reads (files, a database, an API) has to be reachable from the machine that builds. To render the route on request instead, remove the function and export `dynamic = \"force-dynamic\"`.",
    },
    CodeInfo {
        code: "KR1007",
        title: "No pages found",
        explanation: "The pages directory has no file that is a page. It is `src/pages`, unless `pagesDir` in krate.config.ts names another. Pages are `.tsx`, `.jsx`, `.md` and `.mdx` files, and `.ts` or `.js` files with a default export; names that start with an underscore are not pages. Create `src/pages/index.tsx` for the home page.",
    },
    CodeInfo {
        code: "KR1008",
        title: "Component is not defined",
        explanation: "A JSX tag that starts with a capital letter names a component, and no import or declaration in the file has that name, so the tag renders nothing. Import the component, or check the spelling. A tag that is meant as an HTML element is written in lower case.",
    },
    CodeInfo {
        code: "KR1009",
        title: "Node.js module in browser code",
        explanation: "A component that runs in the browser imports a Node.js module (`node:fs`, `path`, `crypto` and others), which browsers do not have. Move that code to where it runs on the server: a server action, an API route under `src/api`, `generateStaticParams`, or an async server component that passes the result down as props.",
    },
    CodeInfo {
        code: "KR2001",
        title: "Dependency array is not statically resolvable",
        explanation: "The dependency list is a binding the compiler cannot resolve to an array literal in the same component (for example a parameter or an imported value). It is compared element by element (Object.is) whenever it is re-read, but Krate components run once, so a captured array never changes and the hook runs only on mount. Write the array inline, e.g. useEffect(fn, [a, b]), or bind it with const deps = [a, b] in the component body.",
    },
    CodeInfo {
        code: "KR2002",
        title: "Effect without a dependency array",
        explanation: "React runs such an effect after every render. Krate has no re-renders, so the effect re-runs after every commit that changes the component's own state (useState/useReducer) or its props, which is when React would have re-rendered it because of its own state or props. Re-renders caused only by a parent or a context are not modelled. Pass an explicit dependency array to make the trigger explicit, or [] to run once.",
    },
    CodeInfo {
        code: "KR2003",
        title: "Async effect callback",
        explanation: "An async function returns a Promise, not a cleanup function, so its cleanup is ignored (React warns about this too). Declare an async function inside the effect and call it, returning a synchronous cleanup.",
    },
    CodeInfo {
        code: "KR2004",
        title: "useCallback without a dependency array",
        explanation: "React returns a new function on every render when the dependency array is omitted. Krate components run once, so the callback keeps one identity for the component's lifetime; effects or memos that list it as a dependency do not re-run. Pass the dependency array the callback reads.",
    },
    CodeInfo {
        code: "KR2005",
        title: "useMemo without a dependency array",
        explanation: "React recomputes such a memo on every render. Krate recomputes it when a signal it reads changes, which matches whenever the value depends only on state and props. Pass the dependency array to make recomputation explicit.",
    },
    CodeInfo {
        code: "KR2006",
        title: "Dependency argument is not an array",
        explanation: "The second argument of useEffect/useLayoutEffect/useInsertionEffect/useMemo/useCallback must be an array (React warns otherwise). The value is ignored and the hook is treated as having no dependency array. Pass [a, b] or omit the argument.",
    },
    CodeInfo {
        code: "KR2008",
        title: "Hook called inside a condition or loop",
        explanation: "React requires hooks to be called in the same order on every render (the Rules of Hooks), so a hook inside an if, switch or loop is undefined behaviour in React (it throws when the hook count changes). Krate runs the component once and would bind whatever the first run created. Call the hook unconditionally at the top level and branch on its result, or move the repeated or conditional part into a child component that calls the hook.",
    },
    CodeInfo {
        code: "KR3001",
        title: "Class component has no render method",
        explanation: "A React class component must define render(). Without it Krate cannot lower the class and the component renders nothing. Add render() returning JSX, or convert the class to a function component.",
    },
    CodeInfo {
        code: "KR3002",
        title: "Unknown instance property on a class component",
        explanation: "The class reads this.<name>, but <name> is not a field, method, accessor, props, state, context, setState or forceUpdate, and nothing assigns it. Lowered classes have no React base-class internals (this.refs, this.updater, this.isMounted). Declare the property as a field or method, or read it from props or state.",
    },
    CodeInfo {
        code: "KR3003",
        title: "Unsupported static class member",
        explanation: "Only defaultProps, propTypes, displayName, contextType, getDerivedStateFromProps and getDerivedStateFromError are lowered. Other static fields, methods and static blocks have no instance equivalent after lowering; move them to module scope next to the component.",
    },
    CodeInfo {
        code: "KR3004",
        title: "Computed class member name",
        explanation: "Class members named with a computed key ([expr]) cannot be resolved at build time. Give the member a plain name.",
    },
    CodeInfo {
        code: "KR3005",
        title: "componentWillMount is not supported",
        explanation: "UNSAFE_componentWillMount (and componentWillMount) runs before the first render, which Krate performs at build time. Initialize state in the constructor or a state field, and move side effects to componentDidMount. componentWillReceiveProps and componentWillUpdate (and their UNSAFE_ forms) are supported.",
    },
    CodeInfo {
        code: "KR3006",
        title: "Legacy class context is not supported",
        explanation: "static contextTypes and childContextTypes (the pre-16.3 context API) are not lowered. Use static contextType = MyContext and this.context, or a function component with useContext.",
    },
    CodeInfo {
        code: "KR3007",
        title: "this inside a static lifecycle",
        explanation: "getDerivedStateFromProps and getDerivedStateFromError are static: React calls them without an instance and Krate lowers them to plain functions. Use their parameters instead of this.",
    },
    CodeInfo {
        code: "KR3008",
        title: "Error boundary without getDerivedStateFromError",
        explanation: "A class with componentDidCatch but no static getDerivedStateFromError catches errors, but React has no state update to render a fallback with: the failed subtree is unmounted and its last DOM stays on the page until componentDidCatch calls setState. Add getDerivedStateFromError returning the fallback state.",
    },
    CodeInfo {
        code: "KR3009",
        title: "Error boundary rendered its fallback at build time",
        explanation: "A component inside an error boundary threw while the page was built. Krate rendered the boundary's fallback (the state returned by getDerivedStateFromError) instead of failing the build, and calls componentDidCatch when the page hydrates. Fix the error, or keep the fallback if it is expected.",
    },
    CodeInfo {
        code: "KR3010",
        title: "Component threw while the page was built",
        explanation: "A component threw (a throw statement ran) while Krate rendered the page at build time, and no error boundary encloses it, so the build fails. Fix the error, guard it with a condition, or wrap the component in an error boundary to render a fallback instead.",
    },
    CodeInfo {
        code: "KR3011",
        title: "Class component is not lowered",
        explanation: "Krate lowers class components declared at module top level (`class X extends Component`, exported or not). A class expression or a class declared inside a function is not lowered and renders nothing. Move the declaration to module scope or convert it to a function component.",
    },
    CodeInfo {
        code: "KR4001",
        title: "lazy() loader is not a static import()",
        explanation: "Krate code-splits lazy components at build time, so the loader must be `() => import(\"./Component\")` with a string literal path (optionally `.then((m) => m.Named)` or `.then((m) => ({ default: m.Named }))` for a named export). Computed paths and other loaders cannot be resolved.",
    },
    CodeInfo {
        code: "KR4002",
        title: "lazy() is not declared at module level",
        explanation: "Declare lazy components once at the top level of a module (`const Chart = lazy(() => import(\"./Chart\"))`). React re-creates a lazy component declared inside a component on every render, and Krate cannot split it.",
    },
    CodeInfo {
        code: "KR4003",
        title: "use(promise) is not assigned to a variable",
        explanation: "Krate lowers use(promise) to a reactive value, so it must initialize a declaration in the component body: `const user = use(userPromise)`. The call may be conditional inside that initializer. use(Context) works anywhere.",
    },
    CodeInfo {
        code: "KR4004",
        title: "use(promise) result is destructured",
        explanation: "The value of use(promise) is reactive and is read through its variable. Assign it first and read fields from it: `const user = use(p); user.name`.",
    },
    CodeInfo {
        code: "KR4005",
        title: "<Profiler onRender> is never called",
        explanation: "Krate components do not re-render, so there are no commit timings to report. <Profiler> renders its children; measure with the browser performance tools instead.",
    },
    CodeInfo {
        code: "KR4006",
        title: "lazy() of a package is not code-split",
        explanation: "Only local modules are split into separately loaded hydration chunks. A lazy package import is compiled like a static import of that package.",
    },
    CodeInfo {
        code: "KR4007",
        title: "lazy() module has no default component export",
        explanation: "The module passed to lazy() must `export default` a function component, or the loader must map a named export: `import(\"./X\").then((m) => ({ default: m.Named }))`.",
    },
    CodeInfo {
        code: "KR4008",
        title: "Component suspends outside a <Suspense> boundary",
        explanation: "A component reads use(promise) or a resource but no <Suspense> encloses it, so there is no fallback to show while it loads and its bindings stay empty until then. Wrap it in <Suspense fallback={...}>.",
    },
    CodeInfo {
        code: "KR5001",
        title: "Unknown event handler prop",
        explanation: "React ignores on* props on built-in elements that are not React DOM events (and warns). Krate still attaches a native listener for the lowercased event name. Fix the spelling, or listen for a custom DOM event with ref.current.addEventListener in an effect.",
    },
    CodeInfo {
        code: "KR5002",
        title: "Lowercase event handler prop",
        explanation: "React event props are camelCase (onClick, onChange). A lowercase prop such as onclick is not an event handler in React and the function is never called. Use the camelCase name. `krate fix` rewrites unambiguous lowercase handlers; string-valued inline handlers are left alone.",
    },
    CodeInfo {
        code: "KR5003",
        title: "String ref",
        explanation: "String refs (ref=\"name\") were removed in React 19 and are ignored. Use useRef or createRef and pass the object (ref={inputRef}), or pass a callback ref.",
    },
    CodeInfo {
        code: "KR5004",
        title: "Controlled form field without onChange",
        explanation: "A form field with value (or checked) is controlled: after every edit the DOM is restored to the prop, so without an onChange handler it is read-only (React warns). Add onChange, use defaultValue/defaultChecked for an uncontrolled field, or mark it readOnly.",
    },
    CodeInfo {
        code: "KR5005",
        title: "Both value and defaultValue",
        explanation: "A form field must be either controlled (value/checked) or uncontrolled (defaultValue/defaultChecked), not both. The default is ignored; remove one of the props.",
    },
    CodeInfo {
        code: "KR5006",
        title: "Form field switches between controlled and uncontrolled",
        explanation: "value={cond ? x : undefined} makes the field uncontrolled while the expression is undefined and controlled otherwise; React warns when it switches. Use an empty string (or false for checked) instead of undefined so the field stays controlled.",
    },
    CodeInfo {
        code: "KR5007",
        title: "onChange on a contentEditable element",
        explanation: "React's onChange only fires for input, textarea and select. A contentEditable element never receives it; listen with onInput instead.",
    },
    CodeInfo {
        code: "KR5008",
        title: "ref.current read during render",
        explanation: "React shows the ref's value as of the latest render, so a later state update reveals a mutated ref.current. Krate components render once and bind only state, so a ref read in JSX is shown once and never refreshed. Keep values the UI shows in state, or read the ref in an effect or event handler.",
    },
    CodeInfo {
        code: "KR6001",
        title: "Each child in a list should have a unique key prop",
        explanation: "A list whose items can change at runtime (its array reads a signal, state or a runtime value) returns elements without a key, so rows are matched by index. When items are reordered, inserted or removed, row state (input values, focus, component state, effects) stays with the position instead of following the item, exactly as in React. Add a stable, unique key from the item, for example <li key={item.id}>. Lists over build-time constants are not reported.",
    },
    CodeInfo {
        code: "KR6002",
        title: "Encountered two children with the same key",
        explanation: "Two items of a list resolve to the same key at build time. Keys must be unique among siblings so each row keeps its identity. The runtime also logs a console error when it sees duplicates; it keeps the first occurrence on its existing row and renders each duplicate as a separate row. Use an id that is unique per item.",
    },
    CodeInfo {
        code: "KR6003",
        title: "List callback keys only some of its elements",
        explanation: "A map callback returns a keyed element on some paths and an unkeyed one on others (for example a ternary with a key on one branch). Unkeyed rows fall back to their index, which mixes identities. Put the same key on every returned element.",
    },
    CodeInfo {
        code: "KR7001",
        title: "Inline \"use server\" function",
        explanation: "A \"use server\" directive at the top of a function inside a component is hoisted into a server action. It is rejected inside a \"use client\" module, in a class, when it uses this, and when it captures values in a page that is prerendered (captured values are sent to the browser encrypted and need a per-request render, as in an async or dynamic page). Move the function into a module whose first statement is \"use server\" and import it, or declare it inside an async server component.",
    },
    CodeInfo {
        code: "KR7002",
        title: "useFormStatus() component does not render an element",
        explanation: "Krate finds the form a useFormStatus() call belongs to from the DOM element the component returns. When the component returns another component, a string, or nothing, the status cannot be connected and always reads as idle. Return a DOM element (for example the submit <button>).",
    },
    CodeInfo {
        code: "KR7003",
        title: "useActionState initial state is not known at build time",
        explanation: "A form whose action is a useActionState dispatch around a server action still posts to the action URL without JavaScript. The previous state for that submission is the initial state, encoded into the URL at build time; when it cannot be evaluated the server receives null.",
    },
    CodeInfo {
        code: "KR7004",
        title: "\"use server\" module exports a non-function",
        explanation: "Every export of a \"use server\" module becomes a public endpoint and must be a function. An export built by a wrapper call (export const save = createAction(...)) is accepted and checked when the module loads; a literal, object, array or class can never be an action and is rejected at build time.",
    },
    CodeInfo {
        code: "KR7005",
        title: "\"use server\" module uses a star re-export",
        explanation: "A star re-export (export * or export * as) cannot be turned into named endpoints. Re-export the actions by name: export { save } from \"./other\".",
    },
    CodeInfo {
        code: "KR7006",
        title: "Imported server action does not exist",
        explanation: "The import names an export that the \"use server\" module does not declare.",
    },
    CodeInfo {
        code: "KR7101",
        title: "Async layout cannot be used here",
        explanation: "An async layout renders per request in the SSR sidecar, with the page and the layouts inside it, instead of being baked into the static shell. It can await data and gate its subtree with redirect() or notFound(). An error.tsx below it is the error boundary of the page and renders on the server when the page throws. It cannot sit above a template.tsx in the same route (a template hydrates in the browser), and a layout that is baked at build time for another reason (an intercepting or segment route) cannot be async. Move the template above the async layout, or make the layout synchronous and fetch data in an async child component.",
    },
    CodeInfo {
        code: "KR7102",
        title: "`await` cannot run at build time",
        explanation: "Only async components (server components) can await: they render per request in the SSR sidecar. Code that Krate evaluates at build time, such as module-level constants a static component renders or a non-async component body, cannot await a Promise. Mark the component `async` or compute the value without awaiting.",
    },
    CodeInfo {
        code: "KR7103",
        title: "Server components need request-time rendering",
        explanation: "With `output: \"static\"`, async pages without dynamic segments and dynamic async pages with `generateStaticParams` are prerendered at build time. Pages that require a server at request time (dynamic routes without `generateStaticParams`, `export const dynamic = \"force-dynamic\"`, `headers()`, `cookies()`, `searchParams`, or async child components of a synchronous page) cannot be prerendered statically. Remove `output: \"static\"`, add `generateStaticParams`, stop reading request-only APIs, or make the component synchronous.",
    },
    CodeInfo {
        code: "KR7104",
        title: "Page with server components is rendered per request",
        explanation: "A page that contains an async component cannot be fully baked at build time. Krate bakes the rest of the page as a static shell and renders each server component per request (streaming mode). This is informational.",
    },
    CodeInfo {
        code: "KR7105",
        title: "Server component props must be known at build time in a static page",
        explanation: "A server component used from a synchronous page renders as its own request-time region, so its props are fixed when the page shell is built: they must be literals, module constants or route params, and it cannot receive children. Make the page itself `async` (the whole page then renders per request) or pass constant props.",
    },
    CodeInfo {
        code: "KR7110",
        title: "Client-only API used in a server component",
        explanation: "Server, static and runtime components, and the components an async component renders, render once (at build time or per request) and ship no JavaScript, so hooks such as useState/useEffect, Krate signals, class state and lifecycles, and event handlers cannot work there; they used to build and leave a page that did nothing. Remove the server tier from the component (the `// @server` comment or decorator, the `.server` file name or the config entry) to make it a client component, or move the interactive part into a client child component (one with no tier, or marked `@client`, or a module that starts with `\"use client\"` under an async component) and render that from the server component; it is server-rendered and then hydrated in the browser.",
    },
    CodeInfo {
        code: "KR7111",
        title: "Function prop passed from a server component to a client component",
        explanation: "Props crossing from a server component to a `\"use client\"` component are serialized to JSON. Functions (other than server actions), class instances and symbols cannot be sent. Define the handler inside the client component, or pass a server action. The same check runs at request time for values computed while rendering.",
    },
    CodeInfo {
        code: "KR7112",
        title: "Client component imports a server-only module",
        explanation: "A module that imports `server-only` must never reach the browser, but a `\"use client\"` module (directly or through its imports) imports it, so it would be bundled into the client chunk. Import it from a server component instead and pass the data as props.",
    },
    CodeInfo {
        code: "KR7113",
        title: "Async component in a client module",
        explanation: "Components in a `\"use client\"` module run in the browser and cannot be async. Move the async component to a module without the directive (it becomes a server component).",
    },
    CodeInfo {
        code: "KR7114",
        title: "Client module exports cannot be listed",
        explanation: "Krate wraps each export of a `\"use client\"` module in a client boundary, so it must know the export names. `export * from` a local module is expanded into that module's runtime exports; one that cannot be enumerated (a package, or a cycle of `export *`) must list the re-exported names explicitly (`export { A, B } from \"./x\"`).",
    },
    CodeInfo {
        code: "KR7115",
        title: "Tier decorator cannot apply here, or two tiers conflict",
        explanation: "`@server`, `@static`, `@runtime` and `@client` go on a function, class or const declaration, once per declaration. An async component always renders per request, so only `@runtime` fits it. A runtime component is bundled per file, so `@runtime` must be on the default export or the only exported component of its file. A component also has one tier: the leading `// @tier` comment, the `.server`/`.runtime`/`.static` file name, the `serverComponents`, `runtimeComponents`, `serverDirs` and `runtimeDirs` config entries, a decorator and a `\"@tier\"` string at the top of a function body must agree. A decorator on a component that is not the file's default export or only exported component may override the file's tier (`@client` in a `// @server` file); on the default export it must match. See \"Tiers that disagree\" in Component Tiers.",
    },
    CodeInfo {
        code: "KR7116",
        title: "One name imported from two modules",
        explanation: "Two modules export the same name and a page imports it from both, for example `import { Card as A } from \"./a\"` and `import { Card as B } from \"./b\"`. Modules on a page share one namespace, so Krate gives one of the exports a private name and rewrites the imports to match, and this is not reported. A named re-export (`export { Card } from`) is rewritten to follow the rename too, and so is an import through `export *` or `export * as`. It is reported when neither module can be renamed because something reads export names from source: an import followed by an export, the page's own module, an `import()`, a \"use client\" or \"use server\" module, or an alias export (`export { x as Card }`). Both imports then resolve to one declaration and the page shows the wrong output. Rename one of the exports. Private names and default exports do not have this problem. This is a warning.",
    },
    CodeInfo {
        code: "KR7117",
        title: "Renderer component must be a client component",
        explanation: "A component marked `@renderer` (or with a `\"use renderer\"` or `\"@renderer\"` string at the top of its body) hands its children to a non-DOM renderer in the browser, so it always hydrates on the client. It cannot be async, and it cannot also be a static, server or runtime component, whichever way that tier is written (a decorator, a body directive, a leading `// @tier` comment, a `.server`/`.runtime`/`.static` file name or a config list). Remove the other tier, use `@client`, or move the renderer component into its own client module.",
    },
    CodeInfo {
        code: "KR7118",
        title: "Export of a client module called on the server",
        explanation: "Every export of a `\"use client\"` module that is a function is a client reference on the server: a server component can render it (`<Shell />`) or pass it to a client component as a prop, but calling it (`parseTheme(cookie)`) is an error, as in Next.js (\"Attempted to call X() from the server but X is on the client\"). It used to run Krate's region renderer on the arguments and fail deep inside the renderer. Move the function into a module without `\"use client\"` and import it from both sides. Exports that are not functions (constants, plain objects) are not references and read normally on the server. A call the build cannot see, such as one through a namespace import or a callback, fails when the page renders, with the same message.",
    },
    CodeInfo {
        code: "KR7120",
        title: "API route file in the pages directory",
        explanation: "API routes are served from src/api, not from the pages directory. A `.ts` or `.js` file under src/pages/api used to build into an empty page while /api/... answered 502. Move the file to src/api/. This is a warning.",
    },
    CodeInfo {
        code: "KR7121",
        title: "Prerendered endpoint failed",
        explanation: "A file such as `src/pages/data.json.ts` is a prerendered endpoint: its `GET` export runs once at build time and the response body is written to the output as a file (`data.json`). The build fails when the module has no `GET` export, `GET` throws, answers a non-2xx status, or the name has a dynamic segment. Endpoints run on Node (or the configured runtime) with the project's environment. For a response that depends on the request, use an API route in `src/api`.",
    },
    CodeInfo {
        code: "KR7122",
        title: "Page metadata could not be evaluated at build time",
        explanation: "A static page's `export const metadata` and `generateMetadata` (and those of the layouts above it) run at build time, once per `generateStaticParams` entry, and become the document `<title>`, description, canonical link, Open Graph and Twitter tags. This one could not run: it threw, it needs something the build does not have (a browser global, a service that is down), or the module could not be loaded. The segment's tags were left out and the page still builds. Fix the error, or render the page per request (`export const dynamic = \"force-dynamic\"`, or `revalidate = N`) so `generateMetadata` runs with the request. This is a warning.",
    },
    CodeInfo {
        code: "KR7123",
        title: "Sass, Less and Stylus files are not compiled",
        explanation: "Krate compiles CSS (including CSS modules and Tailwind) but has no Sass, Less or Stylus compiler, so importing a `.scss`, `.sass`, `.less` or `.styl` file would ship no styles at all. Compile the file to CSS first (for example with the `sass` CLI in a prebuild script) and import the `.css` result, or port the styles to CSS or Tailwind. This is an error.",
    },
    CodeInfo {
        code: "KR7124",
        title: "Name is not exported by @krate/runtime",
        explanation: "A named import from `@krate/runtime` (or one of its subpaths) asks for something the package does not export. The import is removed from the page, so the name would be undefined in the browser and fail with a ReferenceError. Check the spelling against the runtime API reference; names from other frameworks (`signal`, `usePathname`) have Krate equivalents such as `createSignal` and `getNavigationState`. This is an error.",
    },
    CodeInfo {
        code: "KR7125",
        title: "tsconfig baseUrl and paths disagree",
        explanation: "`compilerOptions.paths` targets resolve against `baseUrl`, in tsc and in Krate. A `baseUrl` of `./src` together with `\"@/*\": [\"./src/*\"]` points at `src/src`, which tsc cannot find. Krate 0.4 ignored `baseUrl` for aliases, so a project scaffolded then still has this shape. Krate reads such a target relative to the project root when it exists there and not under `baseUrl`, so the build works, and reports this warning once. `krate fix --apply` sets `baseUrl` to `\".\"` when every target repeats the baseUrl directory, which also makes `tsc` and your editor agree. A target that exists in neither place is still an error (\"cannot resolve import ... matched tsconfig path alias\"). This is a warning.",
    },
    CodeInfo {
        code: "KR7126",
        title: "Imported asset is used where its URL cannot be inlined",
        explanation: "`import logo from \"./logo.png\"` binds the file's hashed URL. The compiler replaces reads of the binding with that URL, in the module that imports the file and in every module that imports it through `export { logo }`, `export default logo`, `export { default as logo } from \"./logo.png\"`, `export *` or `export * as ns` and `ns.logo`. A read it cannot reach, such as a computed property key (`{ [logo]: 1 }`) or `ns.default` of a namespace that is passed on whole, has no value in the browser script: it is a ReferenceError there, or renders as the bare name. Use the binding as a plain value in JSX or a component, or import the file with a `?url` suffix. This is a warning.",
    },
    CodeInfo {
        code: "KR7127",
        title: "package.json krate.vendor is malformed",
        explanation: "A package can list browser code that Krate bundles with esbuild like an npm dependency, instead of compiling it as Krate source: `\"krate\": { \"vendor\": [\"src/engine/\"] }`. Each entry is a path prefix relative to the package directory; an entry ending in `/` matches every file under that directory. The list must be an array of strings that stay inside the package (no absolute paths or `..`). Fix the package.json of the package named in the message. This is an error.",
    },
    CodeInfo {
        code: "KR7128",
        title: "Named import is not exported by the project module",
        explanation: "`import { name } from \"./data\"` asks a file in your project (a relative path or a tsconfig path alias) for a name it does not export. The bundle would bind `name` to nothing, so the page fails in the browser (or renders blank) instead of at build time. Check the spelling against the module's exports; the hint lists close matches. Types count as exports, `export *` is followed through project files, and a module whose exports the build cannot enumerate (CommonJS, ambient declarations, `export *` from a package) is not checked. This is an error.",
    },
    CodeInfo {
        code: "KR7130",
        title: "Metadata route could not be built",
        explanation: "A `sitemap.ts`, `robots.ts`, `manifest.ts`, `opengraph-image` or `twitter-image` file under the pages directory runs once at build time and its result becomes `sitemap.xml`, `robots.txt`, `manifest.webmanifest` or a PNG. The file threw, returned a value of the wrong shape (a sitemap entry without a `url`, a robots file without `rules`), or could not be loaded. Fix the error named in the message. This is an error: the file would otherwise silently produce nothing.",
    },
    CodeInfo {
        code: "KR7131",
        title: "ImageResponse uses something the renderer cannot draw",
        explanation: "ImageResponse draws a documented JSX subset with a built-in renderer (no headless browser): flexbox layout, text, colours, gradients, borders, box shadows, opacity, overflow hidden and images. Anything else (an element such as `<svg>`, a style such as `transform` or `filter`, a unit such as `vh`, a character the font has no glyph for) is listed here instead of being drawn wrong. Use the supported subset, or pass a font with `options.fonts` for other characters. This is an error.",
    },
    CodeInfo {
        code: "KR7132",
        title: "Image route in a dynamic segment has no params to build with",
        explanation: "An `opengraph-image` or `twitter-image` file inside a dynamic segment (`blog/[slug]/`) is built once per entry of the segment page's `generateStaticParams`. This one has no matching page or no `generateStaticParams`, so no image was built and no `og:image` tag is emitted for it. Export `generateStaticParams` from the segment's page. This is a warning.",
    },
    CodeInfo {
        code: "KR7133",
        title: "A metadata file replaces a plugin or config output",
        explanation: "`sitemap.ts` or `robots.ts` defines the file, so the sitemap or robots plugin (and the `robots` and `seo` config that feed it) did not write its own. The metadata file wins. Remove one of them to silence this warning. This is a warning.",
    },
    CodeInfo {
        code: "KR7134",
        title: "dynamic or revalidate on a metadata route that cannot run per request",
        explanation: "A `sitemap.ts`, `robots.ts` or `manifest.ts` that exports `dynamic = \"force-dynamic\"` or a `revalidate` runs per request on the server. This one sits in a dynamic segment (`blog/[slug]/`), where a per-request route has no URL to answer, so it still runs once at build time and the export is ignored. Move the file to a static directory or remove the export. This is a warning.",
    },
    CodeInfo {
        code: "KR7135",
        title: "Static route handler failed or needs request-time execution",
        explanation: "A build-time route handler (`src/pages/**/route.ts`, or a `src/api/**` route under `output: \"static\"` or with `export const dynamic = \"force-static\"` or `generateStaticParams`) runs at build time and writes its GET response to `dist/`. Under `output: \"static\"` and in `src/pages/**/route.ts` it must export `GET` only (no POST, PUT, PATCH, DELETE or default handler); a `src/api` route that also exports POST, PUT, PATCH, DELETE or OPTIONS is not prerendered at all (as in Next.js) and runs at request time. It must provide `generateStaticParams` for any dynamic segment, return a 2xx Response or ImageResponse, and avoid reading request-only APIs (`headers()`, `cookies()`, `request.headers`, `request.cookies`, `searchParams`). For request-time handlers, place the file in `src/api/` without `output: \"static\"` or `dynamic = \"force-static\"`.",
    },
    CodeInfo {
        code: "KR7140",
        title: "Tailwind input found but Tailwind is not enabled",
        explanation: "A project stylesheet with `@import \"tailwindcss\"` or `@tailwind` turns Tailwind on, unless `krate.config.ts` sets `tailwind: { enabled: false }`. While Tailwind is off, Krate generates no Tailwind CSS: no preflight reset and no utilities, so buttons and form controls keep the browser's default look and utility classes do nothing. The warning appears once per build when Tailwind is off and a `tailwind.config.{ts,js,mjs}` file exists, a directive is turned off by the config, or a directive was added while `krate dev` was running (restart it). Enable Tailwind, or delete the config file and directives if you do not use it. This is a warning.",
    },
    CodeInfo {
        code: "KR7141",
        title: "CSS has unbalanced braces or an unclosed comment",
        explanation: "A stylesheet with a `{` that is never closed, a `}` with no `{`, or a comment that never ends is not valid CSS, and browsers recover by dropping or merging the rules that follow it. Krate reports the line and column, and closes the damage at the end of the file so it cannot swallow the next stylesheet in the page: a stray `}` is removed and a missing one is added. The file is still shipped as written otherwise, so fix the source. This is a warning.",
    },
    CodeInfo {
        code: "KR7142",
        title: "generateStaticParams entry cannot produce a page",
        explanation: "Each object returned by `generateStaticParams` becomes one page, so it needs a value for every dynamic segment of the route (`{ slug: \"a\" }` for `[slug].tsx`), and each value becomes a directory name: it must be non-empty and contain no `..`, backslash or, outside a catch-all route, `/`. An entry that misses a param would have been written to the literal path `[slug]/index.html`; two different entries that produce the same path would overwrite each other. Both are build errors that name the entry. An exact duplicate entry is dropped. Fix the function, or remove the entry.",
    },
    CodeInfo {
        code: "KR7143",
        title: "Middleware file has no handler",
        explanation: "`middleware.ts` must export the function that runs for each request, as `export function middleware(request)` or as the default export. Without one, requests could not be checked, so this is a build error, and a server running such a module answers 503 instead of letting requests through. Export the handler, or delete the file.",
    },
    CodeInfo {
        code: "KR7144",
        title: "Root-relative URL on a plain tag ignores the base path",
        explanation: "The site is served under a base path, but a plain `<a href=\"/x\">` or `<img src=\"/x\">` is emitted exactly as written, so the browser requests it from the domain root and misses the site. Use `<Link href=\"/x\">` for pages, and `<Image>` or an import for images: both add the base path. Write the full path only when the URL really does belong outside the site.",
    },
    CodeInfo {
        code: "KR7145",
        title: "CSS @import points at a file that does not exist",
        explanation: "A relative or package `@import` in a stylesheet could not be resolved, for example `@import './missing.css'` after the file was moved or deleted. Krate cannot inline it, and emitting it as written would make the browser request a URL that 404s, so the build fails with the file, line and column. Fix the path or restore the file. Remote `@import url(https://...)` statements are passed through unchanged, and imports outside the project root keep their separate warning (see `cssImportRoots`). This is an error.",
    },
    CodeInfo {
        code: "KR7146",
        title: "Build output references a chunk that was not written",
        explanation: "After writing the output, Krate checks that every quoted `/chunks/...` URL in the page HTML, page and island scripts, server bundles and manifests names a file in the `chunks` directory. A missing chunk means the browser gets a 404 for it, so the island or page script that imports it never runs. This points at a bug in Krate, not in the app: the build fails instead of shipping the broken page. When the missing file is the chunk of a module loaded with `import()`, the message names that module. Files copied from the public directory are not checked. Report the error with the URLs it lists. This is an error.",
    },
    CodeInfo {
        code: "KR7147",
        title: "Stylesheet linked from public/ is not minified or hashed",
        explanation: "A page or layout links a `.css` file that lives in `public/` with `<link rel=\"stylesheet\">`. Files in `public/` are copied as written, so the stylesheet is neither minified nor given a content hash, cannot be cached as immutable, and is a separate render-blocking request in front of the bundled styles. Move the file under `src/` and import it from the layout or page (`import \"../styles/site.css\"`) so it goes through the CSS pipeline. Import it before other stylesheets if it used to be linked before them, since the bundled order follows import order. This is a warning.",
    },
    CodeInfo {
        code: "KR7148",
        title: "Dynamic route has no page to serve",
        explanation: "A dynamic route whose params are closed (`export const dynamicParams = false`, or `output: \"static\"`) is served only by the pages `generateStaticParams` lists: prerendered files, or server routes when the page or one of its layouts renders per request. Without a `generateStaticParams` the build can name no param, so the route would answer 404 for every URL and nothing would be written. This is a build error. Export `generateStaticParams` from the page (as a function or a const), or remove `dynamicParams = false` so the route renders any param on demand.",
    },
    CodeInfo {
        code: "KR7149",
        title: "Module loaded with import() cannot be compiled into a chunk",
        explanation: "A project module that page code loads with `import(\"./module\")` and that has JSX or imports `@krate/runtime` (itself or through the modules it imports) is compiled by Krate into an ES module chunk: its exports and everything they reach. The message names the module and what could not be compiled. The exports must be functions, components, classes or top-level `const`, `let` or `var` values declared in the project; a default export without a name, `export *`, a binding re-exported from a package, or a module without exports cannot be carried. Export a function that does the work (for example `export function show(el) { mount(() => <Scene />, el); }`) and call it from the code that imports the module. This is a build error: the chunk is not written, so the import would fail in the browser.",
    },
    CodeInfo {
        code: "KR7150",
        title: "Unknown code theme",
        explanation: "`markdown.codeTheme` names a syntax theme that Krate does not ship, so code is highlighted with the default theme for that colour mode instead (`github` for light, `krate-dark` for dark). Use a chroma style name such as `github`, `github-dark`, `monokai`, `dracula` or `nord`. Give one name to use it in both modes, or `{ light: \"github\", dark: \"github-dark\" }` to pick a theme per mode. This is a warning.",
    },
    CodeInfo {
        code: "KR7151",
        title: "Language cannot be highlighted after the build",
        explanation: "Code that is highlighted in the browser (a `<Code>` whose text changes at run time) or at request time is coloured by a small tokenizer that runs chroma's lexers exactly, and it ships only for a fixed list of languages. The language used here is not on it, so the code is shown as plain text. Build-time highlighting is unaffected and supports every chroma language. Use one of the listed languages (`markdown.codeHighlight` docs), or make the code known at build time. This is a warning.",
    },
    CodeInfo {
        code: "KR7160",
        title: "API not supported by the embedded API runtime",
        explanation: "API routes and middleware run in Krate's embedded QuickJS runtime unless `ssr.apiRuntime` (or `ssr.middlewareRuntime`) selects `\"node\"`, `\"bun\"` or `\"deno\"`. The build scans the modules each route or middleware bundles and finds globals that runtime lacks, such as `Buffer`, `__dirname`, `process.cwd`, `TransformStream` or `WebSocket`. Only global references count: an import or local variable of the same name, a `typeof X` check and code guarded by one are not reported. When `ssr.apiRuntime` (or `ssr.middlewareRuntime`) is unset, an API route or middleware whose bundled modules use such a global is served by the Node sidecar instead, and the build prints one line naming the first use. The diagnostic is therefore a warning for a use that the build cannot move (a scan that is incomplete, or a middleware with `ssr.middlewareRuntime: \"quickjs\"`) and an error when the embedded runtime was requested explicitly (`ssr.apiRuntime: \"quickjs\"`, or `export const runtime = \"edge\"` in the route), because the route would fail at run time with a `NotSupportedError` carrying the same code. In a dependency of an explicitly embedded route the report stays a warning, once per package and API, since libraries often detect features before using them. A route that imports a `node:` builtin, or exports `runtime = \"nodejs\"`, is served by Node and is not scanned. The full list is in the [API runtime compatibility](/docs/reference/api-runtime-compat/) reference.",
    },
    CodeInfo {
        code: "KR7161",
        title: "API routes run on the default embedded runtime",
        explanation: "When `ssr.apiRuntime` is unset, `krate serve` runs JS/TS API routes that do not require Node in Krate's embedded QuickJS runtime. That keeps a single binary with no Node process, and serves one request at a time by default (`ssr.apiWorkers` defaults to 1, and QuickJS serializes its allocator process-wide). During a production build targeting `docker` or when `ssr.apiWorkers` or `ssr.nodeWorkers` is set above 1, if at least one route stays on the embedded runtime and `node` or `bun` is on `PATH`, the build prints this warning once. For higher throughput when the server has Node or Bun, set `ssr.apiRuntime: \"node\"` (or `\"bun\"`) in `krate.config.ts`. To keep the embedded runtime and silence this warning, set `ssr.apiRuntime: \"quickjs\"` explicitly. See [API Routes](/docs/features/api-routes/#runtime-model-and-performance).",
    },
    CodeInfo {
        code: "KR7170",
        title: "Host code markers disagree",
        explanation: "A native app decides what is host code (it runs in the native process, not the webview) from several sources: a `@host` decorator or a `\"@host\"` string at the top of a function body, a `// @host` comment on the first line of a file, a `.host.ts` / `.host.tsx` file name, the `hostFunctions` and `hostDirs` config entries, and `.go` files, which are always host code. Sources that name host code and something else for the same module conflict: a `.go` file cannot also carry a tier, and a host module cannot carry `// @server`, `// @runtime`, `// @static` or `// @client`, a tier file name, or a `serverComponents`, `runtimeComponents`, `serverDirs` or `runtimeDirs` entry. A function-level marker overrides the file for that function only, so `@client` on one function in a host file is allowed, but a decorator and a body string on one function must name the same thing. Remove one of the conflicting sources.",
    },
    CodeInfo {
        code: "KR7171",
        title: "`@host` on a component",
        explanation: "Host code runs in the native process and is called from the UI as an async function. A component renders UI, so it cannot be host code. Keep the component in the webview and move the native work into a plain function marked `@host` that the component calls. For work that only needs to happen at build time, use `@server`.",
    },
    CodeInfo {
        code: "KR7172",
        title: "Inline host function captures component state",
        explanation: "An `@host` function declared inside a component module is moved to the host process, so it cannot see the component's local variables, signals or props. It may use its own parameters, module-level imports, module-level host declarations and globals. Pass the value as an argument instead. The check covers identifiers declared inside an enclosing function; module-level non-host declarations are not checked.",
    },
    CodeInfo {
        code: "KR7173",
        title: "Host code in a web build",
        explanation: "`@host` markers, `.host.ts` files, `hostFunctions` and `hostDirs` only mean something in a native build, where host code runs in the native process. A web build has no such process, so the marker would be silently ignored and the code would run in the browser or not at all. Remove the marker, or build with `krate native`.",
    },
    CodeInfo {
        code: "KR7174",
        title: "Request-time rendering in a native build",
        explanation: "A native build has no server: every route is prerendered. `ssr.streaming`, `ppr`, and page exports such as `dynamic = \"force-dynamic\"`, `revalidate = N` or `config = { ssr / isr / streaming }` ask for rendering per request. Remove them, and load per-request data from host code (`@host` functions) at runtime.",
    },
    CodeInfo {
        code: "KR7175",
        title: "API route in a native build",
        explanation: "A native app has no HTTP server, so routes under `src/api` have nothing to serve them. Move the logic into host code (a `.go` file or an `@host` function) and call it from the UI.",
    },
    CodeInfo {
        code: "KR7176",
        title: "Middleware in a native build",
        explanation: "`middleware.ts` runs in front of a server's requests. A native app has no server, so it would never run. Remove it, and do the check in host code or in the UI.",
    },
    CodeInfo {
        code: "KR7177",
        title: "Runtime component in a native build",
        explanation: "`@runtime` components render per request in a server sidecar. A native build renders every route once, ahead of time. Use `@server` for build-time rendering, or a client component that loads its data from host code. This covers `@runtime`, `// @runtime`, `.runtime` files, and the `runtimeComponents` and `runtimeDirs` config entries.",
    },
    CodeInfo {
        code: "KR7178",
        title: "Server action in a native build",
        explanation: "`\"use server\"` actions are POSTed to a server. A native app has no server; call an `@host` function (or a Go function) from the UI instead.",
    },
    CodeInfo {
        code: "KR7180",
        title: "Go function signature cannot be a host call",
        explanation: "A UI file imports an exported Go function and calls it as an async function. The bridge supports an optional first parameter `ctx krate.Ctx`, then the arguments, and one of these result shapes: nothing, `error`, `T`, `(T, error)`, `<-chan T` or `(<-chan T, error)`. A channel result makes the call a stream. Variadic functions, generic functions, a first parameter of `context.Context` (use `krate.Ctx`), `krate.Ctx` anywhere but first, send-only channels, and more than one non-error result are rejected. Change the signature, or wrap the function in one that has a supported shape.",
    },
    CodeInfo {
        code: "KR7181",
        title: "Go type has no wire mapping",
        explanation: "Values cross the host boundary through generated encoders without reflection, so every parameter, result and field type must map to a wire type. Supported: bool, string, all int, uint and float kinds, `time.Time` (a `Date`), `[]byte` (a `Uint8Array`), structs, slices and arrays, `map[string]T` (also string-kinded named keys), pointers (`T | null`) and named types of these. Rejected: `any` and other interfaces, channels and funcs inside values, complex numbers, `uintptr`, unsafe pointers, maps with non-string keys, embedded pointers, and unexported named types (the generated glue lives in another package and cannot name them). The message gives the path to the offending parameter or field. Replace the type with a concrete one.",
    },
    CodeInfo {
        code: "KR7182",
        title: "Go package could not be loaded",
        explanation: "The compiler type-checks the Go package behind a `.go` import with the Go toolchain (`go list -export`) and the standard `go/types` package. It failed: the `go` command is missing, the project has no `go.mod`, the package has compile errors, or it is `package main`. Fix the error shown, and check that `go build ./...` works in the project.",
    },
    CodeInfo {
        code: "KR7183",
        title: "Import from a .go file is not host code",
        explanation: "In a native build a UI import from a `.go` file must name either a Go component (a function in a `*.server.go` / `*.runtime.go` file or marked `//krate:component`) or exported host code: a function with a supported signature, or a package-level variable created with `krate.NewSignal`. Types, constants, other variables, methods and unexported or missing names cannot be imported. Export a function that returns the value instead.",
    },
    CodeInfo {
        code: "KR7184",
        title: "Go type has a custom marshaler",
        explanation: "A type with `MarshalJSON`, `UnmarshalJSON`, `MarshalText` or `UnmarshalText` encodes itself in a way the generated encoders cannot know, and they do not call encoding/json. Types such as `big.Int`, `netip.Addr` or `uuid.UUID` fall in this group. Convert the value to a plain type (a string, a number or a struct) in the exported function.",
    },
    CodeInfo {
        code: "KR7185",
        title: "Go import has no valid module id or output location",
        explanation: "Each `.go` file imported by the UI gets a module id: its path relative to the project root without the extension (`src/lib/tasks.go` becomes `src/lib/tasks`), and host calls are named `<module id>.<Name>`. The file must exist inside the project, be a non-test `.go` file, and belong to the project's Go module, and the generated output directory must be inside that module so the glue can import the package.",
    },
    CodeInfo {
        code: "KR7190",
        title: "Host function parameter cannot cross the boundary",
        explanation: "Arguments and results of a host function travel between the webview and the native process as data: strings, numbers, booleans, null, arrays, plain objects, Date, Map, Set and bytes. A parameter typed as a function, as a class you declared, or as a DOM type (`HTMLElement`, `Node`, `Event` and friends) can never be sent, so the call would fail at run time. Pass the plain data you need from it instead, for example the element's `value` or an id. The check only reads explicit parameter annotations and stays silent when it is not sure.",
    },
    CodeInfo {
        code: "KR7191",
        title: "Inline host function cannot be split out",
        explanation: "An `@host` function inside a UI module is moved into the host bundle and replaced by a stub in the UI. That needs a name to register and call it by, so an anonymous default export cannot be split. Give the function a name, or move it to a `.host.ts` module.",
    },
    CodeInfo {
        code: "KR7192",
        title: "Host code failed to bundle",
        explanation: "The host entry and the host modules it imports are bundled into one ES2020 script for the embedded host runtime. The bundler reported an error, usually an import that cannot be resolved, a syntax error, or syntax the bundle cannot express (top-level await in a script bundle).",
    },
    CodeInfo {
        code: "KR7193",
        title: "Host code uses an API the embedded runtime lacks",
        explanation: "Host code runs on an embedded JavaScript runtime (QuickJS) by default. It has the ECMAScript built-ins and a small set of web APIs, but no Node built-in modules and no DOM. The build found a reference to an API the runtime does not provide, so the call would throw. Implement the work as a Go host function, or run the module on a full runtime with `native.host.islands`. A reference inside a feature check such as `typeof X !== \"undefined\"` is not reported.",
    },
    CodeInfo {
        code: "KR7195",
        title: "Import is not exported by the host module",
        explanation: "UI code imports a name from a host module, but the module has no such export (or the export is marked for another tier). The stub that replaces the host module in the UI bundle only has the module's real exports, so the import would be undefined at run time.",
    },
    CodeInfo {
        code: "KR7196",
        title: "Host export is not callable from the UI",
        explanation: "The UI can call host functions and read host signals. An export that is a plain value (a number, string, object or class) has no meaning across the boundary because the UI would get a copy that never changes. Export a function that returns the value, or a `hostSignal()` for a value that changes.",
    },
    CodeInfo {
        code: "KR7200",
        title: "@krate/app is not installed",
        explanation: "A native app's UI calls host code through generated stubs, and the stubs import `@krate/app` (the host call client). The package is not resolvable from the project. Install it next to `@krate/core`: `npm i @krate/app`.",
    },
    CodeInfo {
        code: "KR7201",
        title: "Namespace import of a .go file",
        explanation: "The compiler generates a binding for each name a UI file imports from a `.go` file, so it has to see the names. `import * as tasks from \"./tasks.go\"` and `export * from \"./tasks.go\"` hide them. Import the functions and signals by name: `import { List, Count } from \"./tasks.go\"`.",
    },
    CodeInfo {
        code: "KR7202",
        title: "Go module cannot build the Go host",
        explanation: "The Go host binary is built inside the project's own Go module, next to the generated glue, so the module has to exist (`go.mod` at the project root) and require `github.com/kratejs/krate/packages/native`. Run `go get github.com/kratejs/krate/packages/native` in the project, or `krate native init --go` in an empty directory to get a working `go.mod`.",
    },
    CodeInfo {
        code: "KR7203",
        title: "Go host failed to compile",
        explanation: "`go build` failed for the generated Go host program. The output of the Go command is shown. The packages the UI imports must compile for the target platform; check build constraints and cgo use when you build with `--target` for another operating system.",
    },
    CodeInfo {
        code: "KR7204",
        title: "Unknown native build target",
        explanation: "`krate native build --target` takes `<os>/<arch>` where os is windows, linux or darwin (macos is accepted) and arch is amd64 or arm64, for example `--target linux/arm64`.",
    },
    CodeInfo {
        code: "KR7205",
        title: "krate native init cannot write its files",
        explanation: "`krate native init` creates a small app in a directory. It refuses to overwrite an existing file, so run it in an empty directory or remove the files it names.",
    },
    CodeInfo {
        code: "KR7210",
        title: "Code uses an SDK permission that native.permissions does not allow",
        explanation: "A native build works out the SDK permissions the app needs from the code (imports from `@krate/app/<area>` in UI and TypeScript host code, and `krate/<area>.<op>` ids) and writes them to app.json. `native.permissions` is an allowlist: when it is set, every permission the code needs must be listed there (`fs` also covers `fs:read`). The message names the import site and the permission. Add the permission to `native.permissions`, or remove the call.",
    },
    CodeInfo {
        code: "KR7211",
        title: "Release executable failed to compile",
        explanation: "`krate native build --release` links the platform layer, the SDK, the app's Go host code and the UI assets into one executable with `go build`. The output of the Go command is shown. Check that the Go host packages compile for the target (`CGO_ENABLED=0`, so cgo packages cannot be used), and run `go mod tidy` in the project.",
    },
    CodeInfo {
        code: "KR7212",
        title: "The Go toolchain is required",
        explanation: "Apps with Go host code always need `go` on PATH to build: the code is type-checked and compiled with the Go toolchain. Install Go (the version in the native module's go.mod), or move the host code to TypeScript.",
    },
    CodeInfo {
        code: "KR7213",
        title: "Cannot determine the native module version",
        explanation: "A release build of an app without Go code generates a small Go module that requires `github.com/kratejs/krate/packages/native`. Outside the Krate monorepo it needs the module version that matches this compiler. A development build of the compiler has none: set `KRATE_NATIVE_VERSION` (for example `v0.5.0`), or build from a release of `krate`.",
    },
    CodeInfo {
        code: "KR7214",
        title: "krate native profile cannot collect a profile",
        explanation: "`krate native profile` builds the app (a release executable when Go is available), runs it with `KRATE_CPUPROFILE` set and copies the profile to `native.release.pgo` when the app exits. The message says which step failed: the app produced no profile (it must exit normally, for example by closing its window or sending SIGINT), or the profile could not be copied.",
    },
    CodeInfo {
        code: "KR7215",
        title: "No shell for the target of a release",
        explanation: "`krate native build --release` puts the app into a copy of the shell for each target. There was no shell for the target, or the one found cannot carry an app. The shell for this machine comes with `@krate/core`; those for other systems are downloaded from the npm registry in the version of `krate`. Without the network, set `KRATE_SHELL_<OS>_<ARCH>` (for example `KRATE_SHELL_LINUX_ARM64`) to a `krate-shell` of the same version, or pass `--shell`.",
    },
    CodeInfo {
        code: "KR7220",
        title: "Nothing to package",
        explanation: "`krate native package` packages a built app. It looks in `dist-native/<os>-<arch>/` for a release executable (`krate native build --release`), and falls back to the prebuilt-shell layout (`dist-native/krate-shell` next to `dist-native/app/`, from `krate native build --shell auto`). Build first, or pass `--target <os>/<arch>` to package a different platform's output.",
    },
    CodeInfo {
        code: "KR7221",
        title: "A packaging tool is not installed",
        explanation: "Most formats are written by the compiler itself (zip, tar.gz, .deb, .rpm, MSIX, .app). Some need a platform tool that cannot be replaced: `makensis` for an NSIS installer, `appimagetool` for an AppImage, `hdiutil` (macOS only) for a .dmg. Install the tool or pick another format with `--format`. On macOS without `hdiutil` the .app is delivered as a .zip.",
    },
    CodeInfo {
        code: "KR7222",
        title: "Unknown or unsupported package format",
        explanation: "Formats by platform: macOS `app`, `zip`, `dmg`, `mas`; Windows `zip`, `nsis`, `msix`, `msix-store`; Linux `tar.gz`, `deb`, `rpm`, `appimage`, `flatpak`, `snap`. `native.bundle.windows.installer` takes `msix` or `nsis`; `native.bundle.linux.formats` takes `deb`, `rpm`, `appimage`, `flatpak` and `snap`.",
    },
    CodeInfo {
        code: "KR7223",
        title: "Application icon cannot be used",
        explanation: "`native.icons` must name a PNG (or JPEG) file of at least 256x256 pixels; 1024x1024 gives sharp icons on every platform. The packager makes .icns, .ico and PNG sizes from it. Without `native.icons` a placeholder icon is generated.",
    },
    CodeInfo {
        code: "KR7224",
        title: "Signing tool not available",
        explanation: "macOS signing needs `codesign` and runs on macOS only. Windows signing needs `signtool` (on Windows) or `osslsigncode` (anywhere). Linux package signatures need `gpg`. Sign on a machine that has the tool, or skip signing for development builds.",
    },
    CodeInfo {
        code: "KR7225",
        title: "Signing or notarization failed",
        explanation: "The signing tool exited with an error; its output is shown with secrets removed. Common causes: the identity is not in the keychain, the certificate expired, the timestamp server is unreachable, or Apple rejected the submission (run `xcrun notarytool log <id>`).",
    },
    CodeInfo {
        code: "KR7226",
        title: "Notarization credentials missing",
        explanation: "`krate native notarize` needs credentials: a keychain profile (`--keychain-profile` or `KRATE_NOTARY_PROFILE`, created with `xcrun notarytool store-credentials`), or an App Store Connect API key (`KRATE_NOTARY_KEY` file path, `KRATE_NOTARY_KEY_ID`, `KRATE_NOTARY_ISSUER`), or an Apple ID (`KRATE_NOTARY_APPLE_ID`, `KRATE_NOTARY_TEAM_ID`, `KRATE_NOTARY_PASSWORD` app-specific password). Prefer the profile or API key: a password on the command line is visible to other users.",
    },
    CodeInfo {
        code: "KR7227",
        title: "Updater signing key missing or invalid",
        explanation: "Update files are signed with an Ed25519 key. `krate native keygen` creates the pair; put the public key in `native.updater.publicKey` and give the private key to `krate native package` as `KRATE_UPDATER_PRIVATE_KEY` (the base64 text) or `KRATE_UPDATER_PRIVATE_KEY_FILE` (a path). The private key must match the public key in the config.",
    },
    CodeInfo {
        code: "KR7228",
        title: "Writing a package failed",
        explanation: "A package file or its staging directory could not be written. The message names the path and the operating system error.",
    },
    CodeInfo {
        code: "KR7229",
        title: "App metadata cannot be packaged",
        explanation: "Packaging needs `native.appId` (reverse-DNS), `native.productName` and a semantic `native.version`; a MSIX package also needs `native.bundle.windows.publisher`. The message names the field and the value that was rejected.",
    },
    CodeInfo {
        code: "KR7230",
        title: "Host code imports a Node built-in on the QuickJS runtime",
        explanation: "Host code runs on an embedded QuickJS runtime by default. It has the ECMAScript built-ins and a small set of web APIs, but no Node built-in modules, so an import of `node:fs`, `node:path` or any other built-in cannot work and the build refuses it. Run the host code on a full runtime with `native.host.runtime` set to `\"node\"`, `\"bun\"` or `\"deno\"`, or run only the module (or package) that needs the built-in there with `native.host.islands`, for example `{ \"sharp\": \"node\" }`. Go host functions are the third option.",
    },
    CodeInfo {
        code: "KR7231",
        title: "Host export reaches islands of different runtimes",
        explanation: "`native.host.islands` assigns a package or path to a runtime, and a registered host export runs wherever the modules it imports run. When one export imports modules assigned to two different runtimes there is no process that can run it. Split the export so that each part imports one island, or move both modules to the same runtime.",
    },
    CodeInfo {
        code: "KR7232",
        title: "An islands entry matches no host code",
        explanation: "An entry of `native.host.islands` names a package or path that no registered host export imports, so it changes nothing. Package names must match the import specifier's package (`sharp`, `@scope/name`); paths are relative to the project root and may use `*` and `**`.",
    },
    CodeInfo {
        code: "KR7233",
        title: "Host runtime not found or wrong version",
        explanation: "A host child needs its runtime (Node, Bun or Deno): on PATH for development, or to build the executable that ships with the app. The runtime was not found, or its version does not match `native.host.version`. Install it, point `KRATE_NODE`, `KRATE_BUN` or `KRATE_DENO` at a binary, or change the pinned version. Release builds require `native.host.bundle` to be true.",
    },
    CodeInfo {
        code: "KR7234",
        title: "Compiling the host child failed",
        explanation: "A release build turns each host child into a self-contained executable: a Node single executable application, `bun build --compile`, or `deno compile`. The tool failed; its output is in the message. Cross-compiling needs the target's runtime, which the tool downloads or you provide with `KRATE_NODE_<OS>_<ARCH>`.",
    },
    CodeInfo {
        code: "KR7235",
        title: "scriptc cannot compile this host code",
        explanation: "With `native.host.runtime` set to `\"scriptc\"` the host code is compiled to a native executable that has no JavaScript engine, so code scriptc rejects fails the build; there is no fallback to an interpreter. The message carries scriptc's own diagnostic code (SC####) and hint. Rewrite the code as the hint suggests, move it to a Go host function, or run it on QuickJS or Node. `krate native check --scriptc` reports these without building.",
    },
    CodeInfo {
        code: "KR7236",
        title: "scriptc or its toolchain is missing",
        explanation: "scriptc is not on PATH, or the linker it needs to build an executable is missing: clang on macOS and glibc Linux, zig on Windows and musl Linux and for cross-compiling. Install scriptc (`npm install -g scriptc`, Node 24 or later) and the linker, or use another host runtime.",
    },
    CodeInfo {
        code: "KR7237",
        title: "scriptc rejects the Krate host child runtime",
        explanation: "The host code compiled, but scriptc rejected a line of the Krate host child runtime (packages/native/hostchild) that serves the call protocol. This is a limitation of the installed scriptc version, not of your code. Update scriptc, or use another host runtime.",
    },
    CodeInfo {
        code: "KR7238",
        title: "API route cannot be compiled by scriptc",
        explanation: "With `ssr.apiRuntime` set to `\"scriptc\"` (experimental), each TypeScript API route that scriptc accepts is compiled into one native server executable. A route scriptc rejects, or one that cannot be compiled on its own (a default export, `export *`, no HTTP method export, a `runtime = \"nodejs\"` route), is reported here and keeps running on the embedded QuickJS runtime. The message carries scriptc's own diagnostic code (SC####) and hint, or the reason Krate left the route out. Set `ssr.scriptcStrict` to make each of these a build error. `scriptc coverage <entry> --fail-on=blockers` reports the same blockers by hand.",
    },
    CodeInfo {
        code: "KR7240",
        title: "Build function called with non-literal arguments",
        explanation: "A function marked `@build` (TypeScript) or `//krate:build` (Go) runs once during the native build and its result is baked into the app, so the compiler has to know every argument tuple while it builds. Only literal arguments are supported: strings, numbers, booleans, null, and arrays and objects of those. Each distinct call with literal arguments gets its own baked value. Pass a literal, or drop `@build` and call the function as an ordinary host function at run time.",
    },
    CodeInfo {
        code: "KR7241",
        title: "Build function used without being called",
        explanation: "A build function is replaced by its baked values, which are looked up by the literal arguments of each call. Passing the function around, aliasing it, importing it as a namespace or re-exporting it hides the calls from the compiler. Call it directly where its value is needed: `const v = appVersion()`.",
    },
    CodeInfo {
        code: "KR7242",
        title: "Build function failed",
        explanation: "A build function threw, rejected, never settled or returned an error while the native build ran it. TypeScript build functions run in a bare JavaScript VM without fetch, timers, the file system or locale-dependent methods; imports they use must be plain code. Fix the error shown, or remove the build marker if the function needs those capabilities at run time.",
    },
    CodeInfo {
        code: "KR7243",
        title: "Build function result cannot be baked",
        explanation: "The value a build function returned is embedded in the app, so it has to be plain data: strings, finite numbers, booleans, null, arrays and plain objects, at most 8 MiB of JSON, nested at most 512 levels, with arrays of at most 1,000,000 elements. NaN, Infinity, cycles, functions, symbols, bigint, Date, Map, Set, binary data, class instances and unsettled promises are refused. Convert the value to plain data inside the function.",
    },
    CodeInfo {
        code: "KR7244",
        title: "Build marker on something that cannot be baked",
        explanation: "`@build` and `//krate:build` apply to ordinary functions that return one value. They cannot mark components, generators or streams, signals, or functions that return a channel.",
    },
    CodeInfo {
        code: "KR7245",
        title: "Go build functions could not be evaluated",
        explanation: "`//krate:build` functions are evaluated by compiling and running a small generated Go program in the project's Go module, so the Go toolchain has to be installed and the host packages must compile. The output of the Go command is shown.",
    },
    CodeInfo {
        code: "KR7250",
        title: "Plugin has no krate-plugin.json",
        explanation: "Every entry of `native.plugins` names a directory, an npm package or a Go module that contains a `krate-plugin.json` next to its Go package. The compiler could not find one at the resolved location. Check the path or package name, install the package (npm i), or create the manifest with `krate native plugin init <name>`.",
    },
    CodeInfo {
        code: "KR7251",
        title: "Invalid plugin manifest",
        explanation: "`krate-plugin.json` must be valid JSON with a `name` (lowercase words joined by hyphens, 2 to 40 characters), a `go` import path, optional `version`, `krate` (the minimum Krate version), `ts`, `permissions` (a list of `{name, description}`) and `ops` (a list of `{name, go, permission, manual}`). Op names are lowerCamel like the SDK ops (`info`, `cpuLoad`; the Go function is the name with its first letter upper-cased, or the op's `go` field); permission names are lowerCamel too, and an op's `permission` must be one the manifest declares. The message names the field.",
    },
    CodeInfo {
        code: "KR7252",
        title: "Duplicate plugin, op or permission",
        explanation: "Plugin names, the ops of one plugin and the permissions of one plugin must each be unique, because an op is the host id `plugin/<name>.<op>` and a permission is `plugin:<name>.<permission>`. Rename one of the two, or remove the plugin that is listed twice in `native.plugins`.",
    },
    CodeInfo {
        code: "KR7253",
        title: "Plugin Go import path does not resolve",
        explanation: "The `go` field of `krate-plugin.json` must be the import path of the plugin's Go package: the module path from the nearest `go.mod` plus the package's directory inside that module. The plugin also has to live in a Go module (its own `go.mod`, or the app's). For a `go:` plugin the module has to be downloadable (`go mod download`); give the version after an `@` or require it in the app's go.mod.",
    },
    CodeInfo {
        code: "KR7254",
        title: "Plugin needs a newer Krate",
        explanation: "The plugin's `krate` field names the oldest Krate version it works with, and this compiler is older. Upgrade Krate (`npm i @krate/core@latest`) or use an older release of the plugin.",
    },
    CodeInfo {
        code: "KR7255",
        title: "Unknown or disallowed plugin permission",
        explanation: "A plugin permission is written `plugin:<plugin>.<permission>` and has to be declared by an enabled plugin. It appears in `native.permissions` or `native.window.permissions` without such a plugin or declaration. A build derives the plugin permissions the code needs; list them in `native.permissions` only to restrict the app.",
    },
    CodeInfo {
        code: "KR7256",
        title: "Could not build the shell for the app's plugins",
        explanation: "An app with native plugins runs under a shell that is built for it with the Go toolchain, because plugins are Go code linked into the shell process. The Go command failed or is missing. The output of `go build` is shown; the plugin's package has to compile for the target with CGO_ENABLED=0, and its module has to be resolvable (`go mod download`).",
    },
    CodeInfo {
        code: "KR7257",
        title: "Plugin op cannot be bound",
        explanation: "Each op in `krate-plugin.json` (not marked `manual`) must be an exported function or an exported `*krate.Signal[T]` variable of the plugin's Go package, with a signature the host-call bindings support (see Go host code). The Go error is shown with the position in the plugin.",
    },
    CodeInfo {
        code: "KR7260",
        title: "The page cannot use this name of a Rust file",
        explanation: "The UI imports functions and signals of a `.rs` file by name: `import { list, COUNT } from \"./tasks.rs\"`. Each has to be a `pub fn` or a `pub static` with a `krate::Signal`; a constant or another static is read through a function. `import * as tasks` and `export *` hide the names that the compiler has to bind. Two files that differ only in their language cannot both give the page the same name. Without a native app there is no host code: on the web, serve the function as an API route in `src/api`.",
    },
    CodeInfo {
        code: "KR7261",
        title: "The page cannot call this Rust function",
        explanation: "A host function takes owned values (`String`, not `&str`; `Vec<T>`, not `&[T]`), after an optional first `Ctx`, and returns nothing, a value, a stream, or a `Result` of one. It cannot be generic, unsafe or a method. `init` in `src/_state.rs` is `pub async fn init() -> krate::Result<State>`. Write a small function with such a signature around the code you want to call.",
    },
    CodeInfo {
        code: "KR7262",
        title: "Unknown TypeScript type of a Rust type",
        explanation: "The declarations for the editor are made from the source of the host code: structs, enums and aliases of the project with serde's derives and attributes, and well-known types of other crates. What another crate, a hand-written `Serialize` or a macro makes of a type cannot be told, so the page sees it as `unknown`. The app works; only the type is missing. Return a type of your own that derives `Serialize`, or check the value in the page.",
    },
    CodeInfo {
        code: "KR7263",
        title: "Rust host failed to compile",
        explanation: "`cargo build` failed for the Rust host code of the app. An error of rustc is shown at the line in your file. Values for the page derive `Serialize`, and parameters `Deserialize`. An error without a place comes from cargo: a crate that does not exist, a version that does not fit, or no network.",
    },
    CodeInfo {
        code: "KR7264",
        title: "Rust is needed to build this app",
        explanation: "The UI imports a `.rs` file, and Rust host code is compiled with cargo, version 1.88 or newer. Install Rust from https://rustup.rs and open a new terminal. For `--target` the standard library of that target has to be installed too (`rustup target add <triple>`), and a linker for it; building on the system itself is simpler. An app without `.rs` imports needs no Rust.",
    },
    CodeInfo {
        code: "KR7265",
        title: "Rust file is no module of the host code",
        explanation: "Every `.rs` file below `src` is a module by its path: `src/lib/tasks.rs` is `crate::lib::tasks`. Files do not declare each other with `mod x;`, except in a folder with a `mod.rs`, which is an ordinary module. API routes (`src/api`), `src/bin` and folders with a `Cargo.toml` of their own are not part of it. The code is also reported for a file that is not valid Rust.",
    },
    CodeInfo {
        code: "KR7270",
        title: "Image much larger than its rendered size",
        explanation: "An `<img>` has literal `width`/`height` (or an inline style size) that is several times smaller than the image file's pixel size. The webview decodes the whole bitmap and keeps it in memory, so a 2000 px photo shown at 100 px costs about 16 MB of decoded pixels for a 100 px picture. Resize the file to at most about twice its rendered size (the factor is `native.lean.imageRatio`, default 2). The check only runs when the file is a local PNG, JPEG, GIF or WebP and the rendered size is a literal.",
    },
    CodeInfo {
        code: "KR7271",
        title: "Large data: URL inlined into code or CSS",
        explanation: "A base64 `data:` URL above the threshold (`native.lean.dataUriKb`, default 16 KiB) sits in a source or stylesheet file. It is parsed with the page, kept as a string, and decoded again for each use, so the bytes cost memory more than once. Put the asset in the public directory and reference it by URL; the shell serves it from the app bundle and the webview decodes it once.",
    },
    CodeInfo {
        code: "KR7272",
        title: "Web font where a system font stack would do",
        explanation: "The project loads a web font (an `@font-face` rule with a font file, a Google Fonts or other font-service link, or an `@fontsource` import). Each family and weight costs the file, a parsed copy and shaped glyph caches in the web process. Icon fonts are not reported. This is a heuristic, not a measurement: it cannot know whether the design needs the typeface. Prefer `system-ui, -apple-system, \"Segoe UI\", sans-serif`, and keep a web font only when the brand needs it (silence this with `native.lean.ignore: [\"KR7272\"]`).",
    },
    CodeInfo {
        code: "KR7273",
        title: "CSS effect that forces compositing layers",
        explanation: "`backdrop-filter`, a large `filter: blur()` (16 px or more) or a blur in an animated rule, a very large `box-shadow` on a tag or universal selector, and `will-change` on many elements each give the element its own GPU layer with its own backing store, and a backdrop-filter also needs the content behind it re-rendered. Layers are memory in the GPU process. Use them on a few elements at most, drop them from lists and repeated components, or use a solid or semi-transparent background instead.",
    },
    CodeInfo {
        code: "KR7274",
        title: "Long list rendered without windowing",
        explanation: "A `.map()` renders a JSX element per item over an array with more than `native.lean.listItems` entries (default 100) known at build time, or over a value from host code, whose length the UI does not bound, and the file uses no windowing component or `.slice()`. Every item stays in the DOM, so memory grows with the list. Render only the visible window (a virtual list component), page the data with `.slice()`, or have host code return one page at a time.",
    },
    CodeInfo {
        code: "KR7290",
        title: "Media or location used without a macOS usage description",
        explanation: "The UI code calls `getUserMedia`, `getDisplayMedia` or `navigator.geolocation`, and `native.media.usage` has no sentence for it. macOS ends a process that touches the camera, microphone or location when its Info.plist lacks `NSCameraUsageDescription`, `NSMicrophoneUsageDescription` or `NSLocationUsageDescription`, and it shows that sentence in its consent prompt. Packaging writes a generic sentence so the app does not crash, but a prompt that says why the app needs the device gets more yeses. Set `native.media.usage.camera`, `.microphone`, `.location` or `.screenCapture`. The check runs for builds that target macOS and only when the scan of the built UI finds the call; an API name built at run time is not found.",
    },
    CodeInfo {
        code: "KR7300",
        title: "Cannot merge a macOS universal app",
        explanation: "`--arch universal` (or `--target darwin/universal`) merges a darwin/arm64 build and a darwin/amd64 build into one `.app`: the executable and every Mach-O file the two builds share (Go host children, compiled Node, Bun and Deno hosts) become universal files. Both builds must exist and must contain the same files. Build both with `krate native build --release --arch universal`. A host runtime tool that cannot produce the other architecture needs to be built on a machine that can, or switched off for the universal app.",
    },
    CodeInfo {
        code: "KR7301",
        title: "Store build configuration problem",
        explanation: "A Mac App Store build (`--target mas`) needs `native.bundle.macos.mas.teamId` and a provisioning profile; a Microsoft Store build (`--format msix-store`) needs `native.bundle.windows.store.identityName`, `publisherId` and `publisherDisplayName` exactly as Partner Center shows them. The message names the field and the rule.",
    },
    CodeInfo {
        code: "KR7302",
        title: "Flatpak or Snap package cannot be generated",
        explanation: "The Flatpak manifest, AppStream metadata and snapcraft.yaml are generated from `native.*` values; a value that breaks the format (an invalid license expression, a Flatpak runtime version that is not a number, an unknown Snap grade) is reported with the field and a hint.",
    },
    CodeInfo {
        code: "KR7310",
        title: "The page scripts could not be compiled",
        explanation: "With `native.renderer` set to `native` and `native.scripts.compile` set to `always`, `krate native build` turns the page scripts into a library with cargo and fails when it cannot: no cargo or rustc, a Rust that is older than needed, no linker or no standard library for the target, or a compiler error. The message says which and the hint what to install. With `auto` the same build succeeds, says what it skipped and runs the pages on the script engine.",
    },
    CodeInfo {
        code: "KR7320",
        title: "Needs a web engine",
        explanation: "The app is built with `native.renderer: \"native\"`, which draws pages without a webview, and uses something only a web engine has: a frame with another site, WebRTC, the camera, microphone or screen, geolocation, protected (DRM) media, a PDF or a plugin in the page, `window.print`, or remote content, browser extensions, cookies, downloads, printing, the automation endpoint or the media prompts of `@krate/app`. It is an error where the code uses it without asking first. Code that checks first (`\"geolocation\" in navigator`, `supports()`, an early return) is not reported, and where that cannot be decided it is a warning. Remove the use, guard it, or build with `native.renderer: \"webview\"`. When the app handles it in a way that is not seen, `native.lean.ignore: [\"KR7320\"]` makes these warnings. Only the source of the project is read, not that of packages.",
    },
    CodeInfo {
        code: "KR7321",
        title: "Not in the native renderer yet",
        explanation: "The app is built with `native.renderer: \"native\"` and uses something the renderer does not have yet, such as a canvas, WebGL, video and audio playback, frames, WebSocket or workers in a page, IndexedDB, WebAssembly, `Intl`, `crypto.subtle`, custom elements, shadow DOM, or a library that draws on a canvas. Nothing here needs a web engine by definition; it is not written. The build goes on, and the page finds the feature missing when it runs. Code that checks for the feature first is not reported.",
    },
    CodeInfo {
        code: "KR7323",
        title: "Shell with the native renderer not found",
        explanation: "An app with `native.renderer: \"native\"` runs on `krate-shell-native`, and none was found. It is looked for in `--shell`, `$KRATE_SHELL`, and next to the `krate` executable, where the `@krate/core-<platform>` package has it. Reinstall `@krate/core`, or build it in a checkout of Krate with `cargo build --release -p krate-native-shell` and set `KRATE_SHELL`.",
    },
    CodeInfo {
        code: "KR8001",
        title: "React API removed in React 19",
        explanation: "The code uses an API that React 19 removed: findDOMNode, ReactDOM.render, ReactDOM.hydrate, unmountComponentAtNode, createFactory or propTypes checking. Krate follows React 19 semantics, so these have no equivalent. Use a ref instead of findDOMNode, and let Krate mount pages instead of calling render or hydrate yourself.",
    },
    CodeInfo {
        code: "KR8002",
        title: "React API not supported in source components",
        explanation: "A React API used in a source component has no lowering to Krate signals, so the component would render differently from React. Rewrite the component with a supported pattern (see the React compatibility guide), or move it into a compiled React package so it runs as an island with full React semantics.",
    },
    CodeInfo {
        code: "KR8003",
        title: "Component renders nothing because it could not be compiled",
        explanation: "Krate could not compile a component (for example an unresolved component name or an unsupported class feature) and emitted an empty placeholder where React would render content. Fix the reported cause; the placeholder is never a valid substitute for the component's output.",
    },
    CodeInfo {
        code: "KR8004",
        title: "Context consumer child is not a single render function",
        explanation: "`<Ctx.Consumer>` renders the result of calling its child with the nearest provider value, so its only child must be one function such as `{(value) => <span>{value}</span>}`. Krate inlines that function at build time; it also needs a plain parameter (or a `{ a, b }` pattern without renames or defaults). Read the value with `useContext(Ctx)` in a component when the render function is more involved.",
    },
    CodeInfo {
        code: "KR8005",
        title: "Legacy context API",
        explanation: "A class component uses legacy context (`contextTypes`, `childContextTypes` or `getChildContext`). React 19 removed it, and Krate does not pass legacy context: `this.context` is empty. Create a context with `createContext`, provide it with `<Ctx value={...}>` and read it with `static contextType = Ctx` or `useContext(Ctx)`.",
    },
    CodeInfo {
        code: "KR8006",
        title: "Portal container cannot be resolved",
        explanation: "`createPortal(children, container)` moves its children into a DOM node after hydration. Krate resolves `document.body`, `document.getElementById(\"id\")` and `document.querySelector(\"selector\")` with literal arguments, and any other expression in the hydration scope of a client component; elsewhere the content mounts into `document.body`, and a container that is not an element when the page hydrates keeps the content unmounted. Make sure the container exists before the component hydrates (for example a `<div id=\"modal-root\">` in the layout).",
    },
    CodeInfo {
        code: "KR8007",
        title: "Same-file component inside an island",
        explanation: "An external package island contains a component declared in the page module. The page component belongs to the Krate runtime and cannot run inside the island's Preact tree. Move the component into its own module and import it, or render it outside the island.",
    },
    CodeInfo {
        code: "KR8008",
        title: "Island stays client-only",
        explanation: "The island has no build-time props, uses a browser-only API, or could not be rendered by Preact during the build. Its placeholder is emitted without server-rendered markup and the client mounts it after the island chunk loads. Pass build-time initial values or keep the island client-only intentionally.",
    },
    CodeInfo {
        code: "KR8009",
        title: "Island asset could not be built",
        explanation: "Krate could not bundle the island's external package, local module, Preact dependency, or generated chunk. Check the reported resolver error and install the missing package (Preact 10.20 or newer) in the project. When the message says Node built-ins do not exist in the browser, a client component imports code that needs Node (a database driver, `fs`, `net`): the error names the import chain from the component to the package that pulled the Node-only code in. Import a browser-safe subpath of that package instead of its root, or move the code to a server component, an API route or a `use server` function. `krate dev --verbose` and `krate build --verbose` list every import of a built-in.",
    },
    CodeInfo {
        code: "KR8010",
        title: "createPortal is not in a child position",
        explanation: "Krate lowers `createPortal(children, container)` when it is a child (`{createPortal(...)}`) or a branch of a conditional child (`{open && createPortal(...)}`, `{open ? createPortal(...) : null}`). Anywhere else the call is left as is and fails in the browser because `createPortal` is not a global. Render the portal as a child, or use `<Portal container={...}>`.",
    },
    CodeInfo {
        code: "KR8011",
        title: "Expression has no build-time value and no client binding",
        explanation: "The compiler could not compute the value of this expression while building the page (it calls a function it cannot see into, reads an unsupported built-in, or depends on data that only exists at runtime) and the component has no client code that could fill it in, so the page renders it as empty text. Move the value into component state or an effect, compute it from values the build can see, or make the component interactive so the browser evaluates it. Content and attributes of a component with client code are reported when only the browser can compute them (they read `location`, say): the page's HTML is without them until the script has run, so a reader without JavaScript and a search engine never see them. Start from a value the build can compute, and read the browser's in an effect.",
    },
    CodeInfo {
        code: "KR8012",
        title: "Client directive on a component that is not an island",
        explanation: "`client:visible`, `client:idle` and `client:load` choose when an island mounts, and only apply to the root tag of a compiled package component (or a module that uses a React library) rendered as an island. On a Krate component or an HTML element they do nothing; Krate hydrates those with the page. Remove the directive, or put it on the package component itself.",
    },
    CodeInfo {
        code: "KR8013",
        title: "React library component or hook used where no island can run it",
        explanation: "A component calls a hook of an npm React library (zustand, react-hook-form, swr, @tanstack/react-query, ...), or a static layout renders a compiled React component. Those need React's render model, which Krate's lowered components do not have, so Krate runs them on Preact: as an island in a page, and as a client boundary in a server-rendered page, layout or component (icons and other components without state render to plain HTML). A hook cannot be called from a server component: add \"use client\" to the module that calls it, or replace the library with createSignal / createResource. A layout that is baked into the static shell cannot host compiled components: make it async so it renders per request, or render them from a page.",
    },
    CodeInfo {
        code: "KR8014",
        title: "css prop is emotion's, not a DOM attribute",
        explanation: "A `css={...}` prop on a DOM element is understood only by emotion's JSX runtime. In a module that does not use it Krate renders `css` as a plain attribute, so the styles are lost. Add `/** @jsxImportSource @emotion/react */` to the top of the file so the module runs as a Preact island with emotion, or use CSS modules, Tailwind or a stylesheet.",
    },
    CodeInfo {
        code: "KR8015",
        title: "Layout provider cannot reach the islands of its pages",
        explanation: "A layout wraps `{children}` in a component of a React library (a `QueryClientProvider`, a `ThemeProvider`, a Redux `Provider`). Islands run in Preact, so the layout cannot give them context. Krate lifts such wrappers into a module every island of the page renders inside, but only when their props can be computed without the layout's own state: constants, imports, module-level values, and `useState(() => value)` or `useMemo(() => value, [])` with no setter in use. A prop that reads the layout's `params`, a signal or a state setter cannot be lifted. Build the value from constants, or wrap the island's own module in the provider. A provider whose props call server-only code (a database query) cannot be bundled for the browser at all: prerendered pages then render the layout's children without it, and the warning names the import. Pages rendered per request (an async page, or `dynamic = \"force-dynamic\"`) render the layout with the provider, as Next.js does, and a Promise in its props (SWR's `fallback: { key: getUser() }`) is awaited and reaches the client settled, as React Server Components send it. When the pages below need the provider, render them per request; otherwise fetch such data in the page or an API route.",
    },
    CodeInfo {
        code: "KR8016",
        title: "Layout provider renders markup around its children",
        explanation: "A component a layout wraps around `{children}` renders elements of its own, so it is not a context provider that can be moved into the islands: Krate renders the page content, and an island cannot sit inside markup that belongs to the layout. Krate renders the component's markup at build time and puts the page inside it, as Next.js does, but the component does not run in the browser: the islands of its pages do not see its context, and a client component of the project (a \"use client\" shell with state) has no state or event handlers. Split the component into a provider that renders only its children and the markup, or put the provider inside the island's own module. For a client shell, make the layout async: an async layout renders client components as islands that receive the page as their children. A provider that adds only `<script>` elements next to its children (next-themes) is lifted.",
    },
    CodeInfo {
        code: "KR8017",
        title: "Module state is not shared between Preact and real-React islands",
        explanation: "Preact islands and real-React islands (those that use a library built on react-reconciler, such as @react-three/fiber) are bundled separately, because `react` means preact/compat in one and the project's React in the other. A module both reach that does not depend on React is bundled once into a shared chunk, so both see one instance. A module that imports React, directly or through its imports, needs a copy for each; the message names the import chain that reaches React (`src/a.ts -> src/b.ts -> \"react\"`). This module also declares module-level state (a `let` or `var`, an object made with `new`, or a store such as zustand's `create`), so the two copies keep separate state: a cache fills twice, a store has two values. Move the state into a module that does not import React, for example a store made with `zustand/vanilla` that a hook module wraps. This is a warning.",
    },
    CodeInfo {
        code: "KR8030",
        title: "Higher-order component cannot be resolved at build time",
        explanation: "`const Page = withX(Inner)` (or `export default withX(Inner)`) is compiled by inlining the component function that `withX` returns, with its parameters replaced by the arguments. That works when `withX` is a function in the project whose body holds only that returned component function. A wrapper imported from a package, or one with other statements around the returned function, cannot be inlined, so the component would render nothing; the build fails instead. Declare the wrapper in your source as `function withX(C) { return function Wrapped(props) { return <C {...props} /> } }`, or write the wrapped component out by hand.",
    },
    CodeInfo {
        code: "KR8031",
        title: "Prop of Activity, ViewTransition or SuspenseList is not supported",
        explanation: "`<Activity>` supports `mode=\"visible\"` and `mode=\"hidden\"`. `<ViewTransition>` supports `name`, `default`, `enter`, `exit`, `update` and `share` as strings, and ignores the event callbacks (`onEnter`, `onExit`, `onUpdate`, `onShare`). `<SuspenseList>` renders its children and ignores `revealOrder` and `tail`. Other props have no effect and are reported once per element. This is a warning: the children always render.",
    },
    CodeInfo {
        code: "KR8032",
        title: "innerHTML or textContent used together with children",
        explanation: "`<div innerHTML={html} />` sets the element's content to the HTML string (it is not escaped, like `dangerouslySetInnerHTML={{ __html: html }}`), and `<p textContent={text} />` sets it to plain text. Either prop replaces the element's content, so an element that also has children is ambiguous and the build fails. Remove the children or the prop.",
    },
    CodeInfo {
        code: "KR8301",
        title: "Render value keeps its first value",
        explanation: "React recomputes every value in a component body on each render. Krate compiles a body value that reads state, props, context or a custom hook result into a derived value that is recomputed when its inputs change. This value could not be compiled that way: it is reassigned inside a closure (an event handler or effect), or by a body statement that also writes another variable, or it is read between the statements that build it. It keeps the value it had when the component hydrated. Compute it in a single expression (const label = n > 1 ? \"items\" : \"item\"), or keep the changing value in state.",
    },
    CodeInfo {
        code: "KR8302",
        title: "Imported value is not available to hydration code",
        explanation: "Hydration code (an event handler, effect, derived value, text binding or a module-level initializer) uses a binding imported from another local module, and the compiler could not copy that module's declaration into the page's hydration script. Functions, classes, constants, lowered namespaces, namespace imports and JSON, ?raw and ?url imports are copied; npm packages are bundled for the browser. A binding created by a destructuring export, or one that only a side effect initializes, cannot be copied, so at runtime the name would be undefined. Export it as a function, class or plain const, or define it in the component's module.",
    },
    CodeInfo {
        code: "KR8310",
        title: "Environment variable is not exposed to client code",
        explanation: "Client code and statically rendered pages cannot read process.env or import.meta.env values: they are build and server-time only and are never written into HTML or JavaScript. The read yields undefined. Name the variable with the KRATE_PUBLIC_ prefix (KRATE_PUBLIC_API_URL), or list its prefix in envPrefix in krate.config.ts, to inline its value at build time, and make sure the value is defined in the .env files or the build environment; or read it in a server component, API route or server action instead. import.meta.env.MODE, DEV, PROD, BASE_URL and SSR are always available.",
    },
    CodeInfo {
        code: "KR8320",
        title: "Element type is not known at build time",
        explanation: "`<Tag>` where `Tag` is a variable (`const Tag = as || \"div\"`, a prop, a value read from state) is rendered as the element it names. The build resolves it when the variable folds to one tag name: a string constant, a prop the caller passes or its default, or a condition on those. This one does not, for example because it depends on a signal or on a value only known at request time, and the page would otherwise contain an empty placeholder instead of the element and its children, so the build fails. Pass the tag as a string the build can see, render each case as its own element (`{wide ? <section>...</section> : <div>...</div>}`), or move the component to a `*.runtime.tsx` file to choose the tag per request.",
    },
    CodeInfo {
        code: "KR8321",
        title: "Member tag does not resolve to a component",
        explanation: "`<ui.Button>` names the export `Button` of a namespace import (`import * as ui from \"./ui\"`), of a re-exported namespace (`export * as ui from \"./ui\"`), or a member of an object. The build follows namespace imports through barrel files (`export { Button } from \"./Button\"`, `export * from \"./Button\"`) to the function component the member names. This tag matched none: the module exports no such member, the member is not a function component (a string, a class that is not lowered, a value built at run time), or the object it reads from is not a namespace of project modules. Rendering nothing would drop the element and its children, so the build fails. Check the member's spelling and export, import the component by name, or declare it as a function.",
    },
    CodeInfo {
        code: "KR8322",
        title: "Module value changed by top-level code cannot be evaluated at build time",
        explanation: "A module-level value that later top-level code changes (`const items = []` followed by `for (...) items.push(x)`, an assignment, a property write, `Object.assign`, or a call to a function of the module that does one of these) is evaluated at build time by running that code in order. When a statement cannot be run there (it reads the browser, the clock, an imported function or anything else unknown), the value stays unknown rather than keeping its initial value. A component that hydrates reads it at run time. A component rendered at build time has no run time, so the build fails. Make the top-level code plain, compute the value in one expression, or move the reading component to one with client state.",
    },
    CodeInfo {
        code: "KR8323",
        title: "Children with client state rendered more than once",
        explanation: "A component that renders `{children}` in several places mounts one instance of the children for each place, and the build gives each instance its own hydration keys. That works for up to 8 placeholders written out in the component body. When the placeholder sits in a loop or an array callback (`items.map(() => <li>{children}</li>)`), or there are more than 8, the copies share one set of keys, so state, event handlers and bindings in the children only work for one of them. Render a component per item that owns its state, pass the data instead of children, or move the state up out of the children.",
    },
    CodeInfo {
        code: "KR8330",
        title: "CSS scope handle is read by code that runs in the browser",
        explanation: "A CSS scope handle (`const tab = createCSSChoice(...)`) is a build-time value: the compiler turns `tab.trigger()`, `tab.panel()`, `tab.close()` and `tab.current()` spreads into labels, panel classes and CSS, and nothing of the handle exists in the browser. Passing it as a prop works when the receiving component only uses those helpers in its JSX, at any depth. This component reads the handle some other way (in an event handler, an effect, a computed value or a call to another function), or it was passed to an external island, so the read would fail in the browser. Use the helpers in the JSX of the component that receives the handle, or pass the getter and setter values (`const [tab, setTab] = createCSSChoice(...)`) to a component with its own client state, or use createSignal.",
    },
    CodeInfo {
        code: "KR8331",
        title: "CSS signal value passed to a component that renders at build time",
        explanation: "The state of a CSS signal lives in the page (hidden inputs and :has() selectors), so no value exists at build time. A component without client state is rendered to static HTML during the build, which makes a CSS signal getter or setter passed to it unreadable: `props.tab()` has nothing to return. Pass the scope handle instead (`const tab = createCSSChoice(...)`, `<Child scope={tab} />`) and use `props.scope.current()`, `props.scope.panel()` or `props.scope.trigger()` in the child, or give the child its own state with createSignal.",
    },
    CodeInfo {
        code: "KR8350",
        title: "outDir would delete project sources",
        explanation: "The build empties outDir before it writes the site, and `krate clean` deletes it. An outDir that is, or contains, the project root, the pages directory or the public directory (`outDir: \"..\"`, `\".\"`, `\"src\"`) would delete the project's own files, so the build stops before anything is removed. Point outDir at a dedicated directory such as `dist`; a directory outside the project that holds none of your sources, such as `../site-dist`, is fine. Setting KRATE_ALLOW_UNSAFE_OUTDIR=1 skips this check.",
    },
    CodeInfo {
        code: "KR8351",
        title: "Trigger and content do not share a value",
        explanation: "`Dialog`, `Sheet`, `Popover`, `DropdownMenu` and the other widgets built on a CSS-signal scope connect a trigger to its content by `value`: `<Dialog.Trigger value=\"a\">` opens `<Dialog.Content value=\"a\">`. A trigger and a content that both leave `value` off are paired with each other (the value is `on`). This one has no value, but the widget has no part without a value to answer it (every content has a value, or every trigger does), so it would never open or show anything. Give the trigger and the content the same `value`, or remove it from both.",
    },
    CodeInfo {
        code: "KR8352",
        title: "Value needed at build time is unknown",
        explanation: "A component without state (no createSignal, useState or other hook that holds state) is rendered to static HTML while the site is built, so every value it renders has to be known then: a prop, a local variable, or a module constant. This expression is none of those, for example it names an identifier that is not defined where the component renders (`unresolved identifier x`), reads the clock or the browser, or calls a function the build cannot run. A constant that holds JSX (an array of sections whose `body` is a fragment) is known, and so is JSX passed as a prop: both are rendered to HTML at build time. There is no run time to fall back on, so the build fails instead of printing a guess. Define or import the name, pass the value as a prop, or give the component state so it hydrates in the browser. A value that differs per request belongs in a `*.runtime.tsx` component.",
    },
    CodeInfo {
        code: "KR8353",
        title: "Head value cannot be evaluated at build time",
        explanation: "Tags inside `<Head>` (and `<title>`, `<meta>` and `<link>` rendered on their own) are written into the static HTML so crawlers and link previews see them. A call to an imported helper is evaluated at build time when it is plain code: string and template work, JSON, `URL`, `encodeURIComponent`, and calls to other functions of your project. This value is none of those (it reads the browser, the clock, `process.env`, an object built by a class, or something else the build cannot run), so the tag would only be completed in the browser and crawlers would see it empty. Compute it from plain values, pass it as a prop, or move the tag to a page whose metadata comes from `generateMetadata`.",
    },
    CodeInfo {
        code: "KR8354",
        title: "Component with state in a prop is rendered twice",
        explanation: "A prop that holds JSX with a component that has state (`slot={<Probe />}`, where Probe uses createSignal or useState) is one component instance. The receiving component reads the prop in more than one place, but the instance can only be mounted in one of them, so the other copy shows the server markup without ever hydrating. Render the prop in one place, or give each place its own element (a separate prop for each place).",
    },
    CodeInfo {
        code: "KR8355",
        title: "Route source uses a regex feature Go cannot run",
        explanation: "The `source` of a redirect, rewrite or header rule, or the `value` of one of its `has` or `missing` conditions, uses a regular-expression feature that Go's RE2 engine does not have: lookbehind, a backreference, or a lookahead that is not the start of a parameter pattern. Krate refuses to load the config rather than keep a rule that never matches. A leading negative lookahead inside a parameter, such as `/store/:slug((?!compare$)[^/]+)`, is supported. Otherwise rewrite the pattern without the feature, or handle the request in `middleware.ts`. This is an error.",
    },
    CodeInfo {
        code: "KR8356",
        title: "Build-time evaluation of a statement stopped",
        explanation: "The build runs the statements of a component body that build up a value (loops, `switch`, `try`, labelled blocks, `push`, `splice`, `sort`, `Map.set` and so on) so the result is rendered into the page. This statement uses a construct the build cannot run, or ran past the limit of 100000 loop iterations per component, so the value it builds is left to the browser (the markup is empty until the page hydrates, or the build reports KR8352 for a component without state). The message names the statement and the reason. Rewrite the statement with plain loops, array methods, `Map` and `Set` over props, locals and module constants, or compute the value in one expression. A value that depends on state, such as a signal, is expected to be computed in the browser and does not produce this warning.",
    },
    CodeInfo {
        code: "KR8357",
        title: "Client component prop reads a build-time-only value",
        explanation: "A component without state (no `\"use client\"`, no signals or handlers) is rendered at build time and sends no code to the browser. When it renders a client component, the props it passes are written into the page's hydration script, so they must be values the build can determine, such as literals, module constants, or its own props when the caller passes literal values. This prop reads one of that component's params or locals whose value the build could not determine, so the client component receives `undefined` for it after hydration (the server-rendered markup is unaffected). Pass a value known at build time, or mark the component that computes the value `\"use client\"` so the computation runs in the browser too.",
    },
    CodeInfo {
        code: "KR8358",
        title: "Locale formatting cannot run at build time",
        explanation: "A component without state is rendered at build time, but the build models only the en-US locale: dates in the UTC time zone (`toLocaleDateString`, `toLocaleTimeString`, `toLocaleString`) and numbers (`toLocaleString(\"en-US\")` and `Intl.NumberFormat(\"en-US\")`, see Dates and times at build time). This value uses another locale or time zone, a number format without a locale or with other options, `localeCompare`, or another part of `Intl` (`Intl.DateTimeFormat`, ...), so the build cannot compute it: the markup is empty until the page hydrates, and the page ships the runtime only to fill it in. Format with values the build evaluates (`toISOString()`, the `getUTC*` methods, `toLocaleDateString(\"en-US\", { timeZone: \"UTC\" })`, or a table of names), or pass the formatted text as a prop.",
    },
    CodeInfo {
        code: "KR8359",
        title: "JSX attribute given more than once",
        explanation: "An element or component has the same attribute twice (`<div class=\"a\" class=\"b\">`). As in React, where JSX attributes become the keys of one props object, the last one wins and the earlier ones are dropped from the output. TypeScript reports this as error TS17001. Remove the attribute that should not apply, or merge the values into one attribute. A spread (`{...props}`) that sets the same name is not reported: overriding a spread is intended.",
    },
    CodeInfo {
        code: "KR8360",
        title: "Component state resets when the condition flips",
        explanation: "`cond ? <Form mode=\"edit\" /> : <Form mode=\"new\" />` renders the same component type at the same position. React keeps that instance when `cond` flips, so its state, effects and refs survive, and Krate does the same by lowering the pair to one element with conditional props (`<Form mode={cond ? \"edit\" : \"new\"} />`). A few shapes cannot be lowered that way: a render-prop function as children, a spread whose position differs between the branches, a `ref` that differs, a condition with side effects, a lazy component, or an external island. For those the branch that is shown is mounted and the other is unmounted, so flipping the condition restarts the component with fresh state and runs its cleanups and mount effects again. Render one element and pass the differing values as props, make both branches the same shape, or give the branches different `key` props when the restart is what you want (different keys never warn).",
    },
    CodeInfo {
        code: "KR8361",
        title: "Boolean attribute set to an empty string",
        explanation: "A boolean HTML attribute (`inert`, `hidden`, `disabled`, `open`, ...) is given the empty string, written directly (`inert=\"\"`) or through an object spread (`{...{ inert: \"\" }}`). As in React 19, a boolean attribute is set from the truthiness of its value, and an empty string is false, so the attribute is left out of the HTML. Write the bare attribute or `={true}` to set it, or `={false}` to leave it out.",
    },
    CodeInfo {
        code: "KR8362",
        title: "Component changes module state while rendering",
        explanation: "A component assigns to or increments a module-level `let` or `var` in its body (`var seq = 0; function Item() { const id = \"i-\" + ++seq; ... }`). The build renders each instance on its own, starting from the module's initial values, so the instances do not see each other's changes (every `Item` gets `i-1`), and a component that hydrates counts again in the browser, so the two can disagree. Rendering should not change module state, as in React. For an id that is unique per instance use `useId()`; otherwise derive the value from props, or change the variable in an event handler or effect, which are not reported.",
    },
    CodeInfo {
        code: "KR8601",
        title: "Unsupported page segment export value",
        explanation: "Krate reads the Next.js-style page exports `export const revalidate` (a constant number of seconds, 0 for per-request rendering, or false to cache indefinitely) and `export const dynamic` (\"auto\", \"force-dynamic\", \"force-static\" or \"error\") at build time. The value could not be read statically or is not one of the supported values, so it is ignored. Write a literal value. The same code covers `export const maxDuration` in an API route, which must be a constant positive whole number of seconds (at most 3600); otherwise the route keeps the default API timeout.",
    },
    CodeInfo {
        code: "KR8602",
        title: "Static page reads revalidating data",
        explanation: "The page reads data with cache tags, a revalidate window or `cache: \"no-store\"`, but it is rendered statically (it is pinned with `dynamic = \"force-static\"`, `revalidate = false`, or the project uses `output: \"static\"`). Static HTML is baked once at build time: revalidateTag, revalidatePath and revalidate windows cannot refresh it. Remove the static pin or export `revalidate = N` so the page is served with ISR.",
    },
    CodeInfo {
        code: "KR8603",
        title: "revalidatePath targets a static page",
        explanation: "A revalidatePath() call names a route that is rendered statically (SSG). The page's HTML is a file baked at build time, so revalidation cannot rebuild it: at runtime the call reports the route under `skipped` and logs a warning. Make the target page ISR (`export const revalidate = N`) or SSR (`export const dynamic = \"force-dynamic\"`), or rebuild the site to refresh it.",
    },
    CodeInfo {
        code: "KR8604",
        title: "forbidden() or unauthorized() never runs per request",
        explanation: "forbidden() and unauthorized() answer one request with a 403 or 401 page, so they only work in code that runs on every request: a page rendered with ssr, isr or streaming, an async server component, a server action or an API route. This call sits in a statically built page, or in a layout (layouts are baked into the shell at build time), so it never runs and the page is served to everyone. Make the page request-time (`export const dynamic = \"force-dynamic\"`), or call the function from an async server component that the page renders.",
    },
    CodeInfo {
        code: "KR8605",
        title: "next/cache API or \"use cache\" Krate does not implement",
        explanation: "`cacheLife`, `cacheTag`, `updateTag` and `refresh` from `next/cache` have no Krate equivalent, so importing one is a build error that names the file and the import (the alternative is bundling the real `next` package, which fails inside it). The `\"use cache\"` directive is not implemented either: the function still runs, on every render instead of being cached, so it is a warning. Replace them with `export const revalidate` on the page, the `revalidate` and `tags` options of `fetch`, or `unstable_cache(fn, keys, { revalidate, tags })`.",
    },
    CodeInfo {
        code: "KR8606",
        title: "Pages Router data export is never called",
        explanation: "`getStaticProps`, `getStaticPaths`, `getServerSideProps` and `getInitialProps` are Next.js Pages Router data functions. Krate does not call them, so the page component renders without the props they would have returned, which usually shows as an empty list or a TypeError such as `Cannot read properties of undefined` when the page builds. Fetch the data in the page itself: make the default export `async` and read the data there (add `export const revalidate = 60` for ISR, or `export const dynamic = \"force-dynamic\"` to render per request), and replace `getStaticPaths` with `export function generateStaticParams()`. This is a warning.",
    },
    CodeInfo {
        code: "KR8701",
        title: "3D scene runs on the runtime path",
        explanation: "The compiler turns the JSX scene of an @krate/3d `<Canvas>` into direct Filament engine calls: static transforms are flattened into world matrices, identical meshes become instances, and reactive props become typed-array writes. A scene it cannot fully analyse (spread props, unknown components, dynamic tag names, a reactive `<group>` transform, a `<For>` over a signal, a reactive geometry argument, or a non-static shader string) is left as written and mounted by the runtime component path, which creates the same Filament objects in the browser without those optimisations. The message names the construct. This is a warning, not an error: the scene still renders. Remove the construct or hoist static values into module-level constants to get the compiled path.",
    },
    CodeInfo {
        code: "KR8702",
        title: "3D engine files are not available",
        explanation: "An @krate/3d scene loads the Filament engine in the browser. The build does not bundle it: it copies filament.js and filament.wasm from the app's `filament` package into dist/assets/3d/ and tells the scene where they are, so the engine never goes through a bundler. When the `filament` package cannot be found from the project root, or its version does not match the Filament release the packaged materials were built for, the build warns and the scene cannot start in the browser. Install it with `npm install filament` (version 1.53.4 for this release of @krate/3d).",
    },
    CodeInfo {
        code: "KR8801",
        title: "Image source cannot be used",
        explanation: "An `<Image>` is optimised while the site is built, so its src must name an image file that exists (a path starting with / is relative to the public directory) and can be decoded. Krate reports the problem as a build error instead of shipping a broken image. Fix the path or the file.",
    },
    CodeInfo {
        code: "KR8802",
        title: "Remote image host is not allowed",
        explanation: "A remote `<Image src=\"https://...\">` is only passed through when its host matches images.remotePatterns in krate.config.ts. Add the host to the allow list, or download the file into the public directory.",
    },
    CodeInfo {
        code: "KR8803",
        title: "Image prop must be known at build time",
        explanation: "An `<Image>` generates its variants during the build, so src, width, height, quality and priority must be literals (or consts initialised with literals) by the time the page is rendered. A value that only exists in the browser (state, fetched data) cannot be used; render a plain <img> for it. An imported image works, and so does a wrapper component that passes these props through to <Image> (`<Image {...props}/>`) when each call site passes a build-time value. alt, sizes and className may be expressions.",
    },
    CodeInfo {
        code: "KR8804",
        title: "Image has no alt text",
        explanation: "An `<Image>` without an alt attribute is announced by screen readers by its file name. Add a description, or alt=\"\" when the image is purely decorative. This is a warning.",
    },
    CodeInfo {
        code: "KR8810",
        title: "Content collection is shipped to the browser",
        explanation: "A `getCollection(\"name\")` chain is normally evaluated while the site is built and only its result is rendered. When the chain depends on a value that only exists in the browser (a signal, an event), the collection has to be evaluated there, so its entries are copied into the page script. The warning names how many entries and about how many bytes are shipped. Krate ships only the fields the page mentions (the body and rendered html only when referenced), but every entry in the collection, drafts included, is still included. Filter with build-time values, or compute the list on the server. A lookup keyed by the route param of a `[slug]` page folds to that page's entry, whether it is written inline, through a `const posts = getCollection(...)`, with the params destructured, or in a module-level helper that only returns the chain; the fallback page of the route carries only the entries that have no generated page. This is a warning.",
    },
    CodeInfo {
        code: "KR8820",
        title: "Component option value must be a literal",
        explanation: "Tabs, Accordion and the other zero-JS components turn each part's value into CSS while the site is built, so every `value` on their parts must be a string literal in the source. A value read from data (for example `value={item.id}` inside `items.map(...)`) cannot be enumerated: the panels for that value get no show/hide rules, defaultValue is ignored and every panel stays visible. Write the values out, or use `<Select>`/a `createSignal` based component for data-driven options. This is a warning.",
    },
    CodeInfo {
        code: "KR8840",
        title: "Icon cannot be resolved",
        explanation: "An `<Icon name=\"...\">` is compiled to inline SVG while the site is built. A name without a colon is a local icon and must exist as `icons/<name>.svg` in the project; `set:name` (for example `lucide:home`) is fetched from the Iconify API and cached under `.krate/cache/icons`. When neither works the build fails and names the file or lookup that failed, instead of putting an error message in the page. Fix the name, add the file, or pre-populate the cache for offline builds. This is an error.",
    },
    CodeInfo {
        code: "KR9001",
        title: "Conflicting segment pages",
        explanation: "Two files define the same role for one URL directory: 404.tsx and not-found.tsx, error.tsx and 500.tsx, or the same file name in two route groups that resolve to one directory. Krate cannot tell which one to use. Keep one file per role in a directory.",
    },
    CodeInfo {
        code: "KR9002",
        title: "Segment page in an unsupported directory",
        explanation: "404.tsx, not-found.tsx, error.tsx and 500.tsx are per-directory segment pages. They cannot live inside a parallel-route @slot or an intercepting (.)route directory, because those render inside their parent's layout. Move the file to the parent route directory.",
    },
    CodeInfo {
        code: "KR9003",
        title: "Error page ignores request-time rendering",
        explanation: "An error page (error.tsx, 500.tsx) answers while the app is failing, so it is prerendered once and never depends on the renderer. A request-time mode (ssr, isr, streaming, runtime components, async server components) on it is ignored. Read request data in the page's client code. A not-found, forbidden or unauthorized page (404.tsx, 403.tsx, 401.tsx) can render per request instead.",
    },
];
