package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
	"github.com/kratejs/krate/packages/compiler/internal/pluginapi"
)

// mcpClientTarget describes one MCP client config file.
type mcpClientTarget struct {
	Client  string
	RelPath string
	// ServersPath is the JSON key path to the servers object, for example
	// {"mcpServers"} or {"mcp", "servers"}. Unused for TOML targets.
	ServersPath []string
	// TOML marks a TOML config (Codex), merged by appending a table.
	TOML bool
	// UserLevel marks a config that lives under the user's home directory
	// instead of the project. It is written only when named in --client.
	UserLevel bool
	// Default marks the clients written when --client is not given.
	Default bool
	// Build returns the JSON entry for the krate server.
	Build func(command string, args []string) any
}

type mcpStdioEntry struct {
	Type    string   `json:"type,omitempty"`
	Command string   `json:"command"`
	Args    []string `json:"args"`
}

// mcpOpenCodeEntry is opencode's local server shape: the command is one array.
type mcpOpenCodeEntry struct {
	Type    string   `json:"type"`
	Command []string `json:"command"`
}

func stdioEntry(typ string) func(string, []string) any {
	return func(command string, args []string) any {
		return mcpStdioEntry{Type: typ, Command: command, Args: args}
	}
}

var mcpClientTargets = []mcpClientTarget{
	{Client: "claude", RelPath: ".mcp.json", ServersPath: []string{"mcpServers"}, Default: true, Build: stdioEntry("")},
	{Client: "cursor", RelPath: ".cursor/mcp.json", ServersPath: []string{"mcpServers"}, Default: true, Build: stdioEntry("")},
	{Client: "vscode", RelPath: ".vscode/mcp.json", ServersPath: []string{"servers"}, Default: true, Build: stdioEntry("stdio")},
	{Client: "gemini", RelPath: ".gemini/settings.json", ServersPath: []string{"mcpServers"}, Build: stdioEntry("")},
	{
		Client: "opencode", RelPath: "opencode.json", ServersPath: []string{"mcp", "servers"},
		Build: func(command string, args []string) any {
			return mcpOpenCodeEntry{Type: "local", Command: append([]string{command}, args...)}
		},
	},
	{Client: "codex", RelPath: ".codex/config.toml", TOML: true},
	{Client: "windsurf", RelPath: ".codeium/windsurf/mcp_config.json", ServersPath: []string{"mcpServers"}, UserLevel: true, Build: stdioEntry("")},
}

// mcpClientNames lists every client name --client accepts, besides "all".
func mcpClientNames() []string {
	names := make([]string, len(mcpClientTargets))
	for i, t := range mcpClientTargets {
		names[i] = t.Client
	}
	return names
}

// mcpInstallStatus classifies what mcp install does for one client file.
type mcpInstallStatus string

const (
	mcpInstallCreated     mcpInstallStatus = "created"
	mcpInstallUpdated     mcpInstallStatus = "updated"
	mcpInstallOverwritten mcpInstallStatus = "overwritten"
	mcpInstallUnchanged   mcpInstallStatus = "unchanged"
	mcpInstallConflict    mcpInstallStatus = "conflict"
	// mcpInstallSnippet means the file cannot be merged safely, so nothing is
	// written and the snippet to add by hand is printed instead.
	mcpInstallSnippet mcpInstallStatus = "snippet"
)

type mcpInstallOptions struct {
	Client string
	DryRun bool
	Force  bool
	// Command and Args override the launcher in every entry; empty keeps
	// the target's default (`krate mcp`).
	Command string
	Args    []string
	// AllowTasks adds `--allow-tasks <list>` to every entry's args so the
	// client starts the server with those gated tools enabled.
	AllowTasks []string
	// Home is the user's home directory, used by user-level clients such as
	// windsurf. Empty means os.UserHomeDir.
	Home string
}

