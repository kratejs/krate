package build

import (
	"errors"
	"fmt"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"runtime/pprof"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/fsnotify/fsnotify"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/safe"
)

// ErrDevRestart is returned by Watch and the dev server when a config or env
// file changed and the caller should rebuild everything from the new settings.
var ErrDevRestart = errors.New("dev server restart requested")

// Watch watches the builder's project root for filesystem changes using native
// OS events (inotify, FSEvents, kqueue, ReadDirectoryChangesW via fsnotify).
// It takes the Builder that ran the initial build rather than constructing a
// fresh one: page builds populate the dependency graph on the builder (see
// recordDeps), and a brand-new Builder would start with an empty graph, so
// every save would miss partial tracking and fall through to a full rebuild.
// Each debounced batch of changes is fed through the dependency graph to
// rebuild only the affected pages/APIs, and the rebuilt routes are sent on
// reload. debounceDelay is the coalescing window: a single save (or an
// atomic-rename editor) can emit many events in a burst, so only one rebuild
// runs per burst. It returns an error only if the watcher fails to start, or
// ErrDevRestart when Builder.DevReload accepted a config/env change. It returns
// nil when the context from Builder.SetContext is cancelled.
func Watch(b *Builder, debounceDelay time.Duration, hub *DevHub) error {
	return watchProject(b, debounceDelay, hub, fsnotify.NewWatcher)
}

