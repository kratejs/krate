package diag

// Embedded API runtime (KR716x, part of the KR7xxx server range).
const (
	// CodeAPIRuntimeUnsupported: an API route or middleware references a Web
	// API or Node global the embedded QuickJS runtime does not provide.
	CodeAPIRuntimeUnsupported Code = "KR7160"
	// CodeAPIRuntimeEmbeddedDefault: a production build has JS/TS API routes
	// running on the default embedded QuickJS runtime while Node or Bun is on PATH.
	CodeAPIRuntimeEmbeddedDefault Code = "KR7161"
)

func init() {
	Register(CodeInfo{
		Code:  CodeAPIRuntimeUnsupported,
		Title: "API not supported by the embedded API runtime",
		Explanation: "API routes and middleware run in Krate's embedded QuickJS runtime unless `ssr.apiRuntime` " +
			"(or `ssr.middlewareRuntime`) selects `\"node\"`, `\"bun\"` or `\"deno\"`. The build scans the " +
			"modules each route or middleware bundles and finds globals that runtime lacks, such as " +
			"`Buffer`, `__dirname`, `process.cwd`, `TransformStream` or `WebSocket`. Only global " +
			"references count: an import or local variable of the same name, a `typeof X` check and code " +
			"guarded by one are not reported. When `ssr.apiRuntime` (or `ssr.middlewareRuntime`) is unset, " +
			"an API route or middleware whose bundled modules use such a global is served by the Node " +
			"sidecar instead, and the build prints one line naming the first use. The diagnostic is " +
			"therefore a warning for a use that the build cannot move (a scan that is incomplete, or a " +
			"middleware with `ssr.middlewareRuntime: \"quickjs\"`) and an error when the embedded runtime " +
			"was requested explicitly (`ssr.apiRuntime: \"quickjs\"`, or `export const runtime = \"edge\"` " +
			"in the route), because the route would fail at run time with a `NotSupportedError` carrying " +
			"the same code. In a dependency of an explicitly embedded route the report stays a warning, once per package " +
			"and API, since libraries often detect features before using them. A route that imports a " +
			"`node:` builtin, or exports `runtime = \"nodejs\"`, is served by Node and is not scanned. The " +
			"full list is in the [API runtime compatibility](/docs/reference/api-runtime-compat/) reference.",
	})
	Register(CodeInfo{
		Code:  CodeAPIRuntimeEmbeddedDefault,
		Title: "API routes run on the default embedded runtime",
		Explanation: "When `ssr.apiRuntime` is unset, `krate serve` runs JS/TS API routes that do not require " +
			"Node in Krate's embedded QuickJS runtime. That keeps a single binary with no Node process, " +
			"and serves one request at a time by default (`ssr.apiWorkers` defaults to 1, and QuickJS " +
			"serializes its allocator process-wide). During a production build targeting `docker` or " +
			"when `ssr.apiWorkers` or `ssr.nodeWorkers` is set above 1, if at least one route stays on " +
			"the embedded runtime and `node` or `bun` is on `PATH`, the build prints this warning once. " +
			"For higher throughput when the server has Node or Bun, set `ssr.apiRuntime: \"node\"` " +
			"(or `\"bun\"`) in `krate.config.ts`. To keep the embedded runtime and silence this warning, " +
			"set `ssr.apiRuntime: \"quickjs\"` explicitly. " +
			"See [API Routes](/docs/features/api-routes/#runtime-model-and-performance).",
	})
}