// mcpInstallTasks are the gated task names `--allow-tasks` accepts.
var mcpInstallTasks = []string{"dev", "browser", "typecheck", "format", "test"}

// normalizeMCPAllowTasks validates and de-duplicates task names, keeping the
// order they were given in.
func normalizeMCPAllowTasks(tasks []string) ([]string, error) {
	var out []string
	seen := map[string]bool{}
	for _, t := range tasks {
		t = strings.TrimSpace(t)
		if t == "" || seen[t] {
			continue
		}
		valid := false
		for _, v := range mcpInstallTasks {
			if t == v {
				valid = true
				break
			}
		}
		if !valid {
			return nil, diag.Diagnostic{
				Message: fmt.Sprintf("unknown task %q for --allow-tasks", t),
				Hint:    "use a comma list of: " + strings.Join(mcpInstallTasks, ", "),
			}
		}
		seen[t] = true
		out = append(out, t)
	}
	return out, nil
}

// mcpLauncher picks the command an MCP client runs to start `krate mcp`.
// A krate installed only in the project's node_modules is not on PATH, so it
// goes through `npx --no`, which runs the local bin and never installs: the
// unrelated npm package named "krate" must not be fetched. Windows clients
// cannot spawn npx.cmd directly, so it is wrapped in `cmd /c` there.
func mcpLauncher(root, goos string, lookPath func(string) (string, error)) (string, []string) {
	npx := func() (string, []string) {
		if goos == "windows" {
			return "cmd", []string{"/c", "npx", "--no", "krate", "mcp"}
		}
		return "npx", []string{"--no", "krate", "mcp"}
	}
	if _, err := os.Stat(filepath.Join(root, "node_modules", "@krate", "core", "package.json")); err == nil {
		return npx()
	}
	if _, err := lookPath("krate"); err == nil {
		return "krate", []string{"mcp"}
	}
	return npx()
}

type mcpInstallResult struct {
	Client  string
	RelPath string
	AbsPath string
	Status  mcpInstallStatus
	Content []byte
	// Display is the path shown to the user; it is "~/..." for user-level files.
	Display string
	// Snippet is the text to add by hand when Status is mcpInstallSnippet.
	Snippet string
}

func printMCPInstallUsage(w io.Writer) {
	writeHelp(w, "Usage: krate mcp install [dir] [--client C[,C...]|all] [--allow-tasks L] [--dry-run] [--force]\n\n")
	writeHelp(w, "Write MCP client config files for `krate mcp`.\n")
	writeHelp(w, "Merges into existing files, preserving other servers and keys. A TOML or JSON file that\n")
	writeHelp(w, "cannot be merged safely is left alone and the snippet to add is printed.\n\n")
	writeHelp(w, "Clients (project files, written by default unless noted):\n")
	writeHelp(w, "  claude    .mcp.json (Claude Code)\n")
	writeHelp(w, "  cursor    .cursor/mcp.json (Cursor)\n")
	writeHelp(w, "  vscode    .vscode/mcp.json (VS Code)\n")
	writeHelp(w, "  gemini    .gemini/settings.json (Gemini CLI), only with --client\n")
	writeHelp(w, "  opencode  opencode.json (opencode), only with --client\n")
	writeHelp(w, "  codex     .codex/config.toml (OpenAI Codex CLI, trusted projects only), only with --client\n")
	writeHelp(w, "  windsurf  ~/.codeium/windsurf/mcp_config.json (Windsurf, user-level), only by naming it\n")
	writeHelp(w, "  all       Every project client above (not windsurf)\n\n")
	writeHelp(w, "Flags:\n")
	writeHelp(w, "  --client C  Clients to configure: a name or comma list, or all (default: claude,cursor,vscode)\n")
	writeHelp(w, "  --allow-tasks L  Start the server with gated tools enabled: dev, browser, typecheck, format, test (comma list)\n")
	writeHelp(w, "  --dry-run   Print planned changes without writing files\n")
	writeHelp(w, "  --force     Replace an existing differing \"krate\" entry (JSON and Codex TOML files)\n")
}

