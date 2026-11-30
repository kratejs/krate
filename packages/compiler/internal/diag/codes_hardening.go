package diag

// KR835x: build hardening checks that turn a silent mistake into an error.
const (
	// CodeUnsafeOutDir: an outDir that is, or contains, the project's sources.
	CodeUnsafeOutDir Code = "KR8350"
	// CodeScopePartUnpaired: a trigger or content of a CSS-signal widget
	// whose value no counterpart answers.
	CodeScopePartUnpaired Code = "KR8351"
	// CodeBuildTimeUnknown: a value a build-time rendered component needs but
	// the build cannot determine.
	CodeBuildTimeUnknown Code = "KR8352"
	// CodeHeadValueDeferred: a <Head> value the build could not evaluate.
	CodeHeadValueDeferred Code = "KR8353"
	// CodeJSXPropRenderedTwice: a JSX prop holding a component with state that
	// the receiving component renders in more than one place.
	CodeJSXPropRenderedTwice Code = "KR8354"
	// CodeRouteSourceUnsupported: a redirect, rewrite or header source (or a
	// has/missing value) that uses a regex feature Go cannot run.
	CodeRouteSourceUnsupported Code = "KR8355"
	// CodeFoldGaveUp: a statement in a component body that builds up a value
	// the build could not run, for a reason the author can change.
	CodeFoldGaveUp Code = "KR8356"
	// CodeBuildTimePropUnknown: a client component prop that reads a value of
	// a build-time rendered component the build cannot determine.
	CodeBuildTimePropUnknown Code = "KR8357"
	// CodeLocaleAtBuildTime: a value of a component without state that formats
	// with Intl or a locale the build does not model.
	CodeLocaleAtBuildTime Code = "KR8358"
	// CodeDuplicateJSXAttr: a JSX element with the same attribute twice.
	CodeDuplicateJSXAttr Code = "KR8359"
	// CodeEmptyBooleanAttr: a boolean HTML attribute set to "".
	CodeEmptyBooleanAttr Code = "KR8361"
	// CodeRenderModuleState: a component that changes a module variable
	// while it renders.
	CodeRenderModuleState Code = "KR8362"
)

