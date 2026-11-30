//go:build !js

package build

import (
	"os"
	"syscall"
)

// shutdownSignals stop the server gracefully. SIGHUP (terminal closed, or a
// supervisor) would otherwise kill the process without stopping its sidecars.
var shutdownSignals = []os.Signal{os.Interrupt, syscall.SIGTERM, syscall.SIGHUP}