func runMCPInstall(flags cliFlags, rest []string) {
	if len(rest) > 0 && (rest[0] == "--help" || rest[0] == "-h") {
		printMCPInstallUsage(os.Stdout)
		return
	}
	if len(rest) > 1 {
		fmt.Fprintf(os.Stderr, "%sError:%s unexpected arguments: %s\n", cRed, cReset, strings.Join(rest[1:], " "))
		printMCPInstallUsage(os.Stderr)
		exit(1)
	}
	root := "."
	if len(rest) == 1 {
		root = rest[0]
	}
	absRoot, err := filepath.Abs(root)
	if err == nil {
		err = checkProjectDir(absRoot)
	}
	if err != nil {
		fmt.Fprintf(os.Stderr, "%sError:%s %v\n", cRed, cReset, err)
		exit(1)
	}
	requireConfigFlag(absRoot, flags)

	command, args := mcpLauncher(absRoot, runtime.GOOS, exec.LookPath)
	opts := mcpInstallOptions{
		Client:  flags.MCPClient,
		DryRun:  flags.DryRun,
		Force:   flags.Force,
		Command: command,
		Args:    args,

		AllowTasks: flags.AllowTasks,
	}
	results, errs := installMCPConfigs(absRoot, opts)
	if len(errs) > 0 {
		fmt.Fprint(os.Stderr, formatMCPInstallErrors(errs))
		exit(1)
	}
	printMCPInstallResults(os.Stdout, results, opts.DryRun)
}

// formatMCPInstallErrors renders install errors. Flag errors (an unknown
// --client or --allow-tasks value) carry no file, so they print as a plain
// error with their hint instead of a 0:0: location.
func formatMCPInstallErrors(errs []error) string {
	var located []error
	var b strings.Builder
	for _, err := range errs {
		d, ok := diag.FromError(err)
		if !ok || d.File != "" {
			located = append(located, err)
			continue
		}
		fmt.Fprintf(&b, "%sError:%s %s\n", cRed, cReset, d.Message)
		if d.Hint != "" {
			fmt.Fprintf(&b, "  hint: %s\n", d.Hint)
		}
	}
	if len(located) > 0 {
		b.WriteString(diag.FormatDiagnostics(located))
		b.WriteString("\n")
	}
	return b.String()
}

// validMCPClientFlag reports whether a --client value names known clients.
func validMCPClientFlag(val string) bool {
	_, err := selectMCPInstallTargets(val)
	return err == nil
}

// selectMCPInstallTargets resolves --client. Empty picks the default
// clients, "all" every project-scoped client, and a comma list the named ones
// (user-level clients are reachable only by name).
func selectMCPInstallTargets(client string) ([]mcpClientTarget, error) {
	var out []mcpClientTarget
	switch client {
	case "":
		for _, t := range mcpClientTargets {
			if t.Default {
				out = append(out, t)
			}
		}
		return out, nil
	case "all":
		for _, t := range mcpClientTargets {
			if !t.UserLevel {
				out = append(out, t)
			}
		}
		return out, nil
	}
	seen := map[string]bool{}
	for _, name := range strings.Split(client, ",") {
		name = strings.TrimSpace(name)
		if name == "" || seen[name] {
			continue
		}
		found := false
		for _, t := range mcpClientTargets {
			if t.Client == name {
				out = append(out, t)
				seen[name] = true
				found = true
				break
			}
		}
		if !found {
			return nil, diag.Diagnostic{
				Message: fmt.Sprintf("unknown MCP client %q", name),
				Hint:    "pass --client with " + strings.Join(mcpClientNames(), ", ") + ", or all",
			}
		}
	}
	if len(out) == 0 {
		return nil, diag.Diagnostic{
			Message: "empty --client value",
			Hint:    "pass --client with " + strings.Join(mcpClientNames(), ", ") + ", or all",
		}
	}
	return out, nil
}

