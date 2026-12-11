//go:build !windows

package build

import (
	"bytes"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"strconv"
	"syscall"
	"testing"
	"time"
)

// TestServeGracefulShutdownDrains starts a slow API request, signals the
// server mid-flight and requires the request to complete and Serve to return
// nil (clean exit).
func TestServeGracefulShutdownDrains(t *testing.T) {
	e2eEnv(t)
	b, root := buildW5(t)
	port := freePort(t)
	b.Cfg.Server.Port = port
	errCh := make(chan error, 1)
	go func() { errCh <- Serve(root, b.Cfg, time.Now()) }()
	base := fmt.Sprintf("http://127.0.0.1:%d", port)
	deadline := time.Now().Add(30 * time.Second)
	for {
		resp, err := http.Get(base + "/healthz")
		if err == nil {
			resp.Body.Close()
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("server did not start")
		}
		time.Sleep(100 * time.Millisecond)
	}
	type result struct {
		status int
		body   string
		err    error
	}
	got := make(chan result, 1)
	go func() {
		resp, err := http.Get(base + "/api/slow")
		if err != nil {
			got <- result{err: err}
			return
		}
		defer resp.Body.Close()
		data, _ := io.ReadAll(resp.Body)
		got <- result{status: resp.StatusCode, body: string(data)}
	}()
	time.Sleep(700 * time.Millisecond)
	_ = syscall.Kill(os.Getpid(), syscall.SIGTERM)
	select {
	case r := <-got:
		if r.err != nil || r.status != 200 || r.body != "finished" {
			t.Fatalf("in-flight request was not drained: %+v", r)
		}
	case <-time.After(20 * time.Second):
		t.Fatal("slow request never finished")
	}
	select {
	case err := <-errCh:
		if err != nil {
			t.Fatalf("Serve returned %v after a clean shutdown, want nil", err)
		}
	case <-time.After(20 * time.Second):
		t.Fatal("Serve did not return after shutdown")
	}
}

// serveHangupChildPort tells a re-executed test binary to run the Serve half
// of TestServeHangupWithDuplicateIsGraceful on that port.
const serveHangupChildPort = "KRATE_TEST_SERVE_HANGUP_PORT"

// TestServeHangupWithDuplicateIsGraceful sends SIGHUP twice in quick
// succession, as a terminal plus the npm wrapper forwarding it do. Serve must
// treat that as one request and shut down cleanly: SIGHUP used to kill the
// process outright and a duplicate used to force os.Exit, both skipping the
// sidecar shutdown. Serve runs in a child test process, so a SIGHUP that lands
// after Serve stopped catching it cannot kill this test binary.
func TestServeHangupWithDuplicateIsGraceful(t *testing.T) {
	if port := os.Getenv(serveHangupChildPort); port != "" {
		serveHangupChild(t, port)
		return
	}
	e2eEnv(t)
	port := freePort(t)
	cmd := exec.Command(os.Args[0], "-test.run=^TestServeHangupWithDuplicateIsGraceful$", "-test.count=1", "-test.timeout=3m")
	cmd.Env = append(os.Environ(), serveHangupChildPort+"="+strconv.Itoa(port))
	var out bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &out
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	var waitErr error
	done := make(chan struct{})
	go func() { waitErr = cmd.Wait(); close(done) }()
	t.Cleanup(func() {
		select {
		case <-done:
		default:
			_ = cmd.Process.Kill()
			<-done
		}
	})
	base := fmt.Sprintf("http://127.0.0.1:%d", port)
	deadline := time.Now().Add(2 * time.Minute)
	for {
		resp, err := http.Get(base + "/healthz")
		if err == nil {
			resp.Body.Close()
			break
		}
		select {
		case <-done:
			t.Fatalf("child exited before serving: %v\n%s", waitErr, out.String())
		default:
		}
		if time.Now().After(deadline) {
			t.Fatalf("server did not start\n%s", out.String())
		}
		time.Sleep(100 * time.Millisecond)
	}
	_ = cmd.Process.Signal(syscall.SIGHUP)
	time.Sleep(20 * time.Millisecond)
	_ = cmd.Process.Signal(syscall.SIGHUP)
	select {
	case <-done:
		if waitErr != nil {
			t.Fatalf("Serve did not shut down cleanly after SIGHUP: %v\n%s", waitErr, out.String())
		}
	case <-time.After(30 * time.Second):
		t.Fatalf("Serve did not return after SIGHUP\n%s", out.String())
	}
}

// serveHangupChild is the child half: build the project and serve it until a
// signal stops Serve. A non-nil return fails the child, and so the parent.
func serveHangupChild(t *testing.T, port string) {
	b, root := buildW5(t)
	p, err := strconv.Atoi(port)
	if err != nil {
		t.Fatal(err)
	}
	b.Cfg.Server.Port = p
	if err := Serve(root, b.Cfg, time.Now()); err != nil {
		t.Fatalf("Serve returned %v after SIGHUP, want nil", err)
	}
}
