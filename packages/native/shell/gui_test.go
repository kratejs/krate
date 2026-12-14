package shell

import (
	"fmt"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/kratejs/krate/packages/native/internal/gohosttest"
	"github.com/kratejs/krate/packages/native/plugin"
)

// The GUI test needs a display and the WebKitGTK libraries on Linux. It runs
// only with KRATE_NATIVE_GUI=1 (see ~/wt/kn-sysroot/env.sh for a rootless
// setup). TestMain then runs the whole shell on the main goroutine, as the
// real binary does, and the tests drive it through its Control.

var (
	guiCtl  *Control
	guiSink *reportSink
	guiApp  *testApp
)

func TestMain(m *testing.M) {
	if os.Getenv("KRATE_NATIVE_GUI") != "1" {
		os.Exit(m.Run())
	}
	root, cleanup, err := gohosttest.TempDir("shellgui-")
	if err != nil {
		fmt.Fprintln(os.Stderr, "GUI test setup:", err)
		os.Exit(1)
	}
	guiSink = newReportSink()
	guiApp, err = buildTestApp(root, guiPage, true, 10)
	if err != nil {
		cleanup()
		fmt.Fprintln(os.Stderr, "GUI test setup:", err)
		os.Exit(1)
	}
	if err := enableGUIPlugin(guiApp.dir); err != nil {
		cleanup()
		fmt.Fprintln(os.Stderr, "GUI test setup:", err)
		os.Exit(1)
	}
	code := make(chan int, 1)
	err = Run(guiApp.dir, RunOptions{
		Dev:          true,
		Logf:         guiLogf,
		Plugins:      []*plugin.Plugin{newGUIPlugin()},
		ExtraHandler: guiSink.handle,
		OnReady: func(ctl *Control) {
			guiCtl = ctl
			go func() {
				c := m.Run()
				ctl.Quit()
				code <- c
			}()
		},
	})
	cleanup()
	if err != nil {
		fmt.Fprintln(os.Stderr, "GUI test:", err)
		os.Exit(1)
	}
	select {
	case c := <-code:
		os.Exit(c)
	case <-time.After(10 * time.Second):
		os.Exit(1)
	}
}

func asInt(v any) int {
	f, _ := v.(float64)
	return int(f)
}

