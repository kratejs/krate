package resolver

import "strings"

// nodeBuiltins are the Node built-in modules that resolve from a bare
// specifier. Prefix-only modules (node:test, node:sqlite, node:sea) are left
// out: a bare `test` is an npm package.
var nodeBuiltins = map[string]bool{
	"assert": true, "assert/strict": true, "async_hooks": true, "buffer": true, "child_process": true,
	"cluster": true, "console": true, "constants": true, "crypto": true, "dgram": true,
	"diagnostics_channel": true, "dns": true, "dns/promises": true, "domain": true, "events": true,
	"fs": true, "fs/promises": true, "http": true, "http2": true, "https": true, "inspector": true,
	"inspector/promises": true, "module": true, "net": true, "os": true, "path": true, "path/posix": true,
	"path/win32": true, "perf_hooks": true, "process": true, "punycode": true, "querystring": true,
	"readline": true, "readline/promises": true, "repl": true, "stream": true, "stream/consumers": true,
	"stream/promises": true, "stream/web": true, "string_decoder": true, "sys": true, "timers": true,
	"timers/promises": true, "tls": true, "trace_events": true, "tty": true, "url": true, "util": true,
	"util/types": true, "v8": true, "vm": true, "wasi": true, "worker_threads": true, "zlib": true,
}

// IsNodeBuiltin reports whether spec names a Node built-in module, either as
// node:<name> or as the bare name Node also accepts (crypto, fs/promises).
func IsNodeBuiltin(spec string) bool {
	if strings.HasPrefix(spec, "node:") {
		return len(spec) > len("node:")
	}
	return nodeBuiltins[spec]
}
