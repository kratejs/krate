package build

import (
	"crypto/rand"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// DevEvent is a single dev-server notification broadcast to every connected
// browser tab over SSE. Type selects the SSE event name: "reload",
// "build-error", "client-error", or the build activity events "build-start"
// and "build-end".
type DevEvent struct {
	// revision identifies the output at this event, even if the subscriber
	// reads it after another rebuild. Only the SSE transport uses this ID.
	revision    string
	Type        string            `json:"type"`
	Routes      []string          `json:"routes,omitempty"`
	Diagnostics []diag.Diagnostic `json:"diagnostics,omitempty"`
	BuildOK     bool              `json:"buildOk"`
	ClientError *ClientError      `json:"clientError,omitempty"`
	Page        string            `json:"page,omitempty"`
	// CSSOnly marks a rebuild caused solely by stylesheet edits, so the
	// browser can swap stylesheets in place instead of reloading.
	CSSOnly   bool `json:"cssOnly,omitempty"`
	textPatch map[string][]devTextPatch
	// Files are the changed files of a build-start event.
	Files []string `json:"files,omitempty"`
	// Build is the finished build of a build-end event.
	Build *BuildRecord `json:"build,omitempty"`
	// Warnings are the current build warnings (deduplicated, capped), sent
	// with build-end and build-error so the overlay lists them.
	Warnings []diag.Diagnostic `json:"warnings,omitempty"`
}

// isActivityEvent reports whether ev only reports build progress: it does not
// change the build state a late tab is caught up with.
func (ev DevEvent) isActivityEvent() bool {
	return ev.Type == "build-start" || ev.Type == "build-end"
}

// ClientError is a runtime error reported by a browser client via
// POST /__krate/client-error. It is surfaced in the terminal and echoed to all
// connected tabs so multi-tab sessions stay in sync.
type ClientError struct {
	Message string `json:"message"`
	Stack   string `json:"stack,omitempty"`
	URL     string `json:"url,omitempty"`
	Line    int    `json:"line,omitempty"`
	Col     int    `json:"col,omitempty"`
	Kind    string `json:"kind,omitempty"`

	// Structured fields of a server-side failure (Kind "server"): the part
	// that failed, what happened, its exit code when it exited, the last
	// console lines, and the sidecar id POST /__krate/dev/action restarts
	// ("ssr", "api", "go"; empty when it cannot be restarted).
	Source   string   `json:"source,omitempty"`
	Detail   string   `json:"detail,omitempty"`
	ExitCode *int     `json:"exitCode,omitempty"`
	Log      []string `json:"log,omitempty"`
	Restart  string   `json:"restart,omitempty"`
	// Runtime is the sidecar's runtime and version ("node 22.11",
	// "bun 1.1", "go 1.26"); Restarts how often that part failed and was
	// restarted within the last minute, this failure included.
	Runtime  string `json:"runtime,omitempty"`
	Restarts int    `json:"restarts,omitempty"`
}

// DevHub fans dev events out to all connected SSE clients. The previous
// single-consumer channel delivered each event to only one browser tab; the hub
// broadcasts to every subscriber and retains the latest build state so a newly
// connected tab is caught up immediately (important when the initial build
// failed before any browser connected).
type DevHub struct {
	snapshots atomic.Pointer[devSnapshots]
	mu        sync.Mutex
	subs      map[chan DevEvent]struct{}
	last      *DevEvent
	revision  string

	// hook runs once per published rebuild event, before the fan-out, so
	// server-side state (the SSR renderer cache) is invalidated exactly once
	// whether zero, one or many tabs are connected.
	hookMu sync.Mutex
	hook   func(DevEvent)

	restartOnce sync.Once
	restart     chan struct{}

	// clientErrs keeps the most recent browser errors and lastEventAt the time
	// of the latest build event, for the /__krate/state endpoint (MCP).
	clientErrs  []ClientErrorEntry
	lastEventAt time.Time
	rebuilds    int

	// builds counts the rebuilds running; idle is closed while there are none
	// (nil then). Requests wait on it (see devBuildGate). serving counts the
	// requests the gate let through that have not finished; drained is closed
	// when that count drops to zero while a rebuild waits for it.
	buildMu sync.Mutex
	builds  int
	idle    chan struct{}
	serving int
	drained chan struct{}

	// serverErrs are failed server-side parts (sidecars, middleware) that have
	// not recovered yet, by source, so a tab opened later still shows them.
	serverErrs    map[string]ClientError
	lastServerErr map[string]time.Time

	// Build activity (see devactivity.go), guarded by mu.
	// warnings are the build warnings as of the last finished build.
	warnings   []diag.Diagnostic
	activity   *BuildActivity
	history    []BuildRecord
	buildSeq   int
	lastGoodAt time.Time

	// actions carries the overlay's rebuild and cache actions to the watch
	// loop, which owns the Builder (see RequestAction). watchers counts the
	// loops receiving them.
	actions  chan DevAction
	watchers int
}

// NewDevHub creates an empty hub.
func NewDevHub() *DevHub {
	return &DevHub{subs: make(map[chan DevEvent]struct{}), revision: rand.Text(), restart: make(chan struct{}), actions: make(chan DevAction, 4)}
}

func (h *DevHub) documentRevision() string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.revision
}