func TestGUIShell(t *testing.T) {
	if guiCtl == nil {
		t.Skip("set KRATE_NATIVE_GUI=1 to run GUI tests")
	}
	sink := guiSink

	// 1. The page loads, and calls reach host JS and the Go host child.
	rep := sink.wait(t, "calls", nil)
	// Left for the later tests that wait for the main page to have loaded. On
	// Linux the background test restores the window and so produces a fresh
	// report; where it is skipped (macOS, Windows) this is the only one.
	sink.pending = append(sink.pending, rep)
	if errs, _ := rep["errors"].([]any); len(errs) > 0 {
		t.Fatalf("page errors: %v", errs)
	}
	loadID := rep["loadId"]
	if loadID == nil || loadID == "" {
		t.Fatal("report has no loadId")
	}
	if asInt(rep["hostAdd"]) != 5 {
		t.Errorf("hostjs h.add(2,3) = %v", rep["hostAdd"])
	}
	if asInt(rep["goAdd"]) != 42 {
		t.Errorf("go t.Add(20,22) = %v", rep["goAdd"])
	}
	if rep["goVersion"] != "v10" {
		t.Errorf("go t.Version = %v", rep["goVersion"])
	}
	if got := fmt.Sprint(rep["rev"]); got != "[3 2 1]" {
		t.Errorf("go t.Rev([1 2 3]) = %v", got)
	}
	if rep["origin"] != guiCtl.Origin() {
		t.Errorf("origin = %v, want %v", rep["origin"], guiCtl.Origin())
	}

	// 2. A Go signal reaches the page, and updates.
	sig := func(want int, what string) {
		t.Helper()
		m := sink.wait(t, "sig", func(m map[string]any) bool { return asInt(m["v"]) == want })
		if m["loadId"] != loadID {
			t.Errorf("%s: the window reloaded (loadId %v, was %v)", what, m["loadId"], loadID)
		}
	}
	sig(10, "initial signal")
	if err := guiCtl.Eval("bump()"); err != nil {
		t.Fatal(err)
	}
	sig(11, "bumped signal")

	// 3. Replace the Go host binary and restart only the child.
	if _, err := guiApp.buildGoHost(500); err != nil {
		t.Fatal(err)
	}
	if err := guiCtl.RestartGoHost(); err != nil {
		t.Fatal(err)
	}
	sig(500, "signal after Go host restart")
	if err := guiCtl.Eval("recall()"); err != nil {
		t.Fatal(err)
	}
	rc := sink.wait(t, "recall", nil)
	if rc["goVersion"] != "v500" || rc["loadId"] != loadID {
		t.Errorf("recall after restart: %v", rc)
	}
	if rc["hostTag"] != "host-v1" {
		t.Errorf("host tag = %v", rc["hostTag"])
	}
	if err := guiCtl.Eval("bump()"); err != nil {
		t.Fatal(err)
	}
	sig(501, "bump after restart")

	// 4. Reload the host JS in place.
	if err := os.WriteFile(guiApp.dir+"/host/host.js", []byte(hostJSv2), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := guiCtl.ReloadHostJS(); err != nil {
		t.Fatal(err)
	}
	if err := guiCtl.Eval("recall()"); err != nil {
		t.Fatal(err)
	}
	rc = sink.wait(t, "recall", nil)
	if rc["hostTag"] != "host-v2" || asInt(rc["hostAdd"]) != 1005 || rc["loadId"] != loadID {
		t.Errorf("recall after reload: %v", rc)
	}

	// The index page was fetched exactly once: the window never reloaded.
	if n := sink.indexLoads(); n != 1 {
		t.Errorf("index.html served %d times, want 1", n)
	}
	if t.Failed() {
		return
	}
	if strings.TrimSpace(fmt.Sprint(rc["error"])) != "<nil>" {
		t.Errorf("page error: %v", rc["error"])
	}
}

// A new webview reusing an old ID gets a fresh subscription. Intermediate
// updates may coalesce, but the last Set must arrive without another write.
func TestGUISignalViewReplay(t *testing.T) {
	if guiCtl == nil {
		t.Skip("set KRATE_NATIVE_GUI=1 to run GUI tests")
	}
	calls := guiSink.wait(t, "calls", nil)
	guiSink.pending = append(guiSink.pending, calls)
	action := func(expr string) {
		t.Helper()
		if _, err := guiCtl.QueryView("main", expr); err != nil {
			t.Fatal(err)
		}
	}
	level := func(want int) any {
		t.Helper()
		m := guiSink.wait(t, "panel-signal", func(m map[string]any) bool {
			return m["err"] != nil || asInt(m["v"]) == want
		})
		if m["err"] != nil {
			t.Fatal(m["err"])
		}
		return m["loadId"]
	}
	var previous any
	for generation := 1; generation <= 3; generation++ {
		base := generation * 1000
		guiPanelLevel.Set(int64(base))
		action(`call("krate/window.addView", ["main", {id:"signal-panel", path:"/panel/"}])`)
		id := level(base)
		if id == nil || id == previous {
			t.Fatalf("expected a new page, got load ID %v", id)
		}
		// Let the host start encoding one update without waiting for the
		// page to read it. This forces at least two separate writes.
		guiPanelLevel.Set(-1)
		select {
		case <-guiPanelEncoding:
		case <-time.After(2 * time.Second):
			t.Fatal("host did not start encoding the update")
		}
		for n := 1; n <= 256; n++ {
			guiPanelLevel.Set(int64(base + n))
		}
		if got := level(base + 256); got != id {
			t.Fatalf("last update reached page %v, want %v", got, id)
		}
		previous = id
		action(`call("krate/window.removeView", ["signal-panel"])`)
		select {
		case <-guiPanelClosed:
		case <-time.After(2 * time.Second):
			t.Fatal("removed view is still subscribed")
		}
	}
}

const guiPage = `<!doctype html><html><head><meta charset="utf-8"><title>shell</title></head><body>shell<script>
const loadId = Math.random().toString(36).slice(2);
const te = new TextEncoder(), td = new TextDecoder();
function frame(obj, blobs) {
  blobs = blobs || [];
  const j = te.encode(JSON.stringify(obj));
  let size = 4 + j.length + 2;
  for (const b of blobs) size += 4 + b.length;
  const out = new Uint8Array(size), dv = new DataView(out.buffer);
  dv.setUint32(0, j.length); out.set(j, 4);
  let p = 4 + j.length;
  dv.setUint16(p, blobs.length); p += 2;
  for (const b of blobs) { dv.setUint32(p, b.length); p += 4; out.set(b, p); p += b.length; }
  return out;
}
async function* frames(resp) {
  const rd = resp.body.getReader();
  let buf = new Uint8Array(0);
  const need = async (n) => {
    while (buf.length < n) {
      const r = await rd.read();
      if (r.done) return false;
      const nb = new Uint8Array(buf.length + r.value.length);
      nb.set(buf); nb.set(r.value, buf.length); buf = nb;
    }
    return true;
  };
  for (;;) {
    if (!(await need(4))) return;
    const n = new DataView(buf.buffer, buf.byteOffset).getUint32(0);
    if (!(await need(4 + n + 2))) return;
    const k = new DataView(buf.buffer, buf.byteOffset).getUint16(4 + n);
    let p = 4 + n + 2;
    const blobs = [];
    for (let i = 0; i < k; i++) {
      if (!(await need(p + 4))) return;
      const m = new DataView(buf.buffer, buf.byteOffset).getUint32(p); p += 4;
      if (!(await need(p + m))) return;
      blobs.push(buf.slice(p, p + m)); p += m;
    }
    const json = JSON.parse(td.decode(buf.slice(4, 4 + n)));
    buf = buf.slice(p);
    yield {json, blobs};
  }
}
async function call(fn, args, blobs) {
  const r = await fetch("/__krate/call", {
    method: "POST",
    headers: {"x-krate-window": "w-" + loadId},
    body: frame({calls: [{id: 1, fn, args: args || []}]}, blobs),
  });
  for await (const f of frames(r)) {
    if (f.json.err) throw new Error(fn + ": " + JSON.stringify(f.json.err));
    return {ok: f.json.ok, blobs: f.blobs};
  }
  throw new Error(fn + ": no result");
}
function report(kind, data) {
  return fetch("/__test/report", {method: "POST", body: JSON.stringify(Object.assign({kind, loadId, origin: location.origin}, data))});
}
async function recall() {
  const rep = {};
  try {
    rep.hostAdd = (await call("h.add", [2, 3])).ok;
    rep.hostTag = (await call("h.tag")).ok;
    rep.goVersion = (await call("t.Version")).ok;
  } catch (e) { rep.error = String(e); }
  await report("recall", rep);
}
function bump() { return call("t.Bump"); }
// The plugin flow: call a plugin op from this window, then open a window whose
// scope is empty (scoped.html) and let it try the same call.
async function pluginFlow() {
  const rep = {};
  try {
    rep.hello = (await call("plugin/gt.hello")).ok;
    rep.state = (await call("plugin/gt.state")).ok;
    rep.opened = (await call("krate/window.open", [{path: "/scoped.html", permissions: []}])).ok;
  } catch (e) { rep.error = String(e); }
  await report("plugin", rep);
}
(async () => {
  if (location.pathname.startsWith("/panel")) {
    const r = await fetch("/__krate/signals?names=plugin/gt.level");
    for await (const f of frames(r)) {
      if (f.json.sig) await report("panel-signal", f.json);
    }
    return;
  }
  const rep = {errors: []};
  try {
    rep.hostAdd = (await call("h.add", [2, 3])).ok;
    rep.goAdd = (await call("t.Add", [20, 22])).ok;
    const rev = await call("t.Rev", [{"$b": 0}], [new Uint8Array([1, 2, 3])]);
    rep.rev = Array.from(rev.blobs[rev.ok["$b"]]);
    rep.goVersion = (await call("t.Version")).ok;
  } catch (e) { rep.errors.push(String(e)); }
  await report("calls", rep);
  const r = await fetch("/__krate/signals?names=t.Count");
  for await (const f of frames(r)) {
    if ("v" in f.json) await report("sig", {v: f.json.v});
  }
})();
</script></body></html>`
