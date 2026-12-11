package build

import (
	"context"
	"os"
	"testing"
	"time"
)

// serveInProcess runs an in-process server (ServeContext or ServeDevContext
// called with the context it is given) and stops it at test cleanup by
// cancelling that context, which shuts the server down as SIGTERM would
// without touching any other server of the test binary. The returned channel
// receives the server's result.
func serveInProcess(t *testing.T, run func(ctx context.Context) error) <-chan error {
	t.Helper()
	ctx, stop := context.WithCancel(context.Background())
	errCh := make(chan error, 1)
	done := make(chan struct{})
	go func() {
		defer close(done)
		errCh <- run(ctx)
	}()
	t.Cleanup(func() {
		stop()
		select {
		case <-done:
		case <-time.After(15 * time.Second):
			t.Logf("in-process server did not stop within 15s")
		}
	})
	return errCh
}

// captureServeErrors collects what in-process servers print through eprintf
// from now until the test ends. The writer is process-wide, so a test that
// calls it must not run in parallel.
func captureServeErrors(t *testing.T) func() string {
	t.Helper()
	var buf syncBuffer
	SetErrOutput(&buf)
	t.Cleanup(func() { SetErrOutput(os.Stderr) })
	return buf.String
}

func TestAwaitForcedExitFoldsDuplicateSignals(t *testing.T) {
	sigCh := make(chan os.Signal, 4)
	done := make(chan struct{})
	res := make(chan bool, 1)

	// A duplicate right after the first signal is not a second signal.
	go func() { res <- awaitForcedExit(sigCh, done, time.Now()) }()
	sigCh <- os.Interrupt
	select {
	case <-res:
		t.Fatal("a duplicate inside the window forced an exit")
	case <-time.After(50 * time.Millisecond):
	}
	close(done)
	if <-res {
		t.Fatal("awaitForcedExit reported a forced exit after done closed")
	}

	// A signal after the window forces the exit.
	if !awaitForcedExit(chanWith(os.Interrupt), make(chan struct{}), time.Now().Add(-time.Second)) {
		t.Fatal("a later second signal did not force an exit")
	}

	// A shutdown started without a signal needs two.
	two := make(chan os.Signal, 2)
	two <- os.Interrupt
	go func() {
		time.Sleep(duplicateSignalWindow + 50*time.Millisecond)
		two <- os.Interrupt
	}()
	if !awaitForcedExit(two, make(chan struct{}), time.Time{}) {
		t.Fatal("two signals did not force an exit")
	}
}

func chanWith(sig os.Signal) chan os.Signal {
	ch := make(chan os.Signal, 1)
	ch <- sig
	return ch
}