func watchProject(b *Builder, debounceDelay time.Duration, hub *DevHub, openWatcher func() (*fsnotify.Watcher, error)) error {
	// DevMode is owned by the caller (`krate dev` sets it so output stays
	// readable); `krate build --watch` leaves it off and keeps minifying.
	root := b.Root
	cfg := b.Cfg

	// Safety net: if no full build ran yet, do one now so partial rebuilds
	// work instead of every change taking the full-rebuild fallback in
	// processChanges. A build that already ran and failed leaves the graph
	// empty too; it is not repeated, and a failure here keeps the watcher
	// alive: the error is shown on the page (overlay) and the next save
	// rebuilds.
	b.depMu.Lock()
	needsInitialBuild := len(b.depGraph) == 0 && !b.buildAttempted.Load()
	b.depMu.Unlock()
	if needsInitialBuild {
		if err := RunInitialDevBuild(b, hub); err != nil {
			fmt.Fprintf(b.stderr(), "  %sBuild error:%s %s\n", cRed, cReset, BuildErrorSummary(err))
		}
	}

	watcher, err := openWatcher()
	if err != nil {
		return fmt.Errorf("starting native file watcher: %w", err)
	}
	defer watcher.Close()

	// Resolve the output directory to an absolute path so the helpers below can
	// compare against it regardless of whether the caller already resolved the
	// config. Failing to prune the output directory would have every build
	// write re-trigger the watcher (infinite rebuild loop).
	outDir := cfg.OutDir
	if !filepath.IsAbs(outDir) {
		outDir = filepath.Join(root, outDir)
	}
	outDir = filepath.Clean(outDir)
	ignores := newGitIgnores(root)

	publicDir := b.publicDir()

	// Register every non-ignored directory so new and renamed files in any
	// tracked location are observed without a full-tree rescan on each tick.
	dirs, err := watchedDirs(root, outDir)
	if err != nil {
		return fmt.Errorf("scanning directories to watch: %w", err)
	}
	watched := make(map[string]bool, len(dirs))
	for _, d := range dirs {
		if err := watcher.Add(d); err != nil {
			return fmt.Errorf("watching %s: %w", d, err)
		}
		watched[d] = true
	}

	// addTree watches dir and every subdirectory and returns the files found.
	// A directory created (or renamed in) after startup may already hold files
	// whose own create events fired before the watch existed, so they are
	// returned for the caller to queue.
	addTree := func(dir string) []string {
		var files []string
		_ = filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
			if err != nil {
				return nil
			}
			if d.IsDir() {
				if skippedDir(p) || isWithin(p, outDir) {
					return filepath.SkipDir
				}
				if !watched[p] {
					if watcher.Add(p) == nil {
						watched[p] = true
					}
				}
				return nil
			}
			files = append(files, p)
			return nil
		})
		return files
	}
	// dropTree stops watching dir and everything beneath it.
	dropTree := func(dir string) bool {
		found := false
		for d := range watched {
			if d == dir || isWithin(d, dir) {
				_ = watcher.Remove(d)
				delete(watched, d)
				found = true
			}
		}
		return found
	}

	// Dependencies outside the project root (a stylesheet shared from a
	// sibling workspace package) get their directory watched, non-recursively.
	watchExternalDeps := func() {
		for _, d := range b.externalDepDirs() {
			if !watched[d] && watcher.Add(d) == nil {
				watched[d] = true
			}
		}
	}
	watchExternalDeps()

	b.devWatching = true
	defer func() { b.devWatching = false }()
	startupFiles := b.devStartupFiles
	b.devStartupFiles = nil
	printf("%s  Watching %s for changes...%s\n", cBlue, root, cReset)
	if b.DevOnWatching != nil {
		b.DevOnWatching()
	}

	debounce := debounceDelay
	if debounce <= 0 {
		debounce = 200 * time.Millisecond
	}

	var sources devSources
	var pending []string
	var publicOps []string
	var restartReasons []string
	var lostEvents bool
	var timer *time.Timer
	var timerC <-chan time.Time
	var deadline time.Time

	arm := func() {
		if timer == nil {
			// Even a continuous stream of writes must yield a batch. Do
			// not shorten a caller's deliberately long coalescing window.
			deadline = time.Now().Add(max(time.Second, debounce))
			timer = time.NewTimer(debounce)
			timerC = timer.C
			return
		}
		if left := time.Until(deadline); left > 0 {
			timer.Reset(min(debounce, left))
		}
	}

	// Watches are live before this comparison, so a concurrent edit
	// either appears here or has its own native notification.
	if b.DevConfig != nil {
		restartReasons = b.DevConfig.changes(CaptureDevConfig(root), nil)
	}
	pending = b.reconcileStartup(startupFiles, outDir, publicDir, ignores)
	if len(restartReasons) > 0 || len(pending) > 0 {
		arm()
	}

	flush := func() error {
		if timer != nil {
			timer.Stop()
			timer = nil
		}
		timerC = nil
		if b.DevConfig != nil && (lostEvents || len(restartReasons) > 0) {
			next := CaptureDevConfig(root)
			restartReasons = b.DevConfig.changes(next, restartReasons)
			if next != nil {
				b.DevConfig = next
			}
		}
		if len(restartReasons) > 0 {
			reasons := uniqueStrings(restartReasons)
			restartReasons = nil
			if b.DevReload == nil {
				printf("  %s%s changed; restart the process to apply it.%s\n", cYellow, strings.Join(reasons, ", "), cReset)
			} else {
				act, restore := b.beginDevActivity(hub, reasons)
				act.SetKind(BuildKindConfigRestart)
				accepted := b.DevReload(strings.Join(reasons, ", "))
				if accepted && hub != nil {
					hub.finishActivity(act, nil, 0, true)
				}
				act.End()
				restore()
				if accepted {
					if hub != nil {
						hub.RequestRestart()
					}
					return ErrDevRestart
				}
			}
		}
		if lostEvents {
			// An overflow can also hide directory creation or removal.
			// Reconcile native watches before rebuilding so edits during
			// recovery are queued. Only a watcher error needs this walk.
			lostEvents = false
			ignores.reset()
			actual := make(map[string]bool)
			for _, path := range watcher.WatchList() {
				actual[path] = true
			}
			dirs, err := watchedDirs(root, outDir)
			if err != nil {
				fmt.Fprintf(b.stderr(), "  %sWatcher rescan error:%s %v\n", cRed, cReset, err)
			}
			watched = actual
			for _, path := range dirs {
				if !watched[path] {
					if err := watcher.Add(path); err != nil {
						fmt.Fprintf(b.stderr(), "  %sWatcher error:%s %v\n", cRed, cReset, err)
						continue
					}
					watched[path] = true
				}
			}
			// The set of missing paths is unknowable. A structural change
			// refreshes the complete graph, including missing source edits.
			pending = append(pending, root)
		}
		changed := uniqueStrings(pending)
		pending = nil
		ops := uniqueStrings(publicOps)
		publicOps = nil
		// Delayed native events can describe public assets already emitted
		// by the initial build. Start activity only if work remains.
		var act *BuildActivity
		var restore func()
		begin := func() {
			act, restore = b.beginDevActivity(hub, append(append([]string(nil), changed...), ops...))
		}
		publicChanged := len(ops) > 0 && b.syncPublic(publicDir, ops, begin)
		if restore == nil {
			if len(changed) == 0 {
				return nil
			}
			begin()
		}
		defer restore()
		if len(changed) == 0 {
			if publicChanged && hub != nil {
				act.SetKind(BuildKindPublicOnly)
				hub.Publish(DevEvent{Type: "reload"})
			}
			act.End()
			return nil
		}
		startupFiles = nil
		// Snapshot before rebuilding so edits during the build are observable.
		for _, path := range changed {
			if !b.devContent.contains(path) {
				sources.observe(path)
			}
		}
		func() {
			if hub != nil {
				hub.BeginBuild()
				defer hub.EndBuild()
			}
			if b.DevHandleChanges != nil {
				b.DevHandleChanges(changed, hub)
			} else {
				previous := b.devContent
				b.processChanges(changed, hub)
				if hub != nil && b.devContent != nil && b.devContent != previous {
					result, ok := hub.Current()
					b.devContent.published = ok && result.BuildOK
				}
			}
		}()
		act.End()
		watchExternalDeps()
		printf("%s  Watching %s for changes...%s\n", cBlue, root, cReset)
		return nil
	}

	// Native events remain the fast path. Reconcile recently edited sources and content
	// inputs, and never postpone a pending batch for the periodic check.
	var contentTick <-chan time.Time
	var stop <-chan struct{}
	if b.ctx != nil {
		stop = b.ctx.Done()
	}
	// A restart asked for elsewhere (the terminal's r key, the overlay) ends
	// the loop like a config change does, so the caller that waits for both
	// the server and the watcher sees both return.
	var restartCh <-chan struct{}
	var actions <-chan DevAction
	if hub != nil {
		restartCh = hub.RestartRequested()
		var unwatch func()
		actions, unwatch = hub.watchActions()
		defer unwatch()
	}
	for {
		// A failed initial build can discover its collection inputs only
		// on a later rebuild. Start the bounded scan once they exist.
		if contentTick == nil && (b.devContent != nil || len(sources.entries) > 0) {
			ticker := time.NewTicker(time.Second)
			defer ticker.Stop()
			contentTick = ticker.C
		}
		select {
		case <-stop:
			return nil
		case <-restartCh:
			return ErrDevRestart
		case a := <-actions:
			switch a.Kind {
			case "rebuild-page":
				pending = append(pending, a.File)
				if err := flush(); err != nil {
					return err
				}
			case "rebuild-all", "clear-cache":
				startupFiles = nil
				b.rebuildAllForDev(hub, a.Kind == "clear-cache")
				printf("%s  Watching %s for changes...%s\n", cBlue, root, cReset)
			}
		case <-contentTick:
			missing := b.devContent.reconcile(128)
			for _, path := range sources.reconcile() {
				if !b.ignoredChange(ignores, path, false) {
					missing = append(missing, path)
				}
			}
			if len(missing) > 0 {
				pending = append(pending, missing...)
				if timerC == nil {
					arm()
				}
			}
		case ev, ok := <-watcher.Events:
			if !ok {
				return nil
			}
			if !managedPath(ev.Name, outDir) {
				continue
			}
			if reason := restartTrigger(root, ev.Name); reason != "" {
				restartReasons = append(restartReasons, reason)
				arm()
				continue
			}
			isDirEvent := false
			if ev.Op.Has(fsnotify.Create) && isDir(ev.Name) {
				isDirEvent = true
			}
			removed := ev.Op.Has(fsnotify.Remove) || ev.Op.Has(fsnotify.Rename)
			wasDir := false
			if removed {
				wasDir = dropTree(ev.Name)
			}

			// public/ is mirrored into the output directory rather than
			// compiled, and dotfiles there (.well-known) are real assets.
			if publicDir != "" && ev.Name != publicDir && isWithin(ev.Name, publicDir) {
				if isDirEvent {
					publicOps = append(publicOps, addTree(ev.Name)...)
				}
				publicOps = append(publicOps, ev.Name)
				arm()
				continue
			}

			if filepath.Base(ev.Name) == ".gitignore" {
				ignores.reset()
			}

			// Skip krate's own internal artifacts: files whose basename starts
			// with '_' or '.' are private/convention-skipped everywhere else in
			// the compiler (private API files, _layout.*, runtime-component
			// privates). The SSR bundler writes transient _tmp_*.tsx sources
			// next to their originals so relative imports resolve; ignoring
			// them here prevents those rewrites from re-triggering the watcher
			// in an infinite loop.
			if (internalName(ev.Name) && !layoutOrLoadingFile(ev.Name)) || generatedDeclaration(ev.Name) {
				continue
			}
			// A git-ignored file or directory no build depends on is runtime
			// data or output (an API route's log, a media job's progress file
			// or video segments): writing it must not rebuild the site.
			if (isDirEvent || wasDir || b.watchedFile(ev.Name)) && b.ignoredChange(ignores, ev.Name, isDirEvent || wasDir) {
				continue
			}
			// Keep the recursive watch in sync as directories are created,
			// removed, or renamed (editors and atomic renames produce these),
			// and queue the files already inside a new directory.
			if isDirEvent {
				for _, f := range addTree(ev.Name) {
					if (internalName(f) && !layoutOrLoadingFile(f)) || generatedDeclaration(f) {
						continue
					}
					if b.watchedFile(f) && !b.devContent.alreadyPublished(f) {
						pending = append(pending, f)
					}
				}
				arm()
				continue
			}
			if wasDir {
				// A removed or renamed directory takes its pages with it; the
				// directory path itself marks the batch as structural.
				pending = append(pending, ev.Name)
				arm()
				continue
			}
			if !b.watchedFile(ev.Name) || b.devContent.alreadyPublished(ev.Name) {
				continue
			}
			// Only an attribute event on a verified, unchanged input is
			// redundant. Writes, creates and removals retain their meaning.
			if digest := startupFiles[ev.Name]; ev.Op == fsnotify.Chmod && digest != "" && devFileFingerprint(ev.Name).digest == digest {
				continue
			}
			pending = append(pending, ev.Name)
			arm()

		case err, ok := <-watcher.Errors:
			if !ok {
				return nil
			}
			if err != nil {
				fmt.Fprintf(os.Stderr, "  %sWatcher error:%s %v\n", cRed, cReset, err)
				lostEvents = true
				arm()
			}

		case <-timerC:
			if err := flush(); err != nil {
				return err
			}
		}
	}
}

