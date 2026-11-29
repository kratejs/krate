package mcp

import (
	"context"
	"encoding/json"
	"fmt"
	"html"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/compiler/internal/build"
	"github.com/kratejs/krate/packages/compiler/internal/check"
	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/content"
	"github.com/kratejs/krate/packages/compiler/internal/docfind"
	"github.com/kratejs/krate/packages/compiler/internal/docs"
	"github.com/kratejs/krate/packages/compiler/internal/frontmatter"
	"github.com/kratejs/krate/packages/compiler/internal/kratedocs"
	"github.com/kratejs/krate/packages/compiler/internal/markdown"
	"github.com/kratejs/krate/packages/compiler/internal/plugin"
	"github.com/kratejs/krate/packages/compiler/internal/pluginapi"
	"github.com/kratejs/krate/packages/compiler/internal/routetypes"
)

// Options configures a Service.
type Options struct {
	Root string
	// ExtraRoots are additional read/index workspace roots. The primary Root
	// remains the build and write root.
	ExtraRoots []WorkspaceRoot
	Cfg        *config.Config
	Env        map[string]string
	Verbose    bool
	// AllowTasks enables gated tasks (dev, browser, typecheck, format, test)
	// on top of the policy file, e.g. from krate mcp --allow-tasks.
	AllowTasks []string
	// Tools selects the tool profile: "core" (default) or "all".
	Tools string
	// Reload re-reads the project config. When set, the service reloads it
	// after krate.config.* or tsconfig.json changes on disk.
	Reload func() (*config.Config, error)
}

// WorkspaceRoot is an additional multi-root workspace entry.
type WorkspaceRoot struct {
	Name string
	Path string
}

// Service implements the MCP tools and resources over one in-process Builder.
type Service struct {
	root                    string
	cfg                     *config.Config
	env                     map[string]string
	verbose                 bool
	builder                 *build.Builder
	policy                  *Policy
	notifyMu                sync.Mutex
	notifyResource          []func(string)
	notifyLog               []func(level, message string)
	auditMu                 sync.Mutex
	auditPath               string
	secretValues            []string
	policyLiteralRedactions []string
	roots                   []workspaceRoot
	index                   *workspaceIndex
	dev                     devManager
	ins                     insightState

	// cfgMu guards cfg and builder, which refreshConfig swaps after the
	// config files change. Tool calls hold it for reading.
	cfgMu    sync.RWMutex
	reload   func() (*config.Config, error)
	cfgStamp string
	// extraTasks and toolsOption come from the command line.
	extraTasks  []string
	toolsOption string
	cfgErr      error

	// runMu serializes write operations and build/check (which swap os.Stdout
	// during stdout capture) so concurrent requests never race.
	runMu sync.Mutex
}

// NewService creates a Service and its session Builder.
func NewService(opts Options) *Service {
	policy := loadPolicy(opts.Root)
	roots := []workspaceRoot{{Name: "", Path: opts.Root}}
	names := map[string]bool{}
	for _, extra := range opts.ExtraRoots {
		name := strings.TrimSpace(extra.Name)
		path := strings.TrimSpace(extra.Path)
		if path == "" {
			continue
		}
		if abs, err := filepath.Abs(path); err == nil {
			path = abs
		}
		if name == "" {
			name = filepath.Base(filepath.Clean(path))
		}
		if name == "" || names[name] {
			continue
		}
		names[name] = true
		roots = append(roots, workspaceRoot{Name: name, Path: path})
	}
	return &Service{
		root:                    opts.Root,
		cfg:                     opts.Cfg,
		env:                     opts.Env,
		verbose:                 opts.Verbose,
		builder:                 newBuilder(opts),
		policy:                  policy,
		auditPath:               policy.auditLogPath(),
		secretValues:            secretEnvValues(opts.Env),
		policyLiteralRedactions: append([]string(nil), policy.Redact...),
		roots:                   roots,
		index:                   newWorkspaceIndex(),
		reload:                  opts.Reload,
		extraTasks:              opts.AllowTasks,
		toolsOption:             opts.Tools,
		cfgStamp:                configStamp(opts.Root, opts.Cfg),
	}
}

// newBuilder constructs a Builder. Each build-scoped operation gets a fresh
// one because BuildAll closes plugin subprocesses on completion, so a Builder
// is not safely reusable across builds.
func newBuilder(opts Options) *build.Builder {
	b := build.New(opts.Root, opts.Cfg)
	b.Verbose = opts.Verbose
	b.Env = opts.Env
	return b
}

func (s *Service) workspaceRoots() []workspaceRoot {
	return append([]workspaceRoot(nil), s.roots...)
}

func (s *Service) findWorkspaceRoot(name string) (workspaceRoot, bool) {
	for _, root := range s.roots {
		if root.Name == name {
			return root, true
		}
	}
	return workspaceRoot{}, false
}

// resolveWorkspacePath resolves a path in the primary root or a secondary root
// addressed as `name:path`. Absolute paths and traversal are rejected.
func (s *Service) resolveWorkspacePath(target string) (abs, rel, root string, err error) {
	if i := strings.IndexByte(target, ':'); i > 0 {
		rootName := target[:i]
		if wr, ok := s.findWorkspaceRoot(rootName); ok && rootName != "" {
			clean := target[i+1:]
			if clean == "" {
				return "", "", "", fmt.Errorf("empty path")
			}
			abs, rel, err = resolveWithinRoot(wr.Path, clean)
			return abs, rel, rootName, err
		}
	}
	abs, rel, err = s.resolveProjectPath(target)
	if err != nil {
		if la, lr, ok := s.linkedPackagePath(target); ok {
			return la, lr, "", nil
		}
	}
	return abs, rel, "", err
}

// linkedPackagePath allows reading inside a package that node_modules links
// to from outside the project (pnpm workspaces, npm link), so an agent can
// read a dependency's types and README. Only node_modules/<pkg> or
// node_modules/@scope/<pkg> links to a directory with a package.json qualify,
// the path keeps its lexical node_modules/... form for the policy checks, and
// writes never use this (resolveEditTarget does not call it).
func (s *Service) linkedPackagePath(target string) (abs, rel string, ok bool) {
	clean := normalizeRel(filepath.ToSlash(target))
	if filepath.IsAbs(target) || strings.Contains(clean, "\x00") {
		return "", "", false
	}
	parts := strings.Split(clean, "/")
	for _, part := range parts {
		if part == ".." || part == "" {
			return "", "", false
		}
	}
	if len(parts) < 2 || parts[0] != "node_modules" {
		return "", "", false
	}
	pkgLen := 2
	if strings.HasPrefix(parts[1], "@") {
		pkgLen = 3
	}
	if len(parts) < pkgLen {
		return "", "", false
	}
	pkgDir := filepath.Join(s.root, filepath.FromSlash(strings.Join(parts[:pkgLen], "/")))
	info, err := os.Lstat(pkgDir)
	if err != nil || info.Mode()&os.ModeSymlink == 0 {
		return "", "", false
	}
	real, err := filepath.EvalSymlinks(pkgDir)
	if err != nil {
		return "", "", false
	}
	if st, err := os.Stat(filepath.Join(real, "package.json")); err != nil || st.IsDir() {
		return "", "", false
	}
	// Inside the package, links must not lead out of it.
	full := filepath.Join(real, filepath.FromSlash(strings.Join(parts[pkgLen:], "/")))
	if resolved, ok := evalDeepest(full); !ok || !withinDir(real, resolved) {
		return "", "", false
	}
	if s.policy != nil && s.policy.deniedLexical(clean) {
		return "", "", false
	}
	return filepath.Join(s.root, filepath.FromSlash(clean)), clean, true
}

// withinDir reports whether p is dir or below it.
func withinDir(dir, p string) bool {
	back, err := filepath.Rel(dir, p)
	return err == nil && back != ".." && !strings.HasPrefix(back, ".."+string(filepath.Separator))
}

func resolveWithinRoot(root, target string) (abs, rel string, err error) {
	if target == "" {
		return "", "", fmt.Errorf("empty path")
	}
	if filepath.IsAbs(target) {
		return "", "", fmt.Errorf("invalid path: %s", target)
	}
	clean := filepath.ToSlash(target)
	if strings.Contains(clean, "\x00") {
		return "", "", fmt.Errorf("invalid path: %s", target)
	}
	abs, err = pluginapi.SafeJoin(root, clean)
	if err != nil {
		return "", "", fmt.Errorf("invalid path (outside the workspace root): %s", target)
	}
	pr, relErr := filepath.Rel(root, abs)
	if relErr != nil {
		return "", "", fmt.Errorf("invalid path (outside the workspace root): %s", target)
	}
	return abs, filepath.ToSlash(pr), nil
}