// BeginBuild marks a rebuild as running: the dev server holds requests for
// pages and assets until EndBuild, since a rebuild rewrites the output they
// are served from. Calls nest. It returns once the requests already being
// served have finished, or after devBuildDrainWait: a full rebuild empties the
// output directory, and a page whose server bundle was still importing its
// chunks failed with a 500.
func (h *DevHub) BeginBuild() {
	h.buildMu.Lock()
	if h.builds == 0 {
		h.idle = make(chan struct{})
	}
	h.builds++
	var drained chan struct{}
	if h.serving > 0 {
		if h.drained == nil {
			h.drained = make(chan struct{})
		}
		drained = h.drained
	}
	h.buildMu.Unlock()
	if drained == nil {
		return
	}
	timer := time.NewTimer(devBuildDrainWait)
	defer timer.Stop()
	select {
	case <-drained:
	case <-timer.C:
	}
}

// EndBuild ends a rebuild started with BeginBuild.
func (h *DevHub) EndBuild() {
	h.buildMu.Lock()
	defer h.buildMu.Unlock()
	if h.builds == 0 {
		return
	}
	h.builds--
	if h.builds == 0 {
		close(h.idle)
		h.idle = nil
	}
}

// devBuildDrainWait caps how long a rebuild waits for the requests already
// being served, so a slow page cannot hold it up.
var devBuildDrainWait = 5 * time.Second

// enterServe lets a request through when no rebuild is running and counts it
// until leave is called; otherwise it returns the channel that closes when
// the rebuilds end. Checking and counting under one lock means a rebuild
// either sees the request or the request sees the rebuild.
func (h *DevHub) enterServe() (idle <-chan struct{}, leave func()) {
	h.buildMu.Lock()
	defer h.buildMu.Unlock()
	if h.idle != nil {
		return h.idle, nil
	}
	h.serving++
	return nil, h.leaveServe
}

func (h *DevHub) leaveServe() {
	h.buildMu.Lock()
	defer h.buildMu.Unlock()
	h.serving--
	if h.serving == 0 && h.drained != nil {
		close(h.drained)
		h.drained = nil
	}
}

// SetReloadHook installs fn to run once for every "reload" event published.
func (h *DevHub) SetReloadHook(fn func(DevEvent)) {
	h.hookMu.Lock()
	h.hook = fn
	h.hookMu.Unlock()
}

// RequestRestart asks the running dev server to shut down so the caller can
// start a fresh one (config or env changed). Safe to call more than once.
func (h *DevHub) RequestRestart() {
	h.restartOnce.Do(func() { close(h.restart) })
}

// RestartRequested is closed once RequestRestart has been called.
func (h *DevHub) RestartRequested() <-chan struct{} { return h.restart }

// Subscribe registers a listener. A slow listener may miss intermediate
// events, but receives a full refresh on overflow. Call cancel to unsubscribe.
func (h *DevHub) Subscribe() (<-chan DevEvent, func()) {
	ch, cancel, _ := h.subscribe()
	return ch, cancel
}

type devSnapshot struct {
	revision string
	last     *DevEvent
	warnings []diag.Diagnostic
}

// Register and snapshot under one lock. A build is either in the snapshot
// or delivered on the channel, never lost in between or replayed twice.
func (h *DevHub) subscribe() (<-chan DevEvent, func(), devSnapshot) {
	ch := make(chan DevEvent, 32)
	h.mu.Lock()
	h.subs[ch] = struct{}{}
	snapshot := devSnapshot{h.revision, h.last, h.warnings}
	h.mu.Unlock()
	cancel := func() {
		h.mu.Lock()
		if _, ok := h.subs[ch]; ok {
			delete(h.subs, ch)
			close(ch)
		}
		h.mu.Unlock()
	}
	return ch, cancel, snapshot
}