// restartTrigger reports a human-readable reason when path is a project file
// whose change cannot be applied by an incremental rebuild: the krate and
// tailwind configs, tsconfig.json, and .env files at the project root.
func restartTrigger(root, p string) string {
	if filepath.Dir(p) != filepath.Clean(root) {
		return ""
	}
	base := filepath.Base(p)
	switch {
	case strings.HasPrefix(base, "krate.config."), strings.HasPrefix(base, "tailwind.config."), base == "tsconfig.json":
		return base
	case base == ".env" || strings.HasPrefix(base, ".env."):
		return base
	}
	return ""
}

// publicDir returns the absolute public directory, or "" when it is unset or
// would swallow the whole project.
func (b *Builder) publicDir() string {
	dir := b.Cfg.PublicDir
	if dir == "" {
		dir = "public"
	}
	if !filepath.IsAbs(dir) {
		dir = filepath.Join(b.Root, dir)
	}
	dir = filepath.Clean(dir)
	if dir == filepath.Clean(b.Root) || isWithin(b.Root, dir) {
		return ""
	}
	return dir
}

// isManagedGoFile reports whether a Go file is one krate compiles: an API
// route under a configured go.apiDirs entry (default src/api) or a Go
// component under a configured component dir.
func (b *Builder) isManagedGoFile(p string) bool {
	slash := filepath.ToSlash(p)
	eg := b.Cfg.EffectiveGo()
	dirs := append(append([]string{}, eg.APIDirList()...), eg.ComponentDirList()...)
	for _, d := range dirs {
		dd := strings.Trim(filepath.ToSlash(d), "/")
		if dd == "" {
			continue
		}
		if filepath.IsAbs(d) {
			if isWithin(p, filepath.Clean(d)) {
				return true
			}
			continue
		}
		if strings.Contains(slash, "/"+dd+"/") || strings.HasSuffix(slash, "/"+dd) {
			return true
		}
	}
	return false
}