// Register installs every tool, resource, template, prompt, and completion on
// the MCP server.
func (s *Service) Register(srv *Server) {
	s.notifyMu.Lock()
	s.notifyResource = append(s.notifyResource, srv.NotifyResourceUpdated)
	s.notifyLog = append(s.notifyLog, srv.NotifyLog)
	s.notifyMu.Unlock()
	srv.SetRedactor(s.redact)
	srv.SetAuditHook(s.recordAudit)
	// read tools
	s.reg(srv, Tool{
		Name:        "list_routes",
		Description: "List every route in the project with its source file, render mode, and dynamic params.",
		InputSchema: objSchema(nil),
		Annotations: readOnlyAnnotations("List Routes"),
		Handler:     s.toolListRoutes,
	})
	s.reg(srv, Tool{
		Name:        "read_page",
		Description: "Read a page by route (e.g. /about) or source path. Returns the requested format(s): source (raw file text), ast (kind-tagged document), or html (rendered output when built).",
		InputSchema: objSchema(map[string]any{
			"route":  strSchema("Route path or page source path"),
			"source": strSchema("Page source path (alternative to route)"),
			"format": enumSchema("What to return (default \"source\")", "source", "ast", "html", "all"),
		}),
		Annotations: readOnlyAnnotations("Read Page"),
		Handler:     s.toolReadPage,
	})
	s.reg(srv, Tool{
		Name:        "search_docs",
		Description: "Search Krate's own framework documentation (embedded in the compiler) for a query, returning ranked pages with short excerpts. Searches Krate usage - not the current project's content. Pass slug (from a result) to read that whole page in chunks, or full:true to include the start of each hit's text.",
		InputSchema: objSchema(map[string]any{
			"query":    strSchema("Search query (required unless slug is given)"),
			"slug":     strSchema("Read one docs page by slug from an earlier result, e.g. features/server-actions"),
			"offset":   numSchema("Character offset when reading a page by slug (use nextOffset)"),
			"limit":    numSchema("Maximum results (default 8)"),
			"full":     boolSchema("Include up to 6000 characters of each hit's cleaned text (24000 in total; default false)"),
			"maxChars": numSchema("Excerpt window size in characters (default 240; only affects excerpt, not full)"),
		}),
		Annotations: readOnlyAnnotations("Search Docs"),
		Handler:     s.toolSearchDocs,
	})
	s.reg(srv, Tool{
		Name:        "build",
		Description: "Build the site and return diagnostics plus a per-route summary. Read-only with respect to source files.",
		InputSchema: objSchema(nil),
		Annotations: rebuildToolAnnotations("Build Site"),
		Handler:     s.toolBuild,
	})
	s.reg(srv, Tool{
		Name:        "check",
		Description: "Run the compiler-enforced quality gates (a11y/SEO/perf) against the site, building first when needed.",
		InputSchema: objSchema(nil),
		Annotations: rebuildToolAnnotations("Run Quality Checks"),
		Handler:     s.toolCheck,
	})
	s.reg(srv, Tool{
		Name:        "run_task",
		Description: "Run an allowlisted project task: build, check, test, or typecheck. build/check run in-process; test/typecheck run the project's npm script without a shell.",
		InputSchema: objSchema(map[string]any{
			"task": enumSchema("Task to run", "build", "check", "test", "typecheck"),
		}, "task"),
		Annotations: rebuildToolAnnotations("Run Task"),
		Handler:     s.toolRunTask,
	})
	s.reg(srv, Tool{
		Name:        "explain",
		Description: "Explain a route from the compiled site graph: render mode, source, dependencies, dependents, and emitted output files. Builds the site to populate the graph.",
		InputSchema: objSchema(map[string]any{
			"route": strSchema("Route path, e.g. /about"),
		}, "route"),
		Annotations: readOnlyAnnotations("Explain Route"),
		Handler:     s.toolExplain,
	})

	s.reg(srv, Tool{
		Name:        "search_project",
		Description: "Search project source and content files (literal or regex) with optional glob, context lines, and pagination.",
		InputSchema: objSchema(map[string]any{
			"query":         strSchema("Text or regular expression to find"),
			"regex":         boolSchema("Treat query as a regular expression (default false)"),
			"caseSensitive": boolSchema("Case-sensitive search (default false)"),
			"glob":          strSchema("Optional path glob, e.g. src/**/*.tsx"),
			"root":          strSchema("Optional workspace root name"),
			"context":       numSchema("Context lines before and after each match (default 2, max 10)"),
			"limit":         numSchema("Maximum matches (default 100, max 500)"),
			"cursor":        strSchema("Opaque cursor from a previous search_project result"),
		}, "query"),
		Annotations: readOnlyAnnotations("Search Project"),
		Handler:     s.toolSearchProject,
	})
	s.reg(srv, Tool{
		Name:        "read_files",
		Description: "Read several project files in one call, with per-file byte caps and policy checks.",
		InputSchema: objSchema(map[string]any{
			"path":  strSchema("Single project-relative path"),
			"paths": map[string]any{"type": "array", "items": strSchema("Project-relative path")},
			"root":  strSchema("Optional workspace root name applied to unprefixed paths"),
		}),
		Annotations: readOnlyAnnotations("Read Files"),
		Handler:     s.toolReadFiles,
	})
	s.reg(srv, Tool{
		Name:        "get_diagnostics",
		Description: "Run a build and then the quality checks, returning structured diagnostics with file, line/column, code, severity, hint and source: \"build\" for compile errors that fail the build, \"check\" for a11y/SEO/perf findings on the built pages. Pass check:false for build errors only.",
		InputSchema: objSchema(map[string]any{
			"check": boolSchema("Also run quality checks (default true)"),
			"route": strSchema("Optional route filter for check findings"),
		}),
		Annotations: rebuildToolAnnotations("Get Diagnostics"),
		Handler:     s.toolGetDiagnostics,
	})
	s.reg(srv, Tool{
		Name:        "find_references",
		Description: "Find source references to a symbol across project files. Returns file, line, column, and surrounding context.",
		InputSchema: objSchema(map[string]any{
			"symbol":            strSchema("Symbol or identifier to find"),
			"root":              strSchema("Optional workspace root name"),
			"glob":              strSchema("Optional path glob"),
			"context":           numSchema("Context lines (default 1)"),
			"limit":             numSchema("Maximum references (default 100)"),
			"includeDefinition": boolSchema("Include declaration sites in references (default true)"),
		}, "symbol"),
		Annotations: readOnlyAnnotations("Find References"),
		Handler:     s.toolFindReferences,
	})
	s.reg(srv, Tool{
		Name:        "workspace_symbols",
		Description: "Search the incremental semantic symbol index across the primary root and configured multi-root workspaces. Returns declarations with kind, exported state, root, path, and location.",
		InputSchema: objSchema(map[string]any{
			"query":  strSchema("Case-insensitive name substring (optional)"),
			"kind":   enumSchema("Declaration kind filter", "function", "class", "variable"),
			"root":   strSchema("Optional workspace root name"),
			"glob":   strSchema("Optional path glob inside the root"),
			"limit":  numSchema("Maximum symbols (default 200, max 1000)"),
			"cursor": strSchema("Opaque cursor from a previous workspace_symbols result"),
		}),
		Annotations: readOnlyAnnotations("Workspace Symbols"),
		Handler:     s.toolWorkspaceSymbols,
	})
	s.reg(srv, Tool{
		Name:        "impact",
		Description: "Show routes affected by a source file, or the dependencies and dependents of a route, using the compiled site graph.",
		InputSchema: objSchema(map[string]any{
			"path":  strSchema("Project-relative source path"),
			"route": strSchema("Route path"),
		}),
		Annotations: readOnlyAnnotations("Impact Analysis"),
		Handler:     s.toolImpact,
	})
	s.reg(srv, Tool{
		Name:        "git_diff",
		Description: "What changed in the working tree since the last commit: branch, HEAD, every modified, added, deleted and untracked file, and a unified diff against HEAD (bounded by maxBytes). Use it for 'what did I just change' and 'my last change broke X'. Files the policy protects are named but never diffed. Outside a git repository it lists the MCP edit history instead.",
		InputSchema: objSchema(map[string]any{
			"path":     strSchema("Limit to one project-relative file or directory"),
			"maxBytes": numSchema("Maximum diff bytes (default 20000)"),
		}),
		Annotations: readOnlyAnnotations("Git Diff"),
		Handler:     s.toolGitDiff,
	})
	s.reg(srv, Tool{
		Name:        "list_changes",
		Description: "List recent MCP transactions, including their IDs, files, timestamps, and undone state.",
		InputSchema: objSchema(map[string]any{
			"limit":  numSchema("Maximum transactions (default 10)"),
			"cursor": strSchema("Opaque cursor from a previous list_changes result"),
		}),
		Annotations: readOnlyAnnotations("List Changes"),
		Handler:     s.toolListChanges,
	})
	s.reg(srv, Tool{
		Name:        "get_history",
		Description: "Alias for list_changes: recent transaction history for undo and audit.",
		InputSchema: objSchema(map[string]any{
			"limit":  numSchema("Maximum transactions (default 10)"),
			"cursor": strSchema("Opaque cursor from a previous get_history result"),
		}),
		Annotations: readOnlyAnnotations("Get History"),
		Handler:     s.toolListChanges,
	})

	// write tools (dry-run by default)
	s.reg(srv, Tool{
		Name:        "create_page",
		Description: "Create a new page from a template (static, content-list, detail) + optional content entry and layout. Returns a unified diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"route":        strSchema("Route path, e.g. /pricing or /blog/[slug], or a source path under pagesDir"),
			"template":     enumSchema("Page template (default static)", "static", "content-list", "detail", "blank"),
			"title":        strSchema("Page title used by the static template"),
			"collection":   strSchema("Content collection name for content-list/detail templates"),
			"contentEntry": objOnlySchema("For content-backed templates: a single entry { slug, data or frontmatter fields } to author alongside the page"),
			"content":      strSchema("Full page source override (when provided, template is ignored)"),
			"withLayout":   boolSchema("Create _layout.tsx if it does not exist (default false)"),
			"apply":        boolSchema("Write the files (default false: dry-run)"),
		}, "route"),
		Annotations: additiveToolAnnotations("Create Page"),
		Handler:     s.toolCreatePage,
	})
	s.reg(srv, Tool{
		Name:        "edit_file",
		Description: "Edit any project file directly (pages, components, CSS, API routes, content, docs): provide content for a full-file replace, or find+replace for a targeted edit. Returns a unified diff unless apply=true. Editable JS/TS source is re-parsed and the edit is refused if it would not parse.",
		InputSchema: objSchema(map[string]any{
			"path":           strSchema("Project-relative file path (e.g. src/pages/about.tsx, src/styles/main.css, src/content/blog/hello.md)"),
			"route":          strSchema("A page route (e.g. /about) instead of path; a project-relative path also works here"),
			"content":        strSchema("Full new file content (full replace; creates the file when it does not exist)"),
			"find":           strSchema("Exact text to replace; must match once unless replaceAll is true"),
			"replace":        strSchema("Replacement text for find"),
			"replaceAll":     boolSchema("Allow replacing all occurrences of find (default false)"),
			"expectedSha256": strSchema("Optional SHA-256 of the content the caller read; refuses stale edits"),
			"expectedMtime":  numSchema("Optional file mtime (Unix seconds); refuses stale edits"),
			"apply":          boolSchema("Write the file (default false: dry-run)"),
		}),
		Annotations: destructiveToolAnnotations("Edit File"),
		Handler:     s.toolEditFile,
	})
	s.reg(srv, Tool{
		Name:        "apply_patch",
		Description: "Apply a unified diff to one or many files as one atomic transaction. Context must match exactly. Supports create, modify, delete, and rename. Returns a dry-run diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"patch":    strSchema("Unified diff text (git-style ---/+++/@@ format)"),
			"expected": objOnlySchema("Optional map of project-relative path to expected SHA-256"),
			"apply":    boolSchema("Apply the patch (default false: dry-run)"),
		}, "patch"),
		Annotations: destructiveToolAnnotations("Apply Patch"),
		Handler:     s.toolApplyPatch,
	})
	s.reg(srv, Tool{
		Name:        "batch_edit",
		Description: "Apply a list of source operations (create/replace/delete/move) as one atomic transaction. Each operation may include expectedSha256. Returns a combined diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"edits": map[string]any{
				"type":        "array",
				"description": "Operations: {path, content|find+replace|delete|to, expectedSha256?, replaceAll?}",
				"items":       objOnlySchema("One file operation"),
			},
			"apply": boolSchema("Apply the operations (default false: dry-run)"),
		}, "edits"),
		Annotations: destructiveToolAnnotations("Batch Edit"),
		Handler:     s.toolBatchEdit,
	})
	s.reg(srv, Tool{
		Name:        "undo",
		Description: "Undo the most recent applied MCP transaction. Refuses if the affected files changed afterward unless force=true.",
		InputSchema: objSchema(map[string]any{
			"id":    strSchema("Transaction ID (omit for the most recent)"),
			"force": boolSchema("Undo even when files changed after the transaction (default false)"),
		}),
		Annotations: destructiveToolAnnotations("Undo Last Edit"),
		Handler:     s.toolUndo,
	})
	s.reg(srv, Tool{
		Name:        "apply_fix",
		Description: "Apply an explicit repair to a source file (find/replace) with expected-hash protection. Use the diagnostic data from get_diagnostics to choose the edit.",
		InputSchema: objSchema(map[string]any{
			"path":           strSchema("Project-relative path"),
			"route":          strSchema("Route path (alternative to path)"),
			"find":           strSchema("Exact text to replace"),
			"replace":        strSchema("Replacement text"),
			"expectedSha256": strSchema("Optional expected source hash"),
			"apply":          boolSchema("Apply the fix (default false: dry-run)"),
		}, "find"),
		Annotations: destructiveToolAnnotations("Apply Fix"),
		Handler:     s.toolApplyFix,
	})
	s.reg(srv, Tool{
		Name:        "apply_safe_fixes",
		Description: "Apply the compiler's conservative codemods through a policy-checked transaction: lowercase events (KR5002), ignored form defaults (KR5005), and contentEditable onChange (KR5007). Dry-run by default; filter by codes and paths.",
		InputSchema: objSchema(map[string]any{
			"codes": map[string]any{"type": "array", "items": strSchema("Diagnostic code, e.g. KR5002")},
			"paths": map[string]any{"type": "array", "items": strSchema("Project-relative path or glob, e.g. src/pages/**")},
			"apply": boolSchema("Write the fixes (default false: dry-run)"),
		}),
		Annotations: destructiveToolAnnotations("Apply Safe Fixes"),
		Handler:     s.toolApplySafeFixes,
	})
	s.reg(srv, Tool{
		Name:        "format_file",
		Description: "Format a TypeScript/JavaScript source file with the project's own prettier or biome. Needs \"format\" in allowTasks. Returns a diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"path":           strSchema("Project-relative path"),
			"route":          strSchema("Route path (alternative to path)"),
			"expectedSha256": strSchema("Optional expected source hash"),
			"apply":          boolSchema("Write the formatted file (default false: dry-run)"),
		}),
		Annotations: destructiveToolAnnotations("Format File"),
		Handler:     s.toolFormatFile,
	})
	s.reg(srv, Tool{
		Name:        "list_files",
		Description: "List project files (project-relative paths), skipping node_modules/.git/dist by default. Filter with glob (supports * and **). Use this to discover components, styles, and assets before reading or editing.",
		InputSchema: objSchema(map[string]any{
			"dir":           strSchema("Directory to list, relative to the project root (default: the whole project)"),
			"root":          strSchema("Optional workspace root name"),
			"glob":          strSchema("Optional path glob filter, e.g. src/components/**/*.tsx"),
			"recursive":     boolSchema("Recurse into subdirectories (default true)"),
			"includeDenied": boolSchema("Include paths the policy denies (default false)"),
			"limit":         numSchema("Maximum files per page (default 500)"),
			"cursor":        strSchema("Opaque cursor from a previous list_files result"),
		}),
		Annotations: readOnlyAnnotations("List Files"),
		Handler:     s.toolListFiles,
	})
	s.reg(srv, Tool{
		Name:        "read_file",
		Description: "Read any project file by project-relative path. Returns text content (with a language hint) or a binary marker. Sensitive paths (environment files, keys) are refused unless allowed in .krate/mcp.json.",
		InputSchema: objSchema(map[string]any{
			"path": strSchema("Project-relative path, e.g. src/components/ui/button.tsx"),
			"root": strSchema("Optional workspace root name for an unprefixed path"),
		}, "path"),
		Annotations: readOnlyAnnotations("Read File"),
		Handler:     s.toolReadFile,
	})
	s.reg(srv, Tool{
		Name:        "create_file",
		Description: "Create a new project file. Refuses to overwrite an existing file (use edit_file to modify), respects the write policy, and parse-gates editable source. Returns a unified diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"path":    strSchema("Project-relative path to create"),
			"content": strSchema("Full file content"),
			"apply":   boolSchema("Write the file (default false: dry-run)"),
		}, "path", "content"),
		Annotations: additiveToolAnnotations("Create File"),
		Handler:     s.toolCreateFile,
	})
	s.reg(srv, Tool{
		Name:        "delete_file",
		Description: "Delete a project file (files only). Respects the write policy. Returns a preview unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"path":  strSchema("Project-relative path to delete"),
			"apply": boolSchema("Delete the file (default false: dry-run)"),
		}, "path"),
		Annotations: destructiveToolAnnotations("Delete File"),
		Handler:     s.toolDeleteFile,
	})
	s.reg(srv, Tool{
		Name:        "move_file",
		Description: "Move or rename a project file. Respects the write policy for both endpoints. Returns a preview unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"from":  strSchema("Current project-relative path"),
			"to":    strSchema("New project-relative path"),
			"apply": boolSchema("Perform the move (default false: dry-run)"),
		}, "from", "to"),
		Annotations: destructiveToolAnnotations("Move File"),
		Handler:     s.toolMoveFile,
	})
	s.reg(srv, Tool{
		Name:        "create_component",
		Description: "Scaffold a Krate component (client, static, or server) under src/components/<kebab-name>/, optionally with a companion .css file. Returns a unified diff unless apply=true. Use read_file/edit_file for further changes.",
		InputSchema: objSchema(map[string]any{
			"name":    strSchema("PascalCase component name, e.g. StatusBadge"),
			"kind":    enumSchema("Component tier (default client)", "client", "static", "server"),
			"dir":     strSchema("Base directory (default src/components)"),
			"withCss": boolSchema("Also create a companion CSS file (default false)"),
			"apply":   boolSchema("Write the file(s) (default false: dry-run)"),
		}, "name"),
		Annotations: additiveToolAnnotations("Create Component"),
		Handler:     s.toolCreateComponent,
	})
	s.reg(srv, Tool{
		Name:        "read_content",
		Description: "Read content-collection entries. With only a collection, lists its entries (slug + path + frontmatter). With a slug, returns the full entry: raw content, parsed frontmatter, and markdown body.",
		InputSchema: objSchema(map[string]any{
			"collection": strSchema("Collection name as configured under content: in krate.config.ts or contributed by a plugin (e.g. docs)"),
			"slug":       strSchema("Entry slug to read, e.g. hello-world or guides/advanced (omit to list)"),
		}, "collection"),
		Annotations: readOnlyAnnotations("Read Content"),
		Handler:     s.toolReadContent,
	})
	s.reg(srv, Tool{
		Name:        "create_content",
		Description: "Create a new entry in a content collection (configured under content: in krate.config.ts or contributed by a plugin, e.g. the docs collection). Validates the frontmatter against the collection schema, refuses existing entries, and returns a unified diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"collection": strSchema("Collection name (e.g. blog, or docs when the docs plugin contributes it)"),
			"slug":       strSchema("Entry slug (e.g. hello-world or guides/advanced)"),
			"data":       objOnlySchema("Frontmatter fields, validated against the collection's schema"),
			"body":       strSchema("Markdown body of the entry"),
			"apply":      boolSchema("Write the entry (default false: dry-run)"),
		}, "collection", "slug"),
		Annotations: additiveToolAnnotations("Create Content Entry"),
		Handler:     s.toolCreateContent,
	})
	s.reg(srv, Tool{
		Name:        "edit_content",
		Description: "Edit an existing content entry. Modes: full-file replace via content, frontmatter rewrite via data (body kept unless body is given), or a targeted find+replace. Re-parses the result and refuses edits whose frontmatter violates the collection schema. Returns a unified diff unless apply=true.",
		InputSchema: objSchema(map[string]any{
			"collection": strSchema("Collection name (e.g. blog, or docs when the docs plugin contributes it)"),
			"slug":       strSchema("Entry slug (e.g. hello-world or guides/advanced)"),
			"content":    strSchema("Full new entry content (frontmatter + body)"),
			"data":       objOnlySchema("Frontmatter fields to write (merged over existing; body preserved unless body is given)"),
			"body":       strSchema("New markdown body (only used with data)"),
			"find":       strSchema("Exact text to replace; must match once unless replaceAll is true"),
			"replace":    strSchema("Replacement text for find"),
			"replaceAll": boolSchema("Allow replacing all occurrences of find (default false)"),
			"apply":      boolSchema("Write the edit (default false: dry-run)"),
		}, "collection", "slug"),
		Annotations: destructiveToolAnnotations("Edit Content Entry"),
		Handler:     s.toolEditContent,
	})

	s.registerInsightTools(srv)
	s.registerJSXTools(srv)

	// resources
	srv.RegisterResource(Resource{
		URI:         "krate://routes",
		Name:        "routes",
		Description: "Every route in the project (JSON).",
		MIMEType:    "application/json",
		Read: func(ctx context.Context, uri string) (ResourceContents, *rpcError) {
			routes, err := s.builder.RouteList()
			if err != nil {
				return ResourceContents{}, Errorf("listing routes: %v", err)
			}
			return jsonResource(uri, routes)
		},
	})
	srv.RegisterResource(Resource{
		URI:         "krate://content",
		Name:        "content",
		Description: "Typed content collections and their entries (JSON).",
		MIMEType:    "application/json",
		Read:        s.readContentResource,
	})
	srv.RegisterResource(Resource{
		URI:         "krate://manifest",
		Name:        "manifest",
		Description: "The built site manifest (JSON); empty when the site is unbuilt.",
		MIMEType:    "application/json",
		Read:        s.readManifestResource,
	})
	srv.RegisterResource(Resource{
		URI:         "krate://config",
		Name:        "config",
		Description: "The resolved Krate config, curated (relative paths, no env values).",
		MIMEType:    "application/json",
		Read:        s.readConfigResource,
	})
	srv.RegisterResource(Resource{
		URI:         "krate://graph",
		Name:        "graph",
		Description: "The compiled site graph: routes with mode, dependencies, dependents, and emitted output files (JSON).",
		MIMEType:    "application/json",
		Read:        s.readGraphResource,
	})
	srv.RegisterResourceTemplate(&ResourceTemplate{
		URITemplate: "krate://page/{route}",
		Name:        "page",
		Title:       "Page by route",
		Description: "A single page by route, e.g. krate://page/about.",
		MIMEType:    "application/json",
		Read:        s.readPageTemplate,
	})
	srv.RegisterResourceTemplate(&ResourceTemplate{
		URITemplate: "krate://docs/{slug}",
		Name:        "docs",
		Title:       "Krate documentation page",
		Description: "A Krate framework documentation page by slug, e.g. krate://docs/features/mcp or krate://docs/cli. Slugs come from search_docs.",
		MIMEType:    "text/markdown",
		Read:        s.readDocsTemplate,
	})

	// prompts
	srv.RegisterPrompt(s.promptAddPage())
	srv.RegisterPrompt(s.promptPublishContent())
	srv.RegisterPrompt(s.promptFixChecks())
	srv.RegisterPrompt(s.promptRepairDiagnostics())
	srv.RegisterPrompt(s.promptRefactor())
	srv.RegisterPrompt(s.promptAuditDependencies())
	srv.RegisterPrompt(s.promptScaffoldComponent())
	srv.RegisterPrompt(s.promptExplore())
	s.registerInsightPrompts(srv)
	profile, gated := s.hiddenTools()
	for _, name := range append(profile, gated...) {
		srv.HideTool(name)
	}
	srv.SetInstructions(s.instructions())

	// completions
	srv.RegisterCompletion("ref/resource", "krate://page/{route}", "route", s.completeRoutes)
	srv.RegisterCompletion("ref/resource", "krate://docs/{slug}", "slug", s.completeDocSlugs)
	srv.RegisterCompletion("ref/prompt", "add-page", "template", s.completeTemplates)
	srv.RegisterCompletion("ref/prompt", "add-page", "collection", s.completeCollections)
	srv.RegisterCompletion("ref/prompt", "add-page", "route", s.completeRoutes)
	srv.RegisterCompletion("ref/prompt", "publish-content", "collection", s.completeCollections)
	srv.RegisterCompletion("ref/tool", "edit_file", "route", s.completeRoutes)
	srv.RegisterCompletion("ref/tool", "edit_file", "path", s.completeRoutes)
	srv.RegisterCompletion("ref/tool", "read_page", "route", s.completeRoutes)
	srv.RegisterCompletion("ref/tool", "explain", "route", s.completeRoutes)
	srv.RegisterCompletion("ref/tool", "read_content", "collection", s.completeCollections)
	srv.RegisterCompletion("ref/tool", "read_content", "slug", s.completeContentSlugs)
	srv.RegisterCompletion("ref/tool", "create_content", "collection", s.completeCollections)
	srv.RegisterCompletion("ref/tool", "create_content", "slug", s.completeContentSlugs)
	srv.RegisterCompletion("ref/tool", "edit_content", "collection", s.completeCollections)
	srv.RegisterCompletion("ref/tool", "edit_content", "slug", s.completeContentSlugs)
}