// installMCPConfigs plans and optionally writes MCP config files inside root.
// All targets are validated before any file is written so invalid JSON or an
// escaping symlink never leaves a partial update.
func installMCPConfigs(root string, opts mcpInstallOptions) ([]mcpInstallResult, []error) {
	targets, err := selectMCPInstallTargets(opts.Client)
	if err != nil {
		return nil, []error{err}
	}

	tasks, err := normalizeMCPAllowTasks(opts.AllowTasks)
	if err != nil {
		return nil, []error{err}
	}

	command, baseArgs := "krate", []string{"mcp"}
	if opts.Command != "" {
		command, baseArgs = opts.Command, opts.Args
	}
	args := append([]string(nil), baseArgs...)
	if len(tasks) > 0 {
		args = append(args, "--allow-tasks", strings.Join(tasks, ","))
	}

	var results []mcpInstallResult
	var errs []error
	for _, t := range targets {
		base := root
		if t.UserLevel {
			base = opts.Home
			if base == "" {
				base, err = os.UserHomeDir()
				if err != nil {
					errs = append(errs, diag.Diagnostic{
						Message: fmt.Sprintf("cannot find the home directory for the %s config: %v", t.Client, err),
						Hint:    "set HOME, or drop " + t.Client + " from --client",
					})
					continue
				}
			}
		}
		var res mcpInstallResult
		var terr error
		if t.TOML {
			res, terr = planMCPTOMLFile(base, t, command, args, opts.Force)
		} else {
			res, terr = planMCPConfigFile(base, t, t.Build(command, args), opts.Force)
		}
		if terr == nil && t.UserLevel {
			res.Display = "~/" + t.RelPath
		}
		if terr != nil {
			errs = append(errs, terr)
			continue
		}
		results = append(results, res)
	}
	if len(errs) > 0 {
		return nil, errs
	}

	if opts.DryRun {
		return results, nil
	}

	for _, r := range results {
		if r.Status == mcpInstallUnchanged || r.Status == mcpInstallConflict || r.Status == mcpInstallSnippet {
			continue
		}
		if err := fsutil.WriteFileAtomic(r.AbsPath, r.Content, 0o644); err != nil {
			return nil, []error{diag.Diagnostic{
				File:    r.RelPath,
				Message: fmt.Sprintf("writing %s: %v", r.RelPath, err),
				Hint:    fmt.Sprintf("check directory permissions for %s and re-run `krate mcp install`", r.RelPath),
			}}
		}
	}
	return results, nil
}