// Publish broadcasts an event to every subscriber and records it as the current
// build state. BuildOK is derived from the diagnostics so callers cannot forget
// to set it.
func (h *DevHub) Publish(ev DevEvent) {
	if ev.Type == "reload" {
		h.hookMu.Lock()
		hook := h.hook
		h.hookMu.Unlock()
		if hook != nil {
			hook(ev)
		}
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if ev.isActivityEvent() {
		h.fanOutLocked(ev)
		return
	}
	if ev.Type == "client-error" && ev.ClientError != nil {
		h.clientErrs = append(h.clientErrs, ClientErrorEntry{ClientError: *ev.ClientError, Time: time.Now()})
		if len(h.clientErrs) > maxClientErrors {
			h.clientErrs = append([]ClientErrorEntry(nil), h.clientErrs[len(h.clientErrs)-maxClientErrors:]...)
		}
		for ch := range h.subs {
			select {
			case ch <- ev:
			default:
			}
		}
		return
	}
	ev.BuildOK = len(ev.Diagnostics) == 0
	// The result of the build in progress: it ends here, and build-end
	// reaches the tabs before the reload does.
	if ev.Type == "reload" && h.activity != nil {
		h.finishActivityLocked(h.activity, ev.Routes, len(ev.Diagnostics), true)
	}
	if ev.Type == "reload" {
		ev.Warnings = h.warnings
		// A tab can be showing the error shell, or have missed edits while
		// the build was broken. A route or CSS-only update cannot repair it.
		if ev.BuildOK && h.last != nil && !h.last.BuildOK {
			ev.Routes, ev.CSSOnly = nil, false
		}
		h.revision = rand.Text()
		ev.revision = h.revision
	}
	h.last = &ev
	h.lastEventAt = time.Now()
	h.rebuilds++
	h.fanOutLocked(ev)
}

// fanOutLocked delivers ev to every subscriber. When a subscriber falls
// behind, its next result supersedes the backlog. No other producer can
// refill the channel while we hold mu. Never block on the reader.
// h.mu must be held.
func (h *DevHub) fanOutLocked(ev DevEvent) {
	for ch := range h.subs {
		select {
		case ch <- ev:
		default:
			if ev.Type != "reload" {
				continue
			}
			for range len(ch) {
				select {
				case <-ch:
				default:
				}
			}
			full := ev
			full.Routes, full.CSSOnly = nil, false
			ch <- full
		}
	}
}

// Warnings returns the build warnings as of the last finished build.
func (h *DevHub) Warnings() []diag.Diagnostic {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.warnings
}

// Current returns the most recently published event, if any. Used to catch up
// newly connected tabs.
func (h *DevHub) Current() (DevEvent, bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.last == nil {
		return DevEvent{}, false
	}
	return *h.last, true
}

// PublishServerError shows a failed server-side part in every tab and keeps it
// until ClearServerError(source). The same report within a few seconds is
// ignored, so a request that fails over and over does not flood the overlay.
func (h *DevHub) PublishServerError(source string, ce ClientError) {
	h.mu.Lock()
	if h.serverErrs == nil {
		h.serverErrs = map[string]ClientError{}
		h.lastServerErr = map[string]time.Time{}
	}
	prev, seen := h.serverErrs[source]
	repeat := seen && prev.Message == ce.Message && time.Since(h.lastServerErr[source]) < crashRepeatWindow
	h.serverErrs[source] = ce
	h.lastServerErr[source] = time.Now()
	h.mu.Unlock()
	if !repeat {
		h.Publish(DevEvent{Type: "client-error", ClientError: &ce})
	}
}

// ClearServerError forgets the error a source reported.
func (h *DevHub) ClearServerError(source string) {
	h.mu.Lock()
	delete(h.serverErrs, source)
	delete(h.lastServerErr, source)
	h.mu.Unlock()
}

// ServerErrors returns the server-side failures that have not recovered, in a
// stable order.
func (h *DevHub) ServerErrors() []ClientError {
	h.mu.Lock()
	defer h.mu.Unlock()
	keys := make([]string, 0, len(h.serverErrs))
	for k := range h.serverErrs {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	out := make([]ClientError, 0, len(keys))
	for _, k := range keys {
		out = append(out, h.serverErrs[k])
	}
	return out
}