// read tools

func (s *Service) notifyChangedResources() {
	s.notifyMu.Lock()
	fns := append([]func(string){}, s.notifyResource...)
	s.notifyMu.Unlock()
	for _, uri := range []string{"krate://manifest", "krate://routes", "krate://graph", "krate://content"} {
		for _, fn := range fns {
			fn(uri)
		}
	}
}

func (s *Service) logMessage(level, message string) {
	s.notifyMu.Lock()
	fns := append([]func(string, string){}, s.notifyLog...)
	s.notifyMu.Unlock()
	for _, fn := range fns {
		fn(level, message)
	}
}

func (s *Service) toolListRoutes(ctx context.Context, _ map[string]any) (ToolResult, *rpcError) {
	routes, err := s.builder.RouteList()
	if err != nil {
		return ErrorResult("listing routes: " + err.Error()), nil
	}
	return JSONResult(map[string]any{"count": len(routes), "routes": routes})
}

func (s *Service) toolReadPage(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	target := argString(args, "route")
	if target == "" {
		target = argString(args, "source")
	}
	if target == "" {
		return ErrorResult("provide route or source"), nil
	}
	format := build.PageDetailFormat(argString(args, "format"))
	switch format {
	case "", build.FormatSource, build.FormatAST, build.FormatHTML, build.FormatAll:
	default:
		return ErrorResult("format must be one of: source, ast, html, all"), nil
	}
	if format == "" {
		format = build.FormatSource
	}
	lookup := target
	if s.looksLikeSourcePath(target) {
		if filepath.IsAbs(target) {
			rel, rerr := filepath.Rel(s.root, target)
			if rerr != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
				return ErrorResult("refusing to read outside the project: " + target), nil
			}
			target = rel
		}
		abs, rel, rerr := s.resolveProjectPath(target)
		if rerr != nil {
			return ErrorResult(rerr.Error()), nil
		}
		if s.policy != nil && s.policy.denied(rel) {
			return ErrorResult("refusing to read " + rel + ": it " + s.policy.deniedReason(rel)), nil
		}
		lookup = abs
	}
	detail, err := s.builder.PageDetailFor(lookup, format)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	if detail.SourcePath != "" {
		rel, rerr := filepath.Rel(s.root, detail.SourcePath)
		if rerr != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
			return ErrorResult("refusing to read outside the project: " + detail.SourcePath), nil
		}
		if s.policy != nil && s.policy.denied(rel) {
			return ErrorResult("refusing to read " + rel + ": it " + s.policy.deniedReason(rel)), nil
		}
	}
	return JSONResult(detail)
}