func planMCPConfigFile(root string, target mcpClientTarget, entry any, force bool) (mcpInstallResult, error) {
	absPath, err := pluginapi.SafeJoin(root, target.RelPath)
	if err != nil {
		return mcpInstallResult{}, diag.Diagnostic{
			File:    target.RelPath,
			Message: err.Error(),
			Hint:    fmt.Sprintf("ensure %s stays inside the project root without symlinks pointing outside", target.RelPath),
		}
	}
	if !pluginapi.WithinRoot(root, absPath) {
		return mcpInstallResult{}, diag.Diagnostic{
			File:    target.RelPath,
			Message: fmt.Sprintf("path %q escapes the project root", target.RelPath),
			Hint:    "run `krate mcp install` from a valid project directory",
		}
	}

	desiredBytes, err := json.Marshal(entry)
	if err != nil {
		return mcpInstallResult{}, err
	}

	res := mcpInstallResult{
		Client:  target.Client,
		RelPath: target.RelPath,
		AbsPath: absPath,
		Display: target.RelPath,
	}

	existing, err := os.ReadFile(absPath)
	if err != nil {
		if !os.IsNotExist(err) {
			return mcpInstallResult{}, diag.Diagnostic{
				File:    target.RelPath,
				Message: fmt.Sprintf("reading %s: %v", target.RelPath, err),
				Hint:    fmt.Sprintf("check permissions on %s and re-run `krate mcp install`", target.RelPath),
			}
		}
		var top any = map[string]json.RawMessage{"krate": json.RawMessage(desiredBytes)}
		for i := len(target.ServersPath) - 1; i >= 0; i-- {
			top = map[string]any{target.ServersPath[i]: top}
		}
		formatted, merr := formatMCPJSON(top)
		if merr != nil {
			return mcpInstallResult{}, merr
		}
		res.Status = mcpInstallCreated
		res.Content = formatted
		return res, nil
	}

	var top map[string]json.RawMessage
	if uerr := json.Unmarshal(existing, &top); uerr != nil {
		return mcpInstallResult{}, invalidJSONDiagnostic(target.RelPath, existing, uerr)
	}
	if top == nil {
		return mcpInstallResult{}, diag.New(
			target.RelPath,
			1,
			1,
			fmt.Sprintf("expected a JSON object at top level of %s", target.RelPath),
			fmt.Sprintf("replace %s with a JSON object (such as `{}`) and re-run `krate mcp install`", target.RelPath),
			firstSourceLine(existing),
		)
	}

	status, merr := mergeMCPServer(top, target, target.ServersPath, json.RawMessage(desiredBytes), desiredBytes, force, existing)
	if merr != nil {
		return mcpInstallResult{}, merr
	}
	if status == mcpInstallUnchanged || status == mcpInstallConflict {
		res.Status = status
		return res, nil
	}

	formatted, err := formatMCPJSON(top)
	if err != nil {
		return mcpInstallResult{}, err
	}
	res.Status = status
	res.Content = formatted
	return res, nil
}

// mergeMCPServer walks path inside obj (creating missing objects), puts the
// krate entry in the last object and reports what changed. obj is modified in
// place only when the status is updated or overwritten.
func mergeMCPServer(obj map[string]json.RawMessage, target mcpClientTarget, path []string, entry json.RawMessage, desired []byte, force bool, existing []byte) (mcpInstallStatus, error) {
	key := path[0]
	var child map[string]json.RawMessage
	raw, has := obj[key]
	if has {
		if uerr := json.Unmarshal(raw, &child); uerr != nil || child == nil {
			return "", diag.New(
				target.RelPath, 1, 1,
				fmt.Sprintf("%q in %s must be a JSON object", key, target.RelPath),
				fmt.Sprintf("fix %q in %s so it is a JSON object, then re-run `krate mcp install`", key, target.RelPath),
				firstSourceLine(existing),
			)
		}
	} else {
		child = map[string]json.RawMessage{}
	}

	status := mcpInstallUpdated
	if len(path) > 1 {
		var err error
		status, err = mergeMCPServer(child, target, path[1:], entry, desired, force, existing)
		if err != nil || status == mcpInstallUnchanged || status == mcpInstallConflict {
			return status, err
		}
	} else {
		if existingKrate, hasKrate := child["krate"]; hasKrate {
			same, cerr := jsonSemanticallyEqual(existingKrate, desired)
			if cerr != nil {
				return "", invalidJSONDiagnostic(target.RelPath, existing, cerr)
			}
			if same {
				return mcpInstallUnchanged, nil
			}
			if !force {
				return mcpInstallConflict, nil
			}
			status = mcpInstallOverwritten
		}
		child["krate"] = entry
	}
	childRaw, err := json.Marshal(child)
	if err != nil {
		return "", err
	}
	obj[key] = json.RawMessage(childRaw)
	return status, nil
}

func formatMCPJSON(v any) ([]byte, error) {
	data, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return nil, err
	}
	return append(data, '\n'), nil
}

func jsonSemanticallyEqual(a, b []byte) (bool, error) {
	var va, vb any
	if err := json.Unmarshal(a, &va); err != nil {
		return false, err
	}
	if err := json.Unmarshal(b, &vb); err != nil {
		return false, err
	}
	return reflect.DeepEqual(va, vb), nil
}