// isStructuralChange reports whether the batch adds, removes or renames
// pages/directories, which a dependency-graph rebuild cannot express: removed
// files must lose their outputs and new files have no graph entry yet.
func (b *Builder) isStructuralChange(changed []string) bool {
	b.depMu.Lock()
	defer b.depMu.Unlock()
	for _, p := range changed {
		// A page-only build reuses the previous collection module. A mixed
		// batch must regenerate it even when other files have graph hits.
		if b.devContent.contains(p) {
			return true
		}
		info, err := os.Stat(p)
		if err != nil || info.IsDir() {
			return true
		}
		if len(b.depGraph[p]) == 0 && len(b.pageDeps[p]) == 0 && isWithin(p, b.Cfg.PagesDir) {
			return true
		}
	}
	return false
}

// devRouteLabel names the route a changed page serves, for logs and reload
// events. Error pages are labelled by file ("/404") instead of the root.
func devRouteLabel(page, pagesDir string) string {
	name := strings.TrimSuffix(filepath.Base(page), filepath.Ext(page))
	if kind, ok := segmentKindOfBase(name); ok {
		if key := segmentURLDir(segmentDirKey(page, pagesDir)); key != "" {
			return "/" + key + "/" + strings.TrimSuffix(kind.htmlName(), ".html")
		}
		return "/" + strings.TrimSuffix(kind.htmlName(), ".html")
	}
	route := pageToOutput(page, pagesDir)
	if route == "." {
		return "/"
	}
	return "/" + route
}

