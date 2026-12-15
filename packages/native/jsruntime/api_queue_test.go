package jsruntime

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestAPIRouteWorkerReservations(t *testing.T) {
	dir := t.TempDir()
	for route, source := range map[string]string{
		"[id].js":  `globalThis.__krate_route={GET:(_,ctx)=>new Response(ctx.params.id)}`,
		"count.js": `globalThis.__krate_route=(()=>{let i=0;return {GET:()=>new Response(String(++i))}})()`,
	} {
		if err := os.WriteFile(filepath.Join(dir, route), []byte(source), 0644); err != nil {
			t.Fatal(err)
		}
	}
	rt := NewAPIRouteRuntime(dir)
	defer rt.Close()
	rt.SetRouteWorkers(map[string]int{"[id].js": 2})
	rt.SetRouteTimeouts(map[string]time.Duration{"[id].js": 20 * time.Millisecond})
	pool := rt.routePools[filepath.Join(dir, "[id].js")]
	if pool == nil || cap(pool.slots) != 2 {
		t.Fatal("missing dedicated pool")
	}
	ctx := context.Background()
	// Hold both VM leases so the third parameter value has to queue.
	for range 2 {
		w, err := rt.acquireWorker(ctx, pool, time.Second)
		if err != nil {
			t.Fatal(err)
		}
		defer rt.releaseWorker(pool, w)
	}
	for _, want := range []string{"1", "2"} {
		res := rt.Execute(APIRequest{Path: "/api/count"})
		if string(res.Body) != want || res.Status != 200 {
			t.Fatalf("unrelated route lost state: %+v", res)
		}
	}
	if fail := rt.Serve(ctx, APIRequest{Path: "/api/third"}, &bufferSink{}); fail == nil || fail.Status != 504 || fail.Started {
		t.Fatalf("expected queue timeout, got %+v", fail)
	}
	canceled, cancel := context.WithCancel(ctx)
	cancel()
	if fail := rt.Serve(canceled, APIRequest{Path: "/api/another"}, &bufferSink{}); fail == nil || fail.Status != 499 || fail.Started {
		t.Fatalf("expected cancellation, got %+v", fail)
	}
}

// queueContext signals that the request has reached the blocking select.
type queueContext struct {
	context.Context
	waiting chan struct{}
}

func (c queueContext) Done() <-chan struct{} {
	select {
	case c.waiting <- struct{}{}:
	default:
	}
	return c.Context.Done()
}

func TestAPIQueuedCancellationDoesNotInvokeHandler(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "count.js"), []byte(`globalThis.__krate_route=(()=>{let count=0;return {GET:()=>new Response(String(++count))}})()`), 0644); err != nil {
		t.Fatal(err)
	}
	rt := NewAPIRouteRuntime(dir)
	defer rt.Close()
	w, err := rt.acquireWorker(context.Background(), &rt.apiPool, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	req := APIRequest{Path: "/api/count"}
	result := make(chan *APIFailure, 1)
	waiting := make(chan struct{}, 1)
	defer cancel()
	go func() { result <- rt.Serve(queueContext{ctx, waiting}, req, &bufferSink{}) }()
	select {
	case <-waiting:
	case <-time.After(time.Second):
		t.Fatal("request did not enter queue")
	}
	cancel()
	select {
	case fail := <-result:
		if fail == nil || fail.Status != 499 {
			t.Fatalf("cancelled request: %+v", fail)
		}
	case <-time.After(time.Second):
		t.Fatal("cancellation blocked behind a held worker")
	}
	rt.releaseWorker(&rt.apiPool, w)
	if res := rt.Execute(req); res.Status != 200 || string(res.Body) != "1" {
		t.Fatalf("cancelled request invoked handler: %+v", res)
	}
}

func TestAPIRouteIsolationOverridesReservation(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "counter.js"), []byte(`globalThis.__krate_route=(()=>{let n=0;return {GET:()=>new Response(String(++n))}})()`), 0644); err != nil {
		t.Fatal(err)
	}
	rt := NewAPIRouteRuntime(dir)
	defer rt.Close()
	rt.SetRouteWorkers(map[string]int{"counter.js": 2})
	rt.SetPool(1, true)
	for range 2 {
		res := rt.Execute(APIRequest{Path: "/api/counter"})
		if res.Status != 200 || string(res.Body) != "1" {
			t.Fatalf("isolated state leaked: %+v", res)
		}
	}
}