func invalidJSONDiagnostic(relPath string, data []byte, err error) diag.Diagnostic {
	line, col := 1, 1
	srcLine := firstSourceLine(data)
	var synErr *json.SyntaxError
	if errors.As(err, &synErr) {
		line, col, srcLine = jsonOffsetLocation(data, synErr.Offset)
	}
	return diag.New(
		relPath,
		line,
		col,
		fmt.Sprintf("invalid JSON in %s: %v", relPath, err),
		fmt.Sprintf("fix the JSON syntax in %s and re-run `krate mcp install`", relPath),
		srcLine,
	)
}

func jsonOffsetLocation(data []byte, offset int64) (line, col int, srcLine string) {
	if len(data) == 0 {
		return 1, 1, ""
	}
	idx := int(offset) - 1
	if idx < 0 {
		idx = 0
	}
	if idx > len(data) {
		idx = len(data)
	}
	line = 1
	lineStart := 0
	for i := 0; i < idx; i++ {
		if data[i] == '\n' {
			line++
			lineStart = i + 1
		}
	}
	lineEnd := bytes.IndexByte(data[lineStart:], '\n')
	if lineEnd < 0 {
		lineEnd = len(data)
	} else {
		lineEnd += lineStart
	}
	col = idx - lineStart + 1
	if col < 1 {
		col = 1
	}
	srcLine = strings.TrimRight(string(data[lineStart:lineEnd]), "\r")
	return line, col, srcLine
}

func firstSourceLine(data []byte) string {
	if len(data) == 0 {
		return ""
	}
	end := bytes.IndexByte(data, '\n')
	if end < 0 {
		end = len(data)
	}
	return strings.TrimRight(string(data[:end]), "\r")
}

func printMCPInstallResults(w io.Writer, results []mcpInstallResult, dryRun bool) {
	if dryRun {
		fmt.Fprintf(w, "MCP install (dry run, no files written):\n")
	}
	wouldWrite := 0
	for _, r := range results {
		switch r.Status {
		case mcpInstallCreated:
			wouldWrite++
			if dryRun {
				fmt.Fprintf(w, "  %s+%s %s (%s): would create\n", cGreen, cReset, r.Display, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): created\n", cGreen, cReset, r.Display, r.Client)
			}
		case mcpInstallUpdated:
			wouldWrite++
			if dryRun {
				fmt.Fprintf(w, "  %s+%s %s (%s): would update\n", cGreen, cReset, r.Display, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): updated\n", cGreen, cReset, r.Display, r.Client)
			}
		case mcpInstallOverwritten:
			wouldWrite++
			if dryRun {
				fmt.Fprintf(w, "  %s+%s %s (%s): would update (replace existing \"krate\" entry)\n", cGreen, cReset, r.Display, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): updated (replaced existing \"krate\" entry)\n", cGreen, cReset, r.Display, r.Client)
			}
		case mcpInstallUnchanged:
			fmt.Fprintf(w, "  %s-%s %s (%s): unchanged (already configured)\n", cGray, cReset, r.Display, r.Client)
		case mcpInstallConflict:
			fmt.Fprintf(w, "  %s!%s %s (%s): skipped (existing \"krate\" entry differs; re-run with --force to replace)\n", cYellow, cReset, r.Display, r.Client)
		case mcpInstallSnippet:
			fmt.Fprintf(w, "  %s!%s %s (%s): not changed (cannot merge safely); add this by hand:\n", cYellow, cReset, r.Display, r.Client)
			for _, l := range strings.Split(strings.TrimRight(r.Snippet, "\n"), "\n") {
				fmt.Fprintf(w, "      %s\n", l)
			}
		}
	}
	if dryRun && wouldWrite > 0 {
		fmt.Fprintf(w, "Re-run without --dry-run to write these files.\n")
	}
}
