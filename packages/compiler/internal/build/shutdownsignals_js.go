//go:build js

package build

import (
	"os"
	"syscall"
)

// shutdownSignals on js/wasm (the in-browser playground): syscall has no SIGHUP.
var shutdownSignals = []os.Signal{os.Interrupt, syscall.SIGTERM}