func init() {
	Register(
		CodeInfo{
			Code:  CodeRenderModuleState,
			Title: "Component changes module state while rendering",
			Explanation: "A component assigns to or increments a module-level `let` or `var` in its body " +
				"(`var seq = 0; function Item() { const id = \"i-\" + ++seq; ... }`). The build renders each instance " +
				"on its own, starting from the module's initial values, so the instances do not see each other's " +
				"changes (every `Item` gets `i-1`), and a component that hydrates counts again in the browser, so " +
				"the two can disagree. Rendering should not change module state, as in React. For an id that is " +
				"unique per instance use `useId()`; otherwise derive the value from props, or change the variable " +
				"in an event handler or effect, which are not reported.",
		},
		CodeInfo{
			Code:  CodeEmptyBooleanAttr,
			Title: "Boolean attribute set to an empty string",
			Explanation: "A boolean HTML attribute (`inert`, `hidden`, `disabled`, `open`, ...) is given the empty " +
				"string, written directly (`inert=\"\"`) or through an object spread (`{...{ inert: \"\" }}`). As in " +
				"React 19, a boolean attribute is set from the truthiness of its value, and an empty string is false, " +
				"so the attribute is left out of the HTML. Write the bare attribute or `={true}` to set it, or " +
				"`={false}` to leave it out.",
		},
		CodeInfo{
			Code:  CodeDuplicateJSXAttr,
			Title: "JSX attribute given more than once",
			Explanation: "An element or component has the same attribute twice (`<div class=\"a\" class=\"b\">`). " +
				"As in React, where JSX attributes become the keys of one props object, the last one wins and the " +
				"earlier ones are dropped from the output. TypeScript reports this as error TS17001. Remove the " +
				"attribute that should not apply, or merge the values into one attribute. A spread " +
				"(`{...props}`) that sets the same name is not reported: overriding a spread is intended.",
		},
		CodeInfo{
			Code:  CodeLocaleAtBuildTime,
			Title: "Locale formatting cannot run at build time",
			Explanation: "A component without state is rendered at build time, but the build has no `Intl` and models " +
				"only the en-US locale in the UTC time zone for `toLocaleDateString`, `toLocaleTimeString` and " +
				"`toLocaleString` (see Dates and times at build time). This value uses `Intl` (`Intl.DateTimeFormat`, " +
				"`Intl.NumberFormat`, ...), another locale or time zone, `localeCompare`, or a number's " +
				"`toLocaleString`, so the build cannot compute it: the markup is empty until the page hydrates, and " +
				"the page ships the runtime only to fill it in. Format with values the build evaluates " +
				"(`toISOString()`, the `getUTC*` methods, `toLocaleDateString(\"en-US\", { timeZone: \"UTC\" })`, " +
				"or a table of names), or pass the formatted text as a prop.",
		},
		CodeInfo{
			Code:  CodeBuildTimePropUnknown,
			Title: "Client component prop reads a build-time-only value",
			Explanation: "A component without state (no `\"use client\"`, no signals or handlers) is rendered at build " +
				"time and sends no code to the browser. When it renders a client component, the props it passes are " +
				"written into the page's hydration script, so they must be values the build can determine, such as " +
				"literals, module constants, or its own props when the caller passes literal values. This prop reads " +
				"one of that component's params or locals whose value the build could not determine, so the client " +
				"component receives `undefined` for it after hydration (the server-rendered markup is unaffected). " +
				"Pass a value known at build time, or mark the component that computes the value `\"use client\"` " +
				"so the computation runs in the browser too.",
		},
		CodeInfo{
			Code:  CodeFoldGaveUp,
			Title: "Build-time evaluation of a statement stopped",
			Explanation: "The build runs the statements of a component body that build up a value (loops, `switch`, " +
				"`try`, labelled blocks, `push`, `splice`, `sort`, `Map.set` and so on) so the result is rendered into " +
				"the page. This statement uses a construct the build cannot run, or ran past the limit of 100000 loop " +
				"iterations per component, so the value it builds is left to the browser (the markup is empty until the " +
				"page hydrates, or the build reports KR8352 for a component without state). The message names the " +
				"statement and the reason. Rewrite the statement with plain loops, array methods, `Map` and `Set` over " +
				"props, locals and module constants, or compute the value in one expression. A value that depends on " +
				"state, such as a signal, is expected to be computed in the browser and does not produce this warning.",
		},
		CodeInfo{
			Code:  CodeRouteSourceUnsupported,
			Title: "Route source uses a regex feature Go cannot run",
			Explanation: "The `source` of a redirect, rewrite or header rule, or the `value` of one of its `has` or `missing` " +
				"conditions, uses a regular-expression feature that Go's RE2 engine does not have: lookbehind, a " +
				"backreference, or a lookahead that is not the start of a parameter pattern. Krate refuses to load the " +
				"config rather than keep a rule that never matches. A leading negative lookahead inside a parameter, " +
				"such as `/store/:slug((?!compare$)[^/]+)`, is supported. Otherwise rewrite the pattern without the " +
				"feature, or handle the request in `middleware.ts`. This is an error.",
		},
		CodeInfo{
			Code:  CodeUnsafeOutDir,
			Title: "outDir would delete project sources",
			Explanation: "The build empties outDir before it writes the site, and `krate clean` deletes it. An outDir " +
				"that is, or contains, the project root, the pages directory or the public directory (`outDir: \"..\"`, " +
				"`\".\"`, `\"src\"`) would delete the project's own files, so the build stops before anything is " +
				"removed. Point outDir at a dedicated directory such as `dist`; a directory outside the project that " +
				"holds none of your sources, such as `../site-dist`, is fine. Setting KRATE_ALLOW_UNSAFE_OUTDIR=1 " +
				"skips this check.",
		},
		CodeInfo{
			Code:  CodeScopePartUnpaired,
			Title: "Trigger and content do not share a value",
			Explanation: "`Dialog`, `Sheet`, `Popover`, `DropdownMenu` and the other widgets built on a CSS-signal " +
				"scope connect a trigger to its content by `value`: `<Dialog.Trigger value=\"a\">` opens " +
				"`<Dialog.Content value=\"a\">`. A trigger and a content that both leave `value` off are paired " +
				"with each other (the value is `on`). This one has no value, but the widget has no part without a " +
				"value to answer it (every content has a value, or every trigger does), so it would never open or " +
				"show anything. Give the trigger and the content the same `value`, or remove it from both.",
		},
		CodeInfo{
			Code:  CodeBuildTimeUnknown,
			Title: "Value needed at build time is unknown",
			Explanation: "A component without state (no createSignal, useState or other hook that holds state) is " +
				"rendered to static HTML while the site is built, so every value it renders has to be known " +
				"then: a prop, a local variable, or a module constant. This expression is none of those, for " +
				"example it names an identifier that is not defined where the component renders (`unresolved " +
				"identifier x`), reads the clock or the browser, or calls a function the build cannot run. A " +
				"constant that holds JSX (an array of sections whose `body` is a fragment) is known, and so is " +
				"JSX passed as a prop: both are rendered to HTML at build time. There " +
				"is no run time to fall back on, so the build fails instead of printing a guess. Define or import " +
				"the name, pass the value as a prop, or give the component state so it hydrates in the browser. " +
				"A value that differs per request belongs in a `*.runtime.tsx` component.",
		},
		CodeInfo{
			Code:  CodeHeadValueDeferred,
			Title: "Head value cannot be evaluated at build time",
			Explanation: "Tags inside `<Head>` (and `<title>`, `<meta>` and `<link>` rendered on their own) are " +
				"written into the static HTML so crawlers and link previews see them. A call to an imported helper " +
				"is evaluated at build time when it is plain code: string and template work, JSON, `URL`, " +
				"`encodeURIComponent`, and calls to other functions of your project. This value is none of those " +
				"(it reads the browser, the clock, `process.env`, an object built by a class, or something else " +
				"the build cannot run), so the tag would only be completed in the browser and crawlers would " +
				"see it empty. Compute it from plain values, pass it as a prop, or move the tag to a page whose " +
				"metadata comes from `generateMetadata`.",
		},
		CodeInfo{
			Code:  CodeJSXPropRenderedTwice,
			Title: "Component with state in a prop is rendered twice",
			Explanation: "A prop that holds JSX with a component that has state (`slot={<Probe />}`, where Probe uses " +
				"createSignal or useState) is one component instance. The receiving component reads the prop in more " +
				"than one place, but the instance can only be mounted in one of them, so the other copy shows the " +
				"server markup without ever hydrating. Render the prop in one place, or give each place its own " +
				"element (a separate prop for each place).",
		},
	)
}