// processChanges routes a batch of changed files through the dependency graph
// and rebuilds exactly what depends on them, falling back to a full rebuild when
// nothing matches dependency tracking. Rebuilt routes are sent to reload.
func (b *Builder) processChanges(changed []string, hub *DevHub) {
	defer boostDevGC()()
	if os.Getenv("KRATE_DEV_PROFILE") != "" {
		started := time.Now()
		b.Prof = NewProfiler(true)
		if dir := os.Getenv("KRATE_DEV_CPUPROFILE"); dir != "" {
			if f, err := os.Create(filepath.Join(dir, fmt.Sprintf("cpu-%d.prof", started.UnixNano()))); err == nil {
				runtime.SetBlockProfileRate(1000)
				runtime.SetMutexProfileFraction(5)
				if pprof.StartCPUProfile(f) == nil {
					defer func() {
						pprof.StopCPUProfile()
						_ = f.Close()
						for _, name := range []string{"block", "mutex"} {
							if g, err := os.Create(f.Name() + "." + name); err == nil {
								_ = pprof.Lookup(name).WriteTo(g, 0)
								_ = g.Close()
							}
						}
					}()
				}
			}
		}
		defer func() {
			fmt.Fprintf(b.stderr(), "\n  dev rebuild took %s", time.Since(started).Round(time.Millisecond))
			b.Prof.Report(b.stderr())
		}()
	}
	// A panic during an incremental rebuild must not kill the dev server; report
	// it and keep watching.
	defer func() {
		if rec := recover(); rec != nil {
			fmt.Fprintf(b.stderr(), "  %sDev rebuild error:%s %v\n", cRed, cReset, safe.Recover(rec))
		}
	}()

	// Only krate-managed Go files (API routes + Go components) trigger
	// rebuilds; other .go files in the project are ignored.
	var filtered []string
	for _, p := range changed {
		if strings.HasSuffix(p, ".go") && !b.isManagedGoFile(p) {
			continue
		}
		filtered = append(filtered, p)
	}
	changed = filtered

	if len(changed) == 0 {
		return
	}

	var apiToBuild []string
	var pagesToBuild []string
	var goAPIChanged bool
	structural := b.isStructuralChange(changed)

	for _, p := range changed {
		if strings.HasSuffix(p, ".go") {
			goAPIChanged = true
			continue
		}
		if strings.Contains(filepath.ToSlash(p), "src/api/") {
			// Only compile files that are direct endpoints (ignore private
			// files starting with '_').
			if !strings.HasPrefix(filepath.Base(p), "_") && isAPIRouteSource(p) {
				apiToBuild = append(apiToBuild, p)
			}
		}
	}

	if !structural {
		affectedEntries := b.affectedPages(changed)
		for _, entry := range affectedEntries {
			if strings.Contains(filepath.ToSlash(entry), "src/api/") {
				apiToBuild = append(apiToBuild, entry)
			} else {
				pagesToBuild = append(pagesToBuild, entry)
			}
		}
	}

	apiToBuild = uniqueStrings(apiToBuild)
	pagesToBuild = uniqueStrings(pagesToBuild)

	var routes []string
	var patch map[string][]devTextPatch
	var diags []diag.Diagnostic
	addDiags := func(prefix string, err error) {
		for _, d := range DiagnosticsFromError(err) {
			if prefix != "" && d.Message != "" {
				d.Message = prefix + d.Message
			}
			diags = append(diags, d)
		}
	}

	if structural {
		printf("  %sProject structure or content changed; rebuilding all...%s\n", cYellow, cReset)
		b.devAct.SetKind(BuildKindFull)
		if err := b.BuildAll(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI := b.devTimer.time("api")
		if err := b.BuildAllAPI(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI()
		b.devAct.SetPages(b.builtPageCount())
		if hub != nil {
			hub.Publish(DevEvent{Type: "reload", Diagnostics: diags})
		}
		return
	}

	cssOnly := len(changed) > 0
	for _, p := range changed {
		if strings.ToLower(filepath.Ext(p)) != ".css" {
			cssOnly = false
			break
		}
	}

	if len(pagesToBuild) > 0 {
		seen := map[string]bool{}
		for _, p := range pagesToBuild {
			route := devRouteLabel(p, b.Cfg.PagesDir)
			if !seen[route] {
				seen[route] = true
				routes = append(routes, route)
			}
		}
		printf("  %sAffected pages:%s %v\n", cBlue, cReset, routes)
		if cssOnly {
			b.devAct.SetKind(BuildKindCSSOnly)
		} else {
			b.devAct.SetKind(BuildKindPartial)
		}
		b.devAct.SetPages(len(pagesToBuild))
		var before map[string][]byte
		if hub != nil && !cssOnly && !goAPIChanged && len(apiToBuild) == 0 && len(routes) <= 8 && len(routes) == len(pagesToBuild) && hub.staticEditsAllowed() {
			before = make(map[string][]byte)
			for _, route := range routes {
				if data := b.devLabelSource(route); data != nil {
					before[route] = data
				}
			}
		}
		results, err := b.BuildPages(pagesToBuild)
		if err == nil && len(before) > 0 && len(results) == len(routes) {
			patch = make(map[string][]devTextPatch)
			for _, r := range results {
				if r == nil || r.Mode != RenderSSG || r.ServerPage {
					continue
				}
				route := devRouteLabel(r.Page, b.Cfg.PagesDir)
				if old := before[route]; old != nil {
					if edits := devLabelPatch(old, b.devLabelSource(route)); len(edits) > 0 {
						patch[route] = edits
					}
				}
			}
		}
		if err != nil {
			fmt.Fprintf(b.stderr(), "  %sUI Compilation Error: %v%s\n", cRed, err, cReset)
			addDiags("UI: ", err)
		}
	}

	if b.needFullRebuild.Swap(false) {
		printf("  %sA page changed between static and request-time rendering; rebuilding all...%s\n", cYellow, cReset)
		b.devAct.SetKind(BuildKindFull)
		if err := b.BuildAll(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI := b.devTimer.time("api")
		if err := b.BuildAllAPI(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI()
		b.devAct.SetPages(b.builtPageCount())
		if hub != nil {
			hub.Publish(DevEvent{Type: "reload", Diagnostics: diags})
		}
		return
	}

	if len(apiToBuild) > 0 {
		printf("  %sCompiling changed API endpoints...%s\n", cCyan, cReset)
		b.devAct.SetKindIfUnset(BuildKindPartial)
		stopAPI := b.devTimer.time("api")
		if err := b.CompileAPIRoutes(apiToBuild); err != nil {
			fmt.Fprintf(b.stderr(), "  %sAPI Compilation Error: %v%s\n", cRed, err, cReset)
			addDiags("API: ", err)
		}
		stopAPI()
	}

	if goAPIChanged {
		printf("  %sCompiling changed Go API routes...%s\n", cCyan, cReset)
		b.devAct.SetKindIfUnset(BuildKindPartial)
		stopGo := b.devTimer.time("go-api")
		if err := b.BuildAllGoAPI(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sGo API Compilation Error: %v%s\n", cRed, err, cReset)
			addDiags("Go API: ", err)
		}
		stopGo()
	}

	if len(pagesToBuild) == 0 && len(apiToBuild) == 0 && !goAPIChanged {
		printf("  %sNo dependency tracking matches; rebuilding all...%s\n", cYellow, cReset)
		b.devAct.SetKind(BuildKindFull)
		if err := b.BuildAll(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI := b.devTimer.time("api")
		if err := b.BuildAllAPI(); err != nil {
			fmt.Fprintf(b.stderr(), "  %sError: %v%s\n", cRed, err, cReset)
			addDiags("", err)
		}
		stopAPI()
		b.devAct.SetPages(b.builtPageCount())
	}

	if hub != nil {
		hub.Publish(DevEvent{Type: "reload", Routes: routes, Diagnostics: diags, textPatch: patch, CSSOnly: cssOnly && len(diags) == 0})
	}
}

func uniqueStrings(slice []string) []string {
	keys := make(map[string]bool)
	var list []string
	for _, entry := range slice {
		if _, value := keys[entry]; !value {
			keys[entry] = true
			list = append(list, entry)
		}
	}
	return list
}

// watchedDirs returns every directory under root that should be watched,
// pruning the build output directory and other ignored directories.
func watchedDirs(root string, outDir string) ([]string, error) {
	var dirs []string
	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !d.IsDir() {
			return nil
		}
		if skippedDir(path) {
			return filepath.SkipDir
		}
		if isWithin(path, outDir) {
			return filepath.SkipDir
		}
		dirs = append(dirs, path)
		return nil
	})
	return dirs, err
}

// managedPath reports whether path is a location krate watches, i.e. not inside
// the build output directory or another ignored directory.
func managedPath(path string, outDir string) bool {
	if isWithin(path, outDir) {
		return false
	}
	return !skippedDir(path)
}

// internalName reports whether base is a krate-private or dotfile name. The
// compiler treats leading '_' (private pages/APIs/runtime components) and '.'
// (dotfiles) as internal everywhere, so the watcher must not rebuild on them -
// the SSR bundler, for one, writes transient _tmp_*.tsx sources into the
// source tree during each rebuild.
func internalName(path string) bool {
	base := filepath.Base(path)
	return strings.HasPrefix(base, "_") || strings.HasPrefix(base, ".")
}

// layoutOrLoadingFile reports whether path is a `_layout.*` or `loading.*`
// file. These are the only leading-underscore source files a user edits that
// affect a built page; every other `_`-prefixed name is a private/internal
// artifact the watcher must ignore (notably the SSR bundler's transient
// `_tmp_*` sources). Without this exemption, editing _layout.tsx would never
// rebuild the pages it wraps.
func layoutOrLoadingFile(path string) bool {
	base := filepath.Base(path)
	if strings.HasPrefix(base, "loading.") {
		return trackedFile(path)
	}
	for _, name := range layoutNames {
		if base == name {
			return true
		}
	}
	for _, name := range templateNames {
		if base == name {
			return true
		}
	}
	return false
}

// generatedDeclaration reports whether path is a declaration file krate writes
// into the source tree during a full build (`krate-env.d.ts`,
// `krate-content.d.ts`, and any other *.d.ts it emits). A full build rewrites
// these beside user source, so unless they are ignored the watcher sees its own
// output and rebuilds forever. User-authored .d.ts files never need a rebuild
// on their own either: they are consumed through the imports of tracked source,
// which will trigger a rebuild when they change.
func generatedDeclaration(path string) bool {
	return strings.HasSuffix(strings.ToLower(filepath.Base(path)), ".d.ts")
}

// skippedDir reports whether path lies within an ignored directory
// (node_modules, .git, .krate).
func skippedDir(path string) bool {
	for _, part := range strings.Split(filepath.ToSlash(path), "/") {
		switch part {
		case "node_modules", ".git", ".krate":
			return true
		}
	}
	return false
}

// watchedFile reports whether a change to path should trigger a rebuild: a
// tracked source extension, or any file (such as a url() image or font) that a
// built page recorded as a dependency.
func (b *Builder) watchedFile(path string) bool {
	if trackedFile(path) {
		return true
	}
	b.depMu.Lock()
	defer b.depMu.Unlock()
	return len(b.depGraph[path]) > 0
}

// ignoredChange reports whether a change to path (a directory when isDir) is
// git-ignored and outside every build's dependencies.
func (b *Builder) ignoredChange(ign *gitIgnores, path string, isDir bool) bool {
	b.depMu.Lock()
	dep := len(b.depGraph[path]) > 0
	if isDir && !dep {
		for f := range b.depGraph {
			if isWithin(f, path) {
				dep = true
				break
			}
		}
	}
	b.depMu.Unlock()
	return !dep && ign.ignored(path, isDir)
}

// externalDepDirs lists the directories of known dependencies that live outside
// the project root and outside node_modules.
func (b *Builder) externalDepDirs() []string {
	root := filepath.Clean(b.Root)
	b.depMu.Lock()
	defer b.depMu.Unlock()
	seen := map[string]bool{}
	var dirs []string
	for f := range b.depGraph {
		if !filepath.IsAbs(f) || isWithin(f, root) || strings.Contains(filepath.ToSlash(f), "/node_modules/") {
			continue
		}
		if d := filepath.Dir(f); !seen[d] {
			seen[d] = true
			dirs = append(dirs, d)
		}
	}
	sort.Strings(dirs)
	return dirs
}

// trackedFile reports whether path has an extension krate rebuilds on.
func trackedFile(path string) bool {
	switch strings.ToLower(filepath.Ext(path)) {
	case ".tsx", ".ts", ".jsx", ".js", ".md", ".mdx", ".css", ".json", ".go":
		return true
	}
	return false
}

func isDir(path string) bool {
	info, err := os.Stat(path)
	if err != nil {
		return false
	}
	return info.IsDir()
}

func isWithin(path, dir string) bool {
	rel, err := filepath.Rel(dir, path)
	if err != nil {
		return false
	}
	if rel == "." {
		return true
	}
	return rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

// bindServerListener binds the HTTP listener. A port that is already taken is
// an error naming the options that change it. With autoMove (the dev server
// on a port nobody asked for by flag) it moves to the next free port and says
// so instead, since a second dev server in another terminal is common.
func bindServerListener(host string, port int, autoMove bool) (net.Listener, error) {
	try := func(p int) (net.Listener, error) {
		addr := fmt.Sprintf(":%d", p)
		if host != "" {
			addr = net.JoinHostPort(host, strconv.Itoa(p))
		}
		return net.Listen("tcp", addr)
	}
	ln, err := try(port)
	if err == nil {
		return ln, nil
	}
	if !autoMove || port == 0 || !isAddrInUse(err) {
		if isAddrInUse(err) {
			return nil, fmt.Errorf("port %d is already in use (%w); stop the other process or choose another port with --port, server.port or devServer.port", port, err)
		}
		return nil, fmt.Errorf("listen on port %d: %w", port, err)
	}
	for next := port + 1; next <= port+50 && next <= 65535; next++ {
		if ln, nerr := try(next); nerr == nil {
			fmt.Fprintf(os.Stderr, "  %s! Port %d is in use, using %d instead%s\n", cYellow, port, next, cReset)
			return ln, nil
		}
	}
	return nil, fmt.Errorf("port %d is already in use and no free port was found in %d-%d; set devServer.port to a free port", port, port+1, port+50)
}

func isAddrInUse(err error) bool {
	return err != nil && strings.Contains(strings.ToLower(err.Error()), "address already in use") ||
		err != nil && strings.Contains(strings.ToLower(err.Error()), "only one usage of each socket address")
}