func (s *Service) looksLikeSourcePath(target string) bool {
	if !strings.ContainsAny(target, `/\`) {
		return false
	}
	switch strings.ToLower(filepath.Ext(target)) {
	case ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".md", ".mdx":
		return true
	}
	return false
}

// Bounds for docs text returned by search_docs, so a result stays well under
// the tool-output limits of MCP clients.
const (
	docsPageChunk  = 12000
	docsFullPerHit = 6000
	docsFullBudget = 24000
)

func (s *Service) toolSearchDocs(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	if slug := strings.TrimSpace(argString(args, "slug")); slug != "" {
		return readDocsPage(slug, argInt(args, "offset", 0))
	}
	query := strings.TrimSpace(argString(args, "query"))
	if query == "" {
		return ErrorResult("provide query (words to search for) or slug (a page from an earlier result)"), nil
	}
	limit := 8
	if v, ok := args["limit"].(float64); ok && v > 0 {
		limit = int(v)
	}
	if limit > 50 {
		limit = 50
	}
	maxChars := 240
	if v, ok := args["maxChars"].(float64); ok && v > 0 {
		maxChars = int(v)
	}
	if maxChars < 80 {
		maxChars = 80
	}
	if maxChars > 4000 {
		maxChars = 4000
	}
	full := argBool(args, "full", false)

	pages := kratedocs.Pages()
	if len(pages) == 0 {
		return JSONResult(map[string]any{"query": query, "results": []any{}})
	}
	results, err := docfind.Search(ctx, docs.BuildSearchDocuments(pages), query, limit)
	if err != nil {
		return ErrorResult("searching docs: " + err.Error()), nil
	}

	// Index the framework pages by slug so results can carry a stable slug and
	// a project-independent docs URL.
	byHref := map[string]kratedocs.Doc{}
	for _, d := range kratedocs.Docs() {
		byHref[docs.PageURL(d.Page.Path)] = d
	}

	type hit struct {
		Title      string   `json:"title"`
		Slug       string   `json:"slug"`
		Path       string   `json:"path"`
		Resource   string   `json:"resource"`
		Excerpt    string   `json:"excerpt"`
		Content    string   `json:"content,omitempty"`
		Truncated  bool     `json:"contentTruncated,omitempty"`
		Tags       []string `json:"tags,omitempty"`
		Categories []string `json:"categories,omitempty"`
	}
	hits := make([]hit, 0, len(results))
	budget := docsFullBudget
	truncated := false
	for _, r := range results {
		h := hit{Title: r.Title, Path: r.Href}
		if d, ok := byHref[r.Href]; ok {
			body := cleanDocBody(d)
			h.Slug = d.Slug
			h.Resource = "krate://docs/" + d.Slug
			h.Excerpt = excerpt(body, query, maxChars)
			if full && budget > 0 {
				h.Content, h.Truncated = clipRunes(body, min(docsFullPerHit, budget))
				budget -= len([]rune(h.Content))
				truncated = truncated || h.Truncated
			} else if full {
				h.Truncated = true
				truncated = true
			}
			h.Tags = d.Page.Tags
			h.Categories = d.Page.Categories
		} else {
			h.Excerpt = excerpt(r.Body, query, maxChars)
			if full && budget > 0 {
				h.Content, h.Truncated = clipRunes(html.UnescapeString(r.Body), min(docsFullPerHit, budget))
				budget -= len([]rune(h.Content))
				truncated = truncated || h.Truncated
			}
		}
		hits = append(hits, h)
	}
	out := map[string]any{"query": query, "results": hits}
	if truncated {
		out["hint"] = "Long pages are cut; read one whole page with search_docs {slug, offset}."
	}
	return JSONResult(out)
}

func (s *Service) toolBuild(ctx context.Context, _ map[string]any) (ToolResult, *rpcError) {
	reportProgress(ctx, 0, 1, "building")
	s.logMessage("info", "building site")
	out, err := s.runBuild(ctx)
	if err != nil {
		return ErrorResult(fmt.Sprintf("build failed: %v\n\n%s", err, out)), nil
	}
	routes, _ := s.builder.RouteList()
	reportProgress(ctx, 1, 1, "build complete")
	s.logMessage("info", "build complete")
	return JSONResult(map[string]any{
		"ok":     true,
		"routes": len(routes),
		"output": strings.TrimSpace(out),
	})
}

func (s *Service) toolCheck(ctx context.Context, _ map[string]any) (ToolResult, *rpcError) {
	reportProgress(ctx, 0, 1, "running checks")
	s.logMessage("info", "running quality checks")
	// Build if the output directory is not present, then evaluate gates.
	if _, err := os.Stat(build.ResolveManifestPath(s.cfg.OutDir, "manifest.json")); err != nil {
		if out, buildErr := s.runBuild(ctx); buildErr != nil {
			return ErrorResult(fmt.Sprintf("build failed: %v\n\n%s", buildErr, out)), nil
		}
	}

	// CheckSite re-reads dist/; capture its stdout so preflight/build noise
	// never reaches the JSON-RPC stream.
	var findings []check.Finding
	var cfg check.Config
	chk := newBuilder(Options{Root: s.root, Cfg: s.cfg, Env: s.env, Verbose: s.verbose})
	chk.SetContext(ctx)
	s.runMu.Lock()
	_, err := captureStdout(func() error {
		var e error
		findings, cfg, e = chk.CheckSite(true)
		return e
	})
	s.runMu.Unlock()
	if err != nil {
		return ErrorResult("running checks: " + err.Error()), nil
	}
	reportProgress(ctx, 1, 1, "checks complete")
	errs, warns := check.Counts(findings)
	if findings == nil {
		findings = []check.Finding{}
	}
	// Render findings with a friendly severity label and portable paths.
	type view struct {
		Rule     string `json:"rule"`
		Category string `json:"category"`
		Severity string `json:"severity"`
		Route    string `json:"route,omitempty"`
		File     string `json:"file,omitempty"`
		Line     int    `json:"line,omitempty"`
		Col      int    `json:"col,omitempty"`
		Message  string `json:"message"`
		Hint     string `json:"hint,omitempty"`
	}
	views := make([]view, 0, len(findings))
	for _, f := range findings {
		views = append(views, view{
			Rule:     f.Rule,
			Category: f.Category,
			Severity: f.Severity.String(),
			Route:    f.Route,
			File:     filepath.ToSlash(f.File),
			Line:     f.Line,
			Col:      f.Col,
			Message:  f.Message,
			Hint:     f.Hint,
		})
	}
	return JSONResult(map[string]any{
		"errors":   errs,
		"warnings": warns,
		"failOn":   cfg.FailOn.String(),
		"failing":  check.Failing(findings, cfg.FailOn),
		"findings": views,
	})
}

// site graph / explain

func (s *Service) toolExplain(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	target, rerr := requireString(args, "route")
	if rerr != nil {
		return ToolResult{}, rerr
	}
	graph, buildOut, rerr := s.assembleSiteGraph(ctx)
	if rerr != nil {
		return ErrorResult(rerr.Message + "\n\n" + buildOut), nil
	}
	want := routetypes.Normalize(target)
	for _, n := range graph.Routes {
		if n.Route == want {
			return JSONResult(n)
		}
	}
	return ErrorResult(fmt.Sprintf("route %q not found in the built site", target)), nil
}

func (s *Service) readGraphResource(ctx context.Context, uri string) (ResourceContents, *rpcError) {
	graph, buildOut, rerr := s.assembleSiteGraph(ctx)
	if rerr != nil {
		return ResourceContents{}, Errorf("%s\n\n%s", rerr.Message, buildOut)
	}
	return jsonResource(uri, graph)
}

// assembleSiteGraph builds the site (populating the dependency graph) and
// assembles the site model. The build's captured stdout is returned alongside
// any error so callers can surface diagnostics.
func (s *Service) assembleSiteGraph(ctx context.Context) (*build.SiteGraph, string, *rpcError) {
	if err := ctx.Err(); err != nil {
		return nil, "", Errorf("cancelled")
	}
	b := newBuilder(Options{Root: s.root, Cfg: s.cfg, Env: s.env, Verbose: s.verbose})
	b.SetContext(ctx)
	s.runMu.Lock()
	out, err := captureStdout(func() error { return b.BuildAll() })
	s.runMu.Unlock()
	if err != nil {
		return nil, out, Errorf("build failed: %v", err)
	}
	graph, err := b.SiteGraph()
	if err != nil {
		return nil, out, Errorf("assembling site graph: %v", err)
	}
	return graph, out, nil
}

// write tools

// pageTemplate describes how create_page scaffolds a page.
type pageTemplate string

const (
	tmplStatic      pageTemplate = "static"
	tmplContentList pageTemplate = "content-list"
	tmplDetail      pageTemplate = "detail"
	tmplBlank       pageTemplate = "blank"
)

func (s *Service) toolCreatePage(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	routeArg, rerr := requireString(args, "route")
	if rerr != nil {
		return ToolResult{}, rerr
	}
	apply := argBool(args, "apply", false)

	route := routetypes.Normalize(routeArg)
	if route == "/" || route == "" {
		return ErrorResult("a non-root route is required"), nil
	}
	clean := strings.TrimPrefix(route, "/")
	if filepath.IsAbs(clean) {
		return ErrorResult("invalid route: " + routeArg), nil
	}

	rel, err := routeToPageFile(clean)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	abs := filepath.Join(s.cfg.PagesDir, filepath.FromSlash(rel))
	displayRel := s.relToRoot(abs)

	// Scaffold the source. A raw content override wins.
	content := argString(args, "content")
	if content == "" {
		tmpl := pageTemplate(argString(args, "template"))
		if tmpl == "" {
			tmpl = tmplStatic
		}
		if tmpl != tmplStatic && tmpl != tmplContentList && tmpl != tmplDetail && tmpl != tmplBlank {
			return ErrorResult("unknown template: " + string(tmpl) + " (static|content-list|detail|blank)"), nil
		}
		content, err = s.renderPageTemplate(tmpl, rel, args)
		if err != nil {
			return ErrorResult(err.Error()), nil
		}
	}

	// The content entry (content-backed templates) lands next to the page.
	var entryRel string
	var entryContent string
	if !argBool(args, "withEntry", false) {
		if m := argStringMap(args, "contentEntry"); m != nil {
			col := argString(args, "collection")
			if col == "" {
				col = s.inferCollectionFromPage(route, s.root)
			}
			entryRel, entryContent, err = s.renderContentEntry(col, m)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
		}
	}

	// _layout.tsx depends on the layout option.
	var layoutRel, layoutContent string
	if argBool(args, "withLayout", false) {
		if _, statErr := os.Stat(filepath.Join(s.cfg.PagesDir, "_layout.tsx")); statErr != nil {
			layoutRel = "_layout.tsx"
			layoutContent = defaultLayoutTemplate()
		}
	}

	// Compose the full diff for dry-run; report what would happen.
	var reports []string
	reports = append(reports, "diff --git a/"+displayRel+" b/"+displayRel)
	reports = append(reports, unifiedDiff(displayRel, "", content))
	if entryRel != "" {
		reports = append(reports, "diff --git "+filepath.ToSlash(entryRel))
		reports = append(reports, unifiedDiff(filepath.ToSlash(entryRel), "", entryContent))
	}
	if layoutRel != "" {
		reports = append(reports, "diff --git "+filepath.ToSlash(layoutRel))
		reports = append(reports, unifiedDiff(filepath.ToSlash(layoutRel), "", layoutContent))
	}

	if !apply {
		body := strings.Join(reports, "\n")
		return TextResult("Dry run (apply: true to write). Would create:\n\n" + body), nil
	}

	pageRel, relErr := filepath.Rel(s.root, abs)
	if relErr != nil {
		return ErrorResult("invalid page path: " + relErr.Error()), nil
	}
	pageRel = filepath.ToSlash(pageRel)
	abs, pageRel, err = s.resolveEditTarget(pageRel)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	if _, err := os.Stat(abs); err == nil {
		return ErrorResult("page already exists: " + displayRel), nil
	}
	tx := newFileTransaction(s)
	if err := validateGoSource(pageRel, content); err != nil {
		return ErrorResult(err.Error()), nil
	}
	if err := tx.stageWrite(abs, pageRel, content, ""); err != nil {
		return ErrorResult(err.Error()), nil
	}
	created := []string{displayRel}
	if entryRel != "" {
		eabs, eRel, err := s.resolveEditTarget(entryRel)
		if err != nil {
			return ErrorResult(err.Error()), nil
		}
		if _, err := os.Stat(eabs); err == nil {
			return ErrorResult("content entry already exists: " + entryRel), nil
		}
		if err := tx.stageWrite(eabs, eRel, entryContent, ""); err != nil {
			return ErrorResult(err.Error()), nil
		}
		created = append(created, entryRel)
	}
	if layoutRel != "" {
		labs := filepath.Join(s.cfg.PagesDir, "_layout.tsx")
		lProj, lErr := filepath.Rel(s.root, labs)
		if lErr != nil {
			return ErrorResult("invalid layout path: " + lErr.Error()), nil
		}
		labs, lRel, err := s.resolveEditTarget(filepath.ToSlash(lProj))
		if err != nil {
			return ErrorResult(err.Error()), nil
		}
		if err := validateGoSource(lRel, layoutContent); err != nil {
			return ErrorResult(err.Error()), nil
		}
		if err := tx.stageWrite(labs, lRel, layoutContent, ""); err != nil {
			return ErrorResult(err.Error()), nil
		}
		created = append(created, layoutRel)
	}
	if err := tx.commit(); err != nil {
		return ErrorResult(err.Error()), nil
	}

	// Regenerate route/content types so the new page is typed immediately.
	if errs := build.GenerateTypes(s.root, s.cfg); len(errs) > 0 {
		msgs := make([]string, 0, len(errs))
		for _, e := range errs {
			msgs = append(msgs, e.Error())
		}
		return ErrorResult("created files but type generation reported:\n" + strings.Join(msgs, "\n")), nil
	}

	return TextResult("Created " + strings.Join(created, ", ") + "\n\n" + strings.Join(reports, "\n")), nil
}

// renderPageTemplate produces a page's source for a template.
func (s *Service) renderPageTemplate(tmpl pageTemplate, rel string, args map[string]any) (string, error) {
	title := argString(args, "title")
	if title == "" {
		title = humanizeRoute(strings.TrimSuffix(strings.TrimPrefix(rel, "/"), ".tsx"))
		if title == "" {
			title = "Home"
		}
	}
	component := pageComponentName(rel)

	var b strings.Builder
	switch tmpl {
	case tmplBlank:
		b.WriteString("export default function " + component + "() {\n")
		b.WriteString("  return (\n    <main>\n      <p>Add your page content here.</p>\n    </main>\n  );\n}\n")
	case tmplStatic:
		b.WriteString("export default function " + component + "() {\n")
		b.WriteString("  return (\n")
		b.WriteString("    <main>\n")
		b.WriteString("      <Head>\n")
		fmt.Fprintf(&b, "        <title>%s</title>\n", title)
		b.WriteString("      </Head>\n")
		fmt.Fprintf(&b, "      <h1>%s</h1>\n", title)
		b.WriteString("      <p>Write about this page.</p>\n")
		b.WriteString("    </main>\n")
		b.WriteString("  );\n")
		b.WriteString("}\n")
	case tmplContentList, tmplDetail:
		col := argString(args, "collection")
		if col == "" {
			col = s.inferCollectionFromPage("/x", s.root)
			if col == "" {
				return "", fmt.Errorf("the %s template needs a collection (use collection: \"name\")", tmpl)
			}
		}
		if tmpl == tmplContentList {
			b.WriteString("import { getCollection } from 'krate/content';\n\n")
			fmt.Fprintf(&b, "const posts = getCollection(%q);\n\n", col)
			b.WriteString("export default function " + component + "() {\n")
			b.WriteString("  return (\n    <main>\n")
			fmt.Fprintf(&b, "      <h1>%s</h1>\n", title)
			b.WriteString("      <ul>\n")
			b.WriteString("        {posts.map((post) => (\n")
			b.WriteString("          <li>\n")
			b.WriteString("            <Link href={")
			fmt.Fprintf(&b, "`/%s/${post.slug}`", strings.TrimSuffix(strings.TrimSuffix(rel, ".tsx"), "/index"))
			b.WriteString("}>{post.data.title}</Link>\n")
			b.WriteString("          </li>\n")
			b.WriteString("        ))}\n")
			b.WriteString("      </ul>\n")
			b.WriteString("    </main>\n")
			b.WriteString("  );\n")
			b.WriteString("}\n")
		} else {
			b.WriteString("import { getCollection } from 'krate/content';\n\n")
			param := dynamicParamOf(rel)
			fmt.Fprintf(&b, "export function generateStaticParams() {\n  return getCollection(%q).map((p) => ({ %s: p.slug }));\n}\n\n", col, param)
			fmt.Fprintf(&b, "export default function %s({ params }) {\n", component)
			fmt.Fprintf(&b, "  const item = getCollection(%q).find((p) => p.slug === params.%s);\n", col, param)
			b.WriteString("\n  if (!item) return <main><h1>Not found</h1></main>;\n\n")
			b.WriteString("  return (\n    <main>\n      <Head>\n        <title>{item.data.title}</title>\n      </Head>\n      <h1>{item.data.title}</h1>\n      <div class=\"body\" dangerouslySetInnerHTML={{ __html: item.html }}></div>\n    </main>\n  );\n}\n")
		}
	}
	return b.String(), nil
}

// renderContentEntry renders a markdown entry with YAML-ish frontmatter for a
// collection. m may contain a "slug" and any other fields as frontmatter.
func (s *Service) renderContentEntry(col string, m map[string]any) (rel, content string, err error) {
	if col == "" {
		return "", "", fmt.Errorf("contentEntry requires a collection")
	}
	slug, _ := m["slug"].(string)
	if slug == "" {
		return "", "", fmt.Errorf("contentEntry requires a slug")
	}
	dir := s.collectionDir(col)
	if dir == "" {
		return "", "", fmt.Errorf("unknown collection %q - configure it under content: in krate.config.ts or add a plugin that contributes it", col)
	}
	rel = filepath.ToSlash(filepath.Join(dir, slug+".md"))
	return rel, renderMarkdownEntry(m, "Content for **"+slug+"**."), nil
}

// toolEditFile edits a page or any project file directly (no AST required).
// Two modes: a full-file replace via content, or a targeted find+replace. The
// edited source is re-parsed before writing so broken files are never written.
func (s *Service) toolEditFile(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	target := argString(args, "path")
	if target == "" {
		target = argString(args, "route")
	}
	if target == "" {
		return ErrorResult("provide path (a project-relative file like src/pages/about.tsx) or route (a page route like /about)"), nil
	}
	content := argString(args, "content")
	find := argString(args, "find")
	replace := argString(args, "replace")
	replaceAll := argBool(args, "replaceAll", false)
	expectedSHA := argString(args, "expectedSha256")
	var expectedMtime int64
	if v, ok := args["expectedMtime"].(float64); ok {
		expectedMtime = int64(v)
	}
	apply := argBool(args, "apply", false)

	if content == "" && find == "" {
		return ErrorResult("provide content (full replace) or find+replace (targeted edit)"), nil
	}
	if content != "" && find != "" {
		return ErrorResult("provide either content or find, not both"), nil
	}

	abs, rel, err := s.resolveEditTarget(target)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}

	original, exists := "", true
	if data, readErr := os.ReadFile(abs); readErr == nil {
		original = string(data)
		if expectedSHA != "" && hashString(original) != expectedSHA {
			return ErrorResult(rel + " changed since it was read; refresh and retry"), nil
		}
		if expectedMtime != 0 {
			if info, statErr := os.Stat(abs); statErr != nil || info.ModTime().Unix() != expectedMtime {
				return ErrorResult(rel + " changed since it was read; refresh and retry"), nil
			}
		}
	} else if os.IsNotExist(readErr) {
		if find != "" {
			return ErrorResult("cannot find+replace on a file that does not exist: " + rel), nil
		}
		if expectedSHA != "" || expectedMtime != 0 {
			return ErrorResult(rel + " does not exist but an expected version was supplied"), nil
		}
		exists = false
	} else {
		return ErrorResult("reading " + rel + ": " + readErr.Error()), nil
	}

	var out string
	if content != "" {
		out = content
	} else {
		matches := strings.Count(original, find)
		if matches == 0 {
			return ErrorResult("find text not found in " + rel), nil
		}
		if matches > 1 && !replaceAll {
			return ErrorResult(fmt.Sprintf("%q matches %d places in %s; narrow the find text or pass replaceAll: true", find, matches, rel)), nil
		}
		out = strings.ReplaceAll(original, find, replace)
	}

	// Preserve the file's existing line endings (new files default to LF).
	if exists && strings.Contains(original, "\r\n") && out != original {
		out = strings.ReplaceAll(out, "\n", "\r\n")
	}

	// Parse gate: editable source must still parse after the edit.
	if isEditableSourceExt(rel) {
		if _, perrs, _ := astprint.Parse(out); len(perrs) > 0 {
			msgs := make([]string, 0, len(perrs))
			for _, e := range perrs {
				msgs = append(msgs, e.Error())
			}
			return ErrorResult("refusing to write " + rel + ": it would not parse after the edit:\n" + strings.Join(msgs, "\n")), nil
		}
	}

	tx := newFileTransaction(s)
	if err := tx.stageWrite(abs, rel, out, expectedSHA); err != nil {
		return ErrorResult(err.Error()), nil
	}
	diff := tx.diff()
	if !apply {
		if !exists {
			return TextResult("Dry run (would create " + rel + "; apply: true to write).\n\n" + diff), nil
		}
		return TextResult("Dry run (apply: true to write).\n\n" + diff), nil
	}
	if err := tx.commit(); err != nil {
		return ErrorResult(err.Error()), nil
	}
	verb := "Updated"
	if !exists {
		verb = "Created"
	}
	return TextResult(verb + " " + rel + "\n\n" + diff), nil
}

// resolveEditTarget anchors a tool target: "/route" resolves through the page
// builder so dynamic and typed routes work; anything else is treated as a
// project-relative path. Absolute paths and traversal outside the root are
// rejected, and symlinked directories are resolved so a link cannot redirect a
// write outside the project.
func (s *Service) resolveEditTarget(target string) (abs, rel string, err error) {
	if target == "" {
		return "", "", fmt.Errorf("empty route")
	}
	// A leading "/" is a site route, not a filesystem path. Check this before
	// filepath.IsAbs: on Unix platforms IsAbs("/about") is true, but "/about"
	// is a route that must resolve through the page builder.
	if strings.HasPrefix(target, "/") {
		abs, rel, err = s.resolveSource(target)
		if err != nil {
			return "", "", err
		}
		if s.policy != nil && !s.policy.writable(rel) {
			return "", "", fmt.Errorf("refusing to edit %s: it %s", rel, s.policy.deniedReason(rel))
		}
		return abs, rel, nil
	}
	abs, rel, err = s.resolveProjectPath(target)
	if err != nil {
		return "", "", err
	}
	if s.policy != nil && !s.policy.writable(rel) {
		return "", "", fmt.Errorf("refusing to edit %s: it %s", rel, s.policy.deniedReason(rel))
	}
	return abs, rel, nil
}

// resolveProjectPath turns a project-relative target into an absolute path and
// slash rel, rejecting absolute paths, NUL bytes, and symlink escapes. It does
// not consult the write policy (read tools still call denied separately).
func (s *Service) resolveProjectPath(target string) (abs, rel string, err error) {
	if target == "" {
		return "", "", fmt.Errorf("empty path")
	}
	if filepath.IsAbs(target) {
		return "", "", fmt.Errorf("invalid path: %s", target)
	}
	clean := filepath.ToSlash(target)
	if strings.Contains(clean, "\x00") {
		return "", "", fmt.Errorf("invalid path: %s", target)
	}
	abs, err = pluginapi.SafeJoin(s.root, clean)
	if err != nil {
		return "", "", fmt.Errorf("invalid path (outside the project): %s", target)
	}
	pr, relErr := filepath.Rel(s.root, abs)
	if relErr != nil {
		return "", "", fmt.Errorf("invalid path (outside the project): %s", target)
	}
	return abs, filepath.ToSlash(pr), nil
}

// toolReadContent reads content-collection entries. Without a slug it lists
// every entry (slug, project path, frontmatter); with a slug it returns the
// raw file, parsed frontmatter, markdown body, and rendered HTML for .md.
func (s *Service) toolReadContent(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	raw := argString(args, "collection")
	if raw == "" {
		return ErrorResult("provide collection"), nil
	}
	col := s.collectionCanonical(raw)
	if col == "" {
		return ErrorResult("no collection named " + strconv.Quote(raw) + " - configure it under content: in krate.config.ts or add a plugin that contributes it"), nil
	}
	absDir, dir, derr := s.contentDir(col)
	if derr != nil {
		return ErrorResult(derr.Error()), nil
	}
	slug := argString(args, "slug")

	if slug == "" {
		files, err := walkContentFiles(absDir)
		if err != nil {
			return ErrorResult("reading collection " + strconv.Quote(col) + ": " + err.Error()), nil
		}
		entries := make([]any, 0, len(files))
		for _, f := range files {
			entry := map[string]any{
				"slug": strings.TrimSuffix(f, filepath.Ext(f)),
				"path": filepath.ToSlash(filepath.Join(dir, f)),
			}
			if raw, e := os.ReadFile(filepath.Join(absDir, f)); e == nil {
				if d, _ := frontmatter.Parse(string(raw)); len(d) > 0 {
					entry["data"] = d
				}
			}
			entries = append(entries, entry)
		}
		return JSONResult(map[string]any{"collection": col, "entries": entries})
	}

	if err := validateContentSlug(slug); err != nil {
		return ErrorResult(err.Error()), nil
	}
	candidate := strings.TrimSuffix(slug, filepath.Ext(slug))
	relFile := candidate + ".md"
	filePath, jerr := s.contentPath(dir, relFile)
	if jerr != nil {
		return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
	}
	fileData, readErr := os.ReadFile(filePath)
	if readErr != nil {
		relFile = candidate + ".mdx"
		filePath, jerr = s.contentPath(dir, relFile)
		if jerr != nil {
			return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
		}
		fileData, readErr = os.ReadFile(filePath)
	}
	if readErr != nil {
		return ErrorResult("no entry " + strconv.Quote(slug) + " in collection " + strconv.Quote(col)), nil
	}
	projFile := filepath.ToSlash(filepath.Join(dir, relFile))
	if s.policy != nil && s.policy.denied(projFile) {
		return ErrorResult("refusing to read " + projFile + ": it " + s.policy.deniedReason(projFile)), nil
	}
	text := string(fileData)
	data, body := frontmatter.Parse(text)
	if data == nil {
		data = map[string]any{}
	}
	result := map[string]any{
		"collection": col,
		"slug":       candidate,
		"path":       filepath.ToSlash(filepath.Join(dir, relFile)),
		"content":    text,
		"data":       data,
		"body":       body,
	}
	if strings.EqualFold(filepath.Ext(relFile), ".md") {
		result["html"] = markdown.RenderToHTML(body, s.cfg.Markdown)
	}
	return JSONResult(result)
}

// toolCreateContent creates a new entry in a content collection. Frontmatter is
// validated against the collection schema; existing entries and unsafe slugs
// are refused. Defaults to a dry-run unified diff.
func (s *Service) toolCreateContent(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	raw := argString(args, "collection")
	if raw == "" {
		return ErrorResult("provide collection"), nil
	}
	col := s.collectionCanonical(raw)
	if col == "" {
		return ErrorResult("no collection named " + strconv.Quote(raw) + " - configure it under content: in krate.config.ts or add a plugin that contributes it"), nil
	}
	slug := argString(args, "slug")
	if slug == "" {
		return ErrorResult("provide slug"), nil
	}
	if err := validateContentSlug(slug); err != nil {
		return ErrorResult(err.Error()), nil
	}
	apply := argBool(args, "apply", false)

	_, dir, derr := s.contentDir(col)
	if derr != nil {
		return ErrorResult(derr.Error()), nil
	}
	clean := strings.TrimSuffix(slug, filepath.Ext(slug))
	rel := filepath.ToSlash(filepath.Join(dir, clean+".md"))
	abs, jerr := s.contentPath(dir, clean+".md")
	if jerr != nil {
		return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
	}
	if s.policy != nil && !s.policy.writable(rel) {
		return ErrorResult("refusing to create " + rel + ": it " + s.policy.deniedReason(rel)), nil
	}
	if _, err := os.Stat(abs); err == nil {
		return ErrorResult("entry already exists: " + rel), nil
	}

	cfg := s.contentConfig().Collections[col]
	if errs := content.Validate(cfg.Schema, argStringMap(args, "data")); len(errs) > 0 {
		msgs := make([]string, 0, len(errs))
		for _, e := range errs {
			msgs = append(msgs, e.Error())
		}
		return ErrorResult("frontmatter does not satisfy the " + col + " schema:\n" + strings.Join(msgs, "\n")), nil
	}
	body := argString(args, "body")
	out := renderMarkdownEntry(argStringMap(args, "data"), body)

	diff := unifiedDiff(rel, "", out)
	if !apply {
		return TextResult("Dry run (apply: true to write). Would create:\n\n" + diff), nil
	}
	tx := newFileTransaction(s)
	if err := tx.stageWrite(abs, rel, out, ""); err != nil {
		return ErrorResult(err.Error()), nil
	}
	if err := tx.commit(); err != nil {
		return ErrorResult(err.Error()), nil
	}
	return TextResult("Created " + rel + "\n\n" + diff), nil
}

// toolEditContent edits an existing content entry. Three modes: full-file
// replace via content, frontmatter rewrite via data (body preserved unless
// body is given), or a targeted find+replace. The result is re-parsed and
// validated against the collection schema before any write.
func (s *Service) toolEditContent(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	raw := argString(args, "collection")
	if raw == "" {
		return ErrorResult("provide collection"), nil
	}
	col := s.collectionCanonical(raw)
	if col == "" {
		return ErrorResult("no collection named " + strconv.Quote(raw) + " - configure it under content: in krate.config.ts or add a plugin that contributes it"), nil
	}
	slug := argString(args, "slug")
	if slug == "" {
		return ErrorResult("provide slug"), nil
	}
	if err := validateContentSlug(slug); err != nil {
		return ErrorResult(err.Error()), nil
	}
	apply := argBool(args, "apply", false)

	_, dir, derr := s.contentDir(col)
	if derr != nil {
		return ErrorResult(derr.Error()), nil
	}
	expected := argString(args, "expectedSha256")
	clean := strings.TrimSuffix(slug, filepath.Ext(slug))
	relFile := clean + ".md"
	filePath, jerr := s.contentPath(dir, relFile)
	if jerr != nil {
		return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
	}
	fileData, readErr := os.ReadFile(filePath)
	if readErr != nil {
		relFile = clean + ".mdx"
		filePath, jerr = s.contentPath(dir, relFile)
		if jerr != nil {
			return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
		}
		fileData, readErr = os.ReadFile(filePath)
	}
	if readErr != nil {
		return ErrorResult("no entry " + strconv.Quote(slug) + " in collection " + strconv.Quote(col)), nil
	}
	original := string(fileData)
	projPath := filepath.ToSlash(filepath.Join(dir, relFile))

	full := argString(args, "content")
	data := argStringMap(args, "data")
	body := argString(args, "body")
	find := argString(args, "find")
	replace := argString(args, "replace")
	replaceAll := argBool(args, "replaceAll", false)

	modes := 0
	if full != "" {
		modes++
	}
	if data != nil {
		modes++
	}
	if find != "" {
		modes++
	}
	if modes == 0 {
		return ErrorResult("provide content (full replace), data (frontmatter rewrite), or find+replace (targeted edit)"), nil
	}
	if modes > 1 {
		return ErrorResult("provide only one of content, data, or find+replace"), nil
	}

	var out string
	switch {
	case full != "":
		out = full
	case find != "":
		matches := strings.Count(original, find)
		if matches == 0 {
			return ErrorResult("find text not found in " + projPath), nil
		}
		if matches > 1 && !replaceAll {
			return ErrorResult(fmt.Sprintf("%q matches %d places in %s; narrow the find text or pass replaceAll: true", find, matches, projPath)), nil
		}
		out = strings.ReplaceAll(original, find, replace)
	default:
		exData, exBody := frontmatter.Parse(original)
		if exData == nil {
			exData = map[string]any{}
		}
		for k, v := range data {
			exData[k] = v
		}
		if body != "" {
			exBody = body
		}
		// The renderer adds the blank line after the frontmatter itself.
		out = renderMarkdownEntry(exData, strings.TrimLeft(exBody, "\r\n"))
	}

	// Re-parse and validate the resulting frontmatter against the schema.
	newData, _ := frontmatter.Parse(out)
	if newData == nil {
		newData = map[string]any{}
	}
	cfg := s.contentConfig().Collections[col]
	if errs := content.Validate(cfg.Schema, newData); len(errs) > 0 {
		msgs := make([]string, 0, len(errs))
		for _, e := range errs {
			msgs = append(msgs, e.Error())
		}
		return ErrorResult("refusing to edit " + projPath + ": frontmatter would not satisfy the " + col + " schema:\n" + strings.Join(msgs, "\n")), nil
	}

	// Preserve the file's original line ending.
	if strings.Contains(original, "\r\n") && out != original {
		out = strings.ReplaceAll(out, "\n", "\r\n")
	}

	diff := unifiedDiff(projPath, original, out)
	if !apply {
		return TextResult("Dry run (apply: true to write).\n\n" + diff), nil
	}
	abs, jerr := s.contentPath(dir, relFile)
	if jerr != nil {
		return ErrorResult("invalid slug " + strconv.Quote(slug)), nil
	}
	if s.policy != nil && !s.policy.writable(projPath) {
		return ErrorResult("refusing to edit " + projPath + ": it " + s.policy.deniedReason(projPath)), nil
	}
	tx := newFileTransaction(s)
	if err := tx.stageWrite(abs, projPath, out, expected); err != nil {
		return ErrorResult(err.Error()), nil
	}
	if err := tx.commit(); err != nil {
		return ErrorResult(err.Error()), nil
	}
	return TextResult("Updated " + projPath + "\n\n" + diff), nil
}

// validateContentSlug rejects slugs that would escape the collection directory
// or resolve to the collection root itself.
func validateContentSlug(slug string) error {
	clean := filepath.ToSlash(strings.Trim(strings.TrimSpace(slug), "/"))
	if clean == "" || clean == "." {
		return fmt.Errorf("invalid slug %q", slug)
	}
	if filepath.IsAbs(filepath.FromSlash(clean)) {
		return fmt.Errorf("invalid slug %q: must be relative", slug)
	}
	for _, seg := range strings.Split(clean, "/") {
		if seg == ".." || seg == "" || strings.ContainsAny(seg, `\`) {
			return fmt.Errorf("invalid slug %q", slug)
		}
	}
	return nil
}

// resources

func (s *Service) readContentResource(ctx context.Context, uri string) (ResourceContents, *rpcError) {
	type entry struct {
		Name   string         `json:"name"`
		Dir    string         `json:"dir,omitempty"`
		Fields map[string]any `json:"fields,omitempty"`
		Count  int            `json:"count"`
		Files  []string       `json:"files,omitempty"`
	}
	cfg := s.contentConfig()
	collections := map[string]any{}
	for name, c := range cfg.Collections {
		e := entry{Name: name, Dir: filepath.ToSlash(c.Dir)}
		if len(c.Schema) > 0 {
			fields := map[string]any{}
			for fname, f := range c.Schema {
				fields[fname] = map[string]any{"type": string(f.Type), "required": f.Required}
			}
			e.Fields = fields
		}
		if abs := filepath.Join(s.root, c.Dir); abs != "" {
			if rel, _ := filepath.Rel(s.root, abs); rel == ".." || filepath.IsAbs(rel) {
				continue
			}
			if files, err := listContentFiles(abs); err == nil {
				e.Count = len(files)
				e.Files = files
			}
		}
		cols := collections
		cols[name] = e
		collections = cols
	}
	return jsonResource(uri, collections)
}

func (s *Service) readManifestResource(ctx context.Context, uri string) (ResourceContents, *rpcError) {
	data, err := os.ReadFile(build.ResolveManifestPath(s.cfg.OutDir, "manifest.json"))
	if err != nil {
		return jsonResource(uri, map[string]any{"built": false})
	}
	var v any
	if err := json.Unmarshal(data, &v); err != nil {
		return ResourceContents{}, Errorf("parsing manifest: %v", err)
	}
	return jsonResource(uri, v)
}

// configView is a curated view of the resolved config: relative paths (never
// absolute machine paths), no env values, and only agent-relevant settings.
type configView struct {
	Entry             string                    `json:"entry"`
	OutDir            string                    `json:"outDir"`
	PagesDir          string                    `json:"pagesDir"`
	PublicDir         string                    `json:"publicDir"`
	Minify            bool                      `json:"minify"`
	Sourcemap         bool                      `json:"sourcemap"`
	Output            string                    `json:"output,omitempty"`
	DevServer         map[string]any            `json:"devServer,omitempty"`
	ServerComponents  []string                  `json:"serverComponents,omitempty"`
	RuntimeComponents []string                  `json:"runtimeComponents,omitempty"`
	ServerDirs        []string                  `json:"serverDirs,omitempty"`
	RuntimeDirs       []string                  `json:"runtimeDirs,omitempty"`
	Redirects         []config.Redirect         `json:"redirects,omitempty"`
	Rewrites          []config.Rewrite          `json:"rewrites,omitempty"`
	SEO               map[string]any            `json:"seo,omitempty"`
	Robots            map[string]any            `json:"robots,omitempty"`
	Plugins           []map[string]any          `json:"plugins,omitempty"`
	Content           map[string]map[string]any `json:"content,omitempty"`
	Checks            map[string]any            `json:"checks,omitempty"`
	PathAliases       []map[string]any          `json:"pathAliases,omitempty"`
}

func (s *Service) readConfigResource(ctx context.Context, uri string) (ResourceContents, *rpcError) {
	rel := func(p string) string {
		if r, err := filepath.Rel(s.root, p); err == nil {
			return filepath.ToSlash(r)
		}
		return filepath.ToSlash(p)
	}
	c := s.cfg
	v := configView{
		Entry:             rel(c.Entry),
		OutDir:            rel(c.OutDir),
		PagesDir:          rel(c.PagesDir),
		PublicDir:         rel(c.PublicDir),
		Minify:            c.Minify,
		Sourcemap:         c.Sourcemap,
		Output:            c.Output,
		ServerComponents:  c.ServerComponents,
		RuntimeComponents: c.RuntimeComponents,
		ServerDirs:        c.ServerDirs,
		RuntimeDirs:       c.RuntimeDirs,
		Redirects:         c.Redirects,
		Rewrites:          c.Rewrites,
		Checks:            c.Checks,
	}
	if c.DevServer.Port != 0 || c.DevServer.Open {
		v.DevServer = map[string]any{"port": c.DevServer.Port, "open": c.DevServer.Open}
	}
	if c.SEO.BaseURL != "" || c.SEO.SiteName != "" || c.SEO.Description != "" || c.SEO.Image != "" {
		v.SEO = map[string]any{
			"baseUrl":     c.SEO.BaseURL,
			"siteName":    c.SEO.SiteName,
			"description": c.SEO.Description,
			"image":       c.SEO.Image,
		}
	}
	if c.Robots.Allow != "" || c.Robots.Disallow != "" || c.Robots.Sitemap != "" {
		v.Robots = map[string]any{
			"allow":    c.Robots.Allow,
			"disallow": c.Robots.Disallow,
			"sitemap":  c.Robots.Sitemap,
		}
	}
	for _, p := range c.Plugins {
		v.Plugins = append(v.Plugins, map[string]any{
			"name":    p.Name,
			"module":  p.Module,
			"order":   p.Order,
			"options": p.Options,
		})
	}
	ccfg := s.contentConfig()
	if len(ccfg.Collections) > 0 {
		v.Content = map[string]map[string]any{}
		for name, cc := range ccfg.Collections {
			info := map[string]any{"dir": filepath.ToSlash(cc.Dir)}
			if len(cc.Schema) > 0 {
				fields := map[string]any{}
				for fname, f := range cc.Schema {
					fields[fname] = map[string]any{"type": string(f.Type), "required": f.Required}
				}
				info["schema"] = fields
			}
			v.Content[name] = info
		}
	}
	for _, a := range c.PathAliases {
		if len(a.Targets) > 0 {
			v.PathAliases = append(v.PathAliases, map[string]any{
				"prefix":  a.Prefix,
				"targets": a.Targets,
			})
		}
	}
	return jsonResource(uri, v)
}

func (s *Service) readPageTemplate(ctx context.Context, uri string, params map[string]string) (ResourceContents, *rpcError) {
	route := "/" + strings.TrimPrefix(params["route"], "/")
	if route == "/" {
		return ResourceContents{}, &rpcError{Code: codeInvalidParams, Message: "krate://page requires a route, e.g. krate://page/about"}
	}
	detail, err := s.builder.PageDetail(route)
	if err != nil {
		return ResourceContents{}, &rpcError{Code: codeInvalidParams, Message: err.Error()}
	}
	return jsonResource(uri, detail)
}

// readDocsTemplate returns an embedded Krate framework doc as raw markdown.
func (s *Service) readDocsTemplate(ctx context.Context, uri string, params map[string]string) (ResourceContents, *rpcError) {
	slug := strings.Trim(params["slug"], "/")
	doc, ok := kratedocs.Lookup(slug)
	if !ok {
		return ResourceContents{}, &rpcError{Code: codeInvalidParams, Message: "no framework doc " + strconv.Quote(slug) + "; use search_docs to find a slug"}
	}
	return ResourceContents{URI: uri, MIMEType: "text/markdown", Text: doc.Markdown}, nil
}

// completions

func (s *Service) completeRoutes(ctx context.Context, _ string) ([]string, error) {
	routes, err := s.builder.RouteList()
	if err != nil {
		return nil, err
	}
	out := make([]string, 0, len(routes))
	for _, r := range routes {
		out = append(out, r.Route)
	}
	return out, nil
}

func (s *Service) completeTemplates(ctx context.Context, _ string) ([]string, error) {
	return []string{"static", "content-list", "detail", "blank"}, nil
}

// completeDocSlugs suggests krate://docs/{slug} values from the embedded
// framework docs.
func (s *Service) completeDocSlugs(ctx context.Context, _ string) ([]string, error) {
	return kratedocs.Slugs(), nil
}

func (s *Service) completeCollections(ctx context.Context, _ string) ([]string, error) {
	out := make([]string, 0, len(s.contentConfig().Collections))
	for name := range s.contentConfig().Collections {
		out = append(out, name)
	}
	sort.Strings(out)
	return out, nil
}

// completeContentSlugs suggests entry slugs for content tools. Slug completion
// is only well-defined for a single effective collection; with several,
// nothing is suggested (the AI should list the collection to discover slugs).
func (s *Service) completeContentSlugs(ctx context.Context, _ string) ([]string, error) {
	cfg := s.contentConfig()
	if len(cfg.Collections) != 1 {
		return nil, nil
	}
	for _, col := range cfg.Collections {
		dir := col.Dir
		if dir == "" {
			return nil, nil
		}
		files, err := walkContentFiles(filepath.Join(s.root, filepath.FromSlash(dir)))
		if err != nil {
			return nil, err
		}
		out := make([]string, 0, len(files))
		for _, f := range files {
			out = append(out, strings.TrimSuffix(f, filepath.Ext(f)))
		}
		sort.Strings(out)
		return out, nil
	}
	return nil, nil
}

// prompts

func (s *Service) promptAddPage() *Prompt {
	return &Prompt{
		Name:        "add-page",
		Description: "Add a new page the Krate way: read an existing page for house style, then create_page with the chosen template and content.",
		Arguments: []PromptArgument{
			{Name: "route", Description: "Route to create, e.g. /pricing or /blog/[slug]", Required: true},
			{Name: "title", Description: "Page title for the heading and <title>", Default: "the page title"},
			{Name: "template", Description: "static, content-list, detail, or blank", Default: "static"},
			{Name: "collection", Description: "Content collection backing a content-list/detail page", Default: "the configured collection"},
			{Name: "withLayout", Description: "Create _layout.tsx if missing", Default: "false"},
			{Name: "apply", Description: "Write the page now (default false: show a diff first)", Default: "false"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Create a new Krate page at {{route}} using the {{template}} template, titled {{title}}, with collection {{collection}} and withLayout {{withLayout}}. First read_page an existing, similar page to match the project's conventions (components, Head/title usage, styling). Then call create_page with the prepared arguments. If {{apply}} is \"true\", write after reviewing the diff; otherwise present the returned diff for approval before writing. After the page exists, run build and check to confirm it compiles and passes the site's quality gates."),
		}},
	}
}

func (s *Service) promptPublishContent() *Prompt {
	return &Prompt{
		Name:        "publish-content",
		Description: "Author a new entry into a typed content collection (with frontmatter) and wire it into a page.",
		Arguments: []PromptArgument{
			{Name: "collection", Description: "Collection name as configured under content: in krate.config.ts or contributed by a plugin (e.g. docs)", Required: true},
			{Name: "slug", Description: "Entry slug, e.g. hello-world", Required: true},
			{Name: "title", Description: "Entry title stored in frontmatter", Default: "the entry title"},
			{Name: "fields", Description: "Additional frontmatter fields as a JSON object", Default: "{}"},
			{Name: "apply", Description: "Write the entry now (default false: show a diff first)", Default: "false"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Create a new entry in the {{collection}} content collection with slug {{slug}} and title {{title}}. Use create_content so the frontmatter is validated against the collection schema (read_content or krate://content first to see the schema and house style; add any complex fields under {{fields}}). If {{apply}} is \"true\", write after reviewing the diff; otherwise present the diff before writing."),
		}},
	}
}

func (s *Service) promptFixChecks() *Prompt {
	return &Prompt{
		Name:        "fix-checks",
		Description: "Run the quality gates, then fix the worst a11y/SEO/perf findings via apply_fix or apply_patch.",
		Arguments: []PromptArgument{
			{Name: "route", Description: "Scope attention to a single route", Default: "the whole site"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Run get_diagnostics with check enabled, scoped to {{route}}. Apply any matching codemods first with apply_safe_fixes (filter by codes and paths; review the dry-run diff). For remaining findings, read the source file, then apply the smallest safe repair with apply_fix (find/replace) or apply_patch. Keep the diff minimal and match the project style. Re-run get_diagnostics or run_task { task: \"check\" } afterward to confirm the fix."),
		}},
	}
}

func (s *Service) promptRepairDiagnostics() *Prompt {
	return &Prompt{
		Name:        "repair-diagnostics",
		Description: "Diagnose build and check failures, then apply minimal repairs and verify.",
		Arguments: []PromptArgument{
			{Name: "route", Description: "Optional route to focus on", Default: "the whole site"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Run get_diagnostics with check enabled, scoped to {{route}}. Apply the safe codemods it reports first with apply_safe_fixes (dry-run, then apply after review). Read the remaining files involved, then repair the smallest set of issues with apply_fix or apply_patch in dry-run mode first. Apply only after reviewing the diff, then run get_diagnostics and run_task { task: \"build\" } or check again. Report anything that remains unfixable."),
		}},
	}
}

func (s *Service) promptRefactor() *Prompt {
	return &Prompt{
		Name:        "refactor",
		Description: "Plan and apply a safe multi-file refactor using references and impact analysis.",
		Arguments: []PromptArgument{
			{Name: "target", Description: "Symbol, component, or file to refactor", Required: true},
			{Name: "goal", Description: "What should change", Default: "the requested change"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Refactor {{target}} so that {{goal}}. Start with search_project, find_references, and impact to map every affected file. Read the relevant files, then propose an apply_patch or batch_edit diff and show it before applying. After applying, run build and check and report the affected routes."),
		}},
	}
}

func (s *Service) promptAuditDependencies() *Prompt {
	return &Prompt{
		Name:        "audit-dependencies",
		Description: "Audit project dependencies and import usage without mutating files.",
		Arguments:   []PromptArgument{{Name: "scope", Description: "Optional directory or package scope", Default: "the whole project"}},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Audit dependencies in {{scope}}. Read package.json and the lockfile, use search_project and workspace_symbols to map imports to packages, and report unused packages, missing declarations, duplicate versions, and risky or outdated dependencies. Do not modify files; return a prioritized report with exact package names and evidence."),
		}},
	}
}

func (s *Service) promptScaffoldComponent() *Prompt {
	return &Prompt{
		Name:        "scaffold-component",
		Description: "Scaffold a component that matches the project's existing conventions.",
		Arguments: []PromptArgument{
			{Name: "name", Description: "Component name", Required: true},
			{Name: "kind", Description: "client, static, or server", Default: "client"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Create the {{name}} component with kind {{kind}}. First read a nearby component and its CSS to learn the house style. Use create_component (dry-run first), then edit_file/apply_patch for any required props or styling. Run build and check afterward."),
		}},
	}
}

func (s *Service) promptExplore() *Prompt {
	return &Prompt{
		Name:        "explore",
		Description: "Summarize the project: routes, content collections, config, and outstanding checks.",
		Arguments: []PromptArgument{
			{Name: "route", Description: "Drill into one route", Default: "no specific route"},
		},
		Messages: []PromptMessage{{
			Role:    "user",
			Content: TextContent("Explore the Krate project: call list_routes and read the krate://routes and krate://config resources to summarize the site structure, then run check to report quality status. For route context: {{route}}; if that names a real route, read_page it and summarize its structure and rendering mode."),
		}},
	}
}

// helpers

// runBuild runs a full build with stdout captured so the JSON-RPC stream stays
// clean. A fresh Builder is used because BuildAll closes plugin subprocesses
// and is not safe to repeat on one instance. Serialized via runMu so builds and
// checks never overlap (they swap os.Stdout during capture).
func (s *Service) runBuild(ctx context.Context) (string, error) {
	// Respect cancellation before starting the expensive build.
	if err := ctx.Err(); err != nil {
		return "", err
	}
	s.runMu.Lock()
	defer s.runMu.Unlock()
	if err := ctx.Err(); err != nil {
		return "", err
	}
	b := newBuilder(Options{Root: s.root, Cfg: s.cfg, Env: s.env, Verbose: s.verbose})
	b.SetContext(ctx)
	return captureStdout(func() error {
		return b.BuildAll()
	})
}

// resolveSource maps a route or source path to an absolute file and its
// project-relative path.
func (s *Service) resolveSource(target string) (abs, rel string, err error) {
	detail, derr := s.builder.PageDetail(target)
	if derr != nil {
		return "", "", derr
	}
	return detail.SourcePath, detail.Source, nil
}

func jsonResource(uri string, v any) (ResourceContents, *rpcError) {
	data, err := marshalJSON(v)
	if err != nil {
		return ResourceContents{}, Errorf("encoding resource: %v", err)
	}
	return ResourceContents{URI: uri, MIMEType: "application/json", Text: string(data)}, nil
}

// routeToPageFile maps a normalized route to a page filename under pagesDir.
func routeToPageFile(route string) (string, error) {
	if route == "" {
		return "", fmt.Errorf("empty route")
	}
	segs := strings.Split(route, "/")
	for _, seg := range segs {
		// A catch-all such as [...slug] has dots too; only a whole segment or a
		// path outside brackets can climb out of the pages directory.
		if seg == "" || seg == "." || seg == ".." || (strings.Contains(seg, "..") && !strings.HasPrefix(seg, "[")) {
			return "", fmt.Errorf("invalid route segment %q", seg)
		}
	}
	return route + ".tsx", nil
}

func defaultLayoutTemplate() string {
	return "import './global.css';\n\nexport default function Layout(children) {\n" +
		"  return (\n    <div class=\"layout\">\n" +
		"      <nav>\n        <Link href=\"/\" prefetch={false}>Home</Link>\n      </nav>\n" +
		"      <main>{children}</main>\n      <footer>Krate</footer>\n    </div>\n  );\n}\n"
}

// dynamicParamOf returns the name of a page's last dynamic segment, or "slug".
func dynamicParamOf(rel string) string {
	name := "slug"
	for _, seg := range strings.Split(strings.TrimSuffix(rel, ".tsx"), "/") {
		if strings.HasPrefix(seg, "[") {
			name = strings.Trim(seg, "[].")
		}
	}
	return name
}

// pageComponentName converts a page file path into a PascalCase component name.
func pageComponentName(rel string) string {
	base := strings.TrimSuffix(filepath.Base(strings.TrimSuffix(rel, ".tsx")), ".ts")
	// Dynamic segments like [slug] become Id.
	base = strings.ReplaceAll(base, "[", "")
	base = strings.ReplaceAll(base, "]", "")
	var b strings.Builder
	upper := true
	for _, r := range base {
		if r == '-' || r == '_' || r == '.' {
			upper = true
			continue
		}
		if upper {
			b.WriteString(strings.ToUpper(string(r)))
			upper = false
			continue
		}
		b.WriteRune(r)
	}
	if b.Len() == 0 {
		return "Page"
	}
	return b.String()
}

// humanizeRoute turns a route path into a display title.
func humanizeRoute(p string) string {
	p = strings.Trim(p, "/")
	var parts []string
	for _, seg := range strings.Split(p, "/") {
		if seg == "" {
			continue
		}
		seg = strings.ReplaceAll(seg, "-", " ")
		parts = append(parts, strings.ToUpper(seg[:1])+seg[1:])
	}
	return strings.Join(parts, " ")
}

// inferCollectionFromPage guesses the content collection that backs a route by
// matching the route's directory against the effective collection dirs
// (configured collections merged with plugin-contributed ones).
func (s *Service) inferCollectionFromPage(route string, root string) string {
	segs := strings.Split(strings.Trim(route, "/"), "/")
	cfg := s.contentConfig()
	for _, name := range sortedContentNames(cfg) {
		dir := cfg.Collections[name].Dir
		for _, seg := range segs {
			if seg != "" && strings.Contains(dir, seg) {
				return name
			}
		}
	}
	return ""
}

func sortedContentNames(cfg *content.Config) []string {
	names := make([]string, 0, len(cfg.Collections))
	for name := range cfg.Collections {
		names = append(names, name)
	}
	sort.Strings(names)
	return names
}

// contentConfig returns the effective content configuration: `content:`
// collections from krate.config.ts merged with collections contributed by
// plugins (e.g. the docs plugin). Configured collections win on name
// collisions.
func (s *Service) contentConfig() *content.Config {
	cfg := content.ParseConfig(s.cfg.Content)
	if cfg == nil {
		cfg = &content.Config{Collections: map[string]content.Collection{}}
	}
	for name, col := range plugin.DefaultContributedCollections(s.cfg) {
		if _, ok := cfg.Collections[name]; !ok {
			cfg.Collections[name] = col
		}
	}
	return cfg
}

// renderMarkdownEntry builds a markdown file from frontmatter fields and a
// body string. A "slug" key in fields is excluded (it's derived from the
// filename).
func renderMarkdownEntry(fields map[string]any, body string) string {
	var b strings.Builder
	b.WriteString("---\n")
	keys := make([]string, 0, len(fields))
	for k := range fields {
		if k != "slug" {
			keys = append(keys, k)
		}
	}
	sort.Strings(keys)
	for _, k := range keys {
		switch v := fields[k].(type) {
		case string:
			b.WriteString(k + ": " + v + "\n")
		case []any:
			strs := make([]string, 0, len(v))
			for _, item := range v {
				strs = append(strs, fmt.Sprintf("%v", item))
			}
			b.WriteString(k + ": [" + strings.Join(strs, ", ") + "]\n")
		default:
			fmt.Fprintf(&b, "%s: %v\n", k, v)
		}
	}
	b.WriteString("---\n\n")
	if body != "" {
		b.WriteString(body)
		if !strings.HasSuffix(body, "\n") {
			b.WriteString("\n")
		}
	}
	return b.String()
}

func (s *Service) collectionDir(name string) string {
	col, ok := s.contentConfig().Collections[name]
	if !ok {
		return ""
	}
	return col.Dir
}

// contentDir validates that a collection directory stays inside the project
// and returns its absolute path and slash relative path.
// contentPath joins a collection-relative file name onto the project root. It
// must not use SafeJoin with the collection directory as root: the directory may
// not exist yet, and SafeJoin resolves symlinks from the deepest existing
// ancestor of that root.
func (s *Service) contentPath(relDir, name string) (string, error) {
	return pluginapi.SafeJoin(s.root, filepath.ToSlash(filepath.Join(relDir, name)))
}

func (s *Service) contentDir(name string) (absDir, relDir string, err error) {
	dir := s.collectionDir(name)
	if dir == "" {
		return "", "", fmt.Errorf("no collection named %q", name)
	}
	relDir = filepath.ToSlash(filepath.Clean(dir))
	if filepath.IsAbs(dir) || relDir == ".." || strings.HasPrefix(relDir, "../") {
		return "", "", fmt.Errorf("content collection %q escapes the project: %s", name, dir)
	}
	absDir, err = pluginapi.SafeJoin(s.root, relDir)
	if err != nil {
		return "", "", fmt.Errorf("content collection %q escapes the project: %s", name, dir)
	}
	if s.policy != nil && s.policy.denied(relDir) {
		return "", "", fmt.Errorf("content collection %q is denied: it %s", name, s.policy.deniedReason(relDir))
	}
	return absDir, relDir, nil
}

// collectionCanonical returns the effective collection name for the given
// label, or "" when no such collection exists.
func (s *Service) collectionCanonical(name string) string {
	if name == "" {
		return ""
	}
	if _, ok := s.contentConfig().Collections[name]; ok {
		return name
	}
	return ""
}

// isEditableSourceExt reports whether an edit_file target should be re-parsed
// for validation before writing.
func isEditableSourceExt(rel string) bool {
	l := strings.ToLower(rel)
	return strings.HasSuffix(l, ".ts") || strings.HasSuffix(l, ".tsx") ||
		strings.HasSuffix(l, ".js") || strings.HasSuffix(l, ".jsx")
}

// listContentFiles returns markdown entries under dir as dir-relative slugs.
// It delegates to walkContentFiles so nested entries (guides/index.md vs
// index.md) keep distinct slugs instead of colliding on the bare filename.
func listContentFiles(dir string) ([]string, error) {
	return walkContentFiles(dir)
}

// walkContentFiles returns markdown files under dir as slash-separated paths
// relative to dir, including subdirectories (so they double as entry slugs).
func walkContentFiles(dir string) ([]string, error) {
	var files []string
	err := filepath.WalkDir(dir, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			return nil
		}
		ext := strings.ToLower(filepath.Ext(path))
		if ext != ".md" && ext != ".mdx" {
			return nil
		}
		if relPath, relErr := filepath.Rel(dir, path); relErr == nil {
			files = append(files, filepath.ToSlash(relPath))
		}
		return nil
	})
	sort.Strings(files)
	return files, err
}

// excerpt returns a snippet of text around the earliest query term match. The
// window is snapped outward to word boundaries and ellipses are only added when
// text was actually dropped on that side, so a match at the start of the page
// has no leading "...".
func excerpt(text, query string, n int) string {
	if text == "" {
		return ""
	}
	lower := strings.ToLower(text)
	idx := -1
	// Find the earliest position of any query term (not any document word).
	for _, term := range strings.Fields(strings.ToLower(query)) {
		if i := strings.Index(lower, term); i >= 0 && (idx < 0 || i < idx) {
			idx = i
		}
	}
	if idx < 0 {
		if len(text) > n {
			return strings.TrimSpace(text[:n]) + "..."
		}
		return strings.TrimSpace(text)
	}
	start := idx - n/2
	if start < 0 {
		start = 0
	}
	// Snap outward to word boundaries: back to the start of the first word,
	// forward to the end of the last word. Neither may exclude the match.
	start = snapStart(text, start)
	end := start + n
	if end > len(text) {
		end = len(text)
	}
	end = snapEnd(text, end)
	out := strings.TrimSpace(text[start:end])
	if start > 0 {
		out = "..." + out
	}
	if end < len(text) {
		out += "..."
	}
	return out
}

// snapStart moves i backward to the beginning of the word containing i.
func snapStart(s string, i int) int {
	for i > 0 && !isSpaceByte(s[i-1]) {
		i--
	}
	return i
}

// snapEnd moves i forward to the end of the word containing position i-1.
func snapEnd(s string, i int) int {
	for i < len(s) && !isSpaceByte(s[i]) {
		i++
	}
	return i
}

func isSpaceByte(b byte) bool {
	return b == ' ' || b == '\t' || b == '\n' || b == '\r'
}

// cleanDocBody returns a framework doc's plain text: rendered HTML stripped and
// unescaped, with a leading H1 that merely repeats the title removed.
// readDocsPage returns one framework docs page by slug, in chunks.
func readDocsPage(slug string, offset int) (ToolResult, *rpcError) {
	slug = strings.Trim(strings.TrimPrefix(slug, "krate://docs/"), "/")
	for _, d := range kratedocs.Docs() {
		if d.Slug != slug {
			continue
		}
		body := []rune(cleanDocBody(d))
		if offset < 0 || offset > len(body) {
			offset = 0
		}
		end := min(offset+docsPageChunk, len(body))
		out := map[string]any{
			"slug":       d.Slug,
			"title":      d.Page.Title,
			"offset":     offset,
			"totalChars": len(body),
			"content":    string(body[offset:end]),
		}
		if end < len(body) {
			out["nextOffset"] = end
		}
		return JSONResult(out)
	}
	return ErrorResult(fmt.Sprintf("no docs page with slug %q; search with query to find one", slug)), nil
}

// clipRunes cuts s to at most n runes and reports whether it was cut.
func clipRunes(s string, n int) (string, bool) {
	r := []rune(s)
	if len(r) <= n {
		return s, false
	}
	return string(r[:n]), true
}

func cleanDocBody(d kratedocs.Doc) string {
	text := html.UnescapeString(docs.StripHTMLTags(d.Page.Content))
	return stripLeadingTitle(text, d.Page.Title)
}

// stripLeadingTitle drops the first line when it equals title (case-insensitive
// and ignoring surrounding markup/`#`), which the rendered page repeats as its
// H1.
func stripLeadingTitle(body, title string) string {
	title = strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(title), "#"))
	if title == "" {
		return body
	}
	lines := strings.Split(body, "\n")
	if len(lines) == 0 {
		return body
	}
	first := strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(lines[0]), "#"))
	if !strings.EqualFold(first, title) {
		return body
	}
	return strings.TrimLeft(strings.Join(lines[1:], "\n"), "\n")
}
