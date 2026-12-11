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

// mcpClientTarget describes one project-scoped MCP client config file.
type mcpClientTarget struct {
	Client     string
	RelPath    string
	ServersKey string
	Entry      mcpStdioEntry
}

type mcpStdioEntry struct {
	Type    string   `json:"type,omitempty"`
	Command string   `json:"command"`
	Args    []string `json:"args"`
}

var mcpClientTargets = []mcpClientTarget{
	{
		Client:     "claude",
		RelPath:    ".mcp.json",
		ServersKey: "mcpServers",
		Entry:      mcpStdioEntry{Command: "krate", Args: []string{"mcp"}},
	},
	{
		Client:     "cursor",
		RelPath:    ".cursor/mcp.json",
		ServersKey: "mcpServers",
		Entry:      mcpStdioEntry{Command: "krate", Args: []string{"mcp"}},
	},
	{
		Client:     "vscode",
		RelPath:    ".vscode/mcp.json",
		ServersKey: "servers",
		Entry:      mcpStdioEntry{Type: "stdio", Command: "krate", Args: []string{"mcp"}},
	},
}

// mcpInstallStatus classifies what mcp install does for one client file.
type mcpInstallStatus string

const (
	mcpInstallCreated     mcpInstallStatus = "created"
	mcpInstallUpdated     mcpInstallStatus = "updated"
	mcpInstallOverwritten mcpInstallStatus = "overwritten"
	mcpInstallUnchanged   mcpInstallStatus = "unchanged"
	mcpInstallConflict    mcpInstallStatus = "conflict"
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
}

func printMCPInstallUsage(w io.Writer) {
	writeHelp(w, "Usage: krate mcp install [dir] [--client claude|cursor|vscode|all] [--allow-tasks L] [--dry-run] [--force]\n\n")
	writeHelp(w, "Write project-scoped MCP client config files for `krate mcp`.\n")
	writeHelp(w, "Merges into existing JSON files, preserving other servers and top-level keys.\n\n")
	writeHelp(w, "Clients:\n")
	writeHelp(w, "  claude    .mcp.json (Claude Code)\n")
	writeHelp(w, "  cursor    .cursor/mcp.json (Cursor)\n")
	writeHelp(w, "  vscode    .vscode/mcp.json (VS Code)\n")
	writeHelp(w, "  all       All of the above (default)\n\n")
	writeHelp(w, "Flags:\n")
	writeHelp(w, "  --client C  Client to configure: claude, cursor, vscode, or all (default: all)\n")
	writeHelp(w, "  --allow-tasks L  Start the server with gated tools enabled: dev, browser, typecheck, format, test (comma list)\n")
	writeHelp(w, "  --dry-run   Print planned changes without writing files\n")
	writeHelp(w, "  --force     Replace an existing differing \"krate\" entry\n")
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

func selectMCPInstallTargets(client string) ([]mcpClientTarget, error) {
	if client == "" || client == "all" {
		out := make([]mcpClientTarget, len(mcpClientTargets))
		copy(out, mcpClientTargets)
		return out, nil
	}
	for _, t := range mcpClientTargets {
		if t.Client == client {
			return []mcpClientTarget{t}, nil
		}
	}
	return nil, diag.Diagnostic{
		Message: fmt.Sprintf("unknown MCP client %q", client),
		Hint:    "pass --client claude, cursor, vscode, or all",
	}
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

	var results []mcpInstallResult
	var errs []error
	for _, t := range targets {
		if opts.Command != "" {
			t.Entry.Command = opts.Command
			t.Entry.Args = opts.Args
		}
		if len(tasks) > 0 {
			args := append([]string(nil), t.Entry.Args...)
			t.Entry.Args = append(args, "--allow-tasks", strings.Join(tasks, ","))
		}
		res, terr := planMCPConfigFile(root, t, opts.Force)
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
		if r.Status == mcpInstallUnchanged || r.Status == mcpInstallConflict {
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

func planMCPConfigFile(root string, target mcpClientTarget, force bool) (mcpInstallResult, error) {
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

	desiredBytes, err := json.Marshal(target.Entry)
	if err != nil {
		return mcpInstallResult{}, err
	}

	res := mcpInstallResult{
		Client:  target.Client,
		RelPath: target.RelPath,
		AbsPath: absPath,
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
		top := map[string]any{
			target.ServersKey: map[string]json.RawMessage{
				"krate": json.RawMessage(desiredBytes),
			},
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

	var servers map[string]json.RawMessage
	rawServers, hasServers := top[target.ServersKey]
	if hasServers {
		if uerr := json.Unmarshal(rawServers, &servers); uerr != nil || servers == nil {
			return mcpInstallResult{}, diag.New(
				target.RelPath,
				1,
				1,
				fmt.Sprintf("%q in %s must be a JSON object", target.ServersKey, target.RelPath),
				fmt.Sprintf("fix %q in %s so it is a JSON object, then re-run `krate mcp install`", target.ServersKey, target.RelPath),
				firstSourceLine(existing),
			)
		}
	} else {
		servers = map[string]json.RawMessage{}
	}

	status := mcpInstallUpdated
	if existingKrate, hasKrate := servers["krate"]; hasKrate {
		same, cerr := jsonSemanticallyEqual(existingKrate, desiredBytes)
		if cerr != nil {
			return mcpInstallResult{}, invalidJSONDiagnostic(target.RelPath, existing, cerr)
		}
		if same {
			res.Status = mcpInstallUnchanged
			return res, nil
		}
		if !force {
			res.Status = mcpInstallConflict
			return res, nil
		}
		status = mcpInstallOverwritten
	}

	servers["krate"] = json.RawMessage(desiredBytes)
	serversRaw, err := json.Marshal(servers)
	if err != nil {
		return mcpInstallResult{}, err
	}
	top[target.ServersKey] = json.RawMessage(serversRaw)

	formatted, err := formatMCPJSON(top)
	if err != nil {
		return mcpInstallResult{}, err
	}
	res.Status = status
	res.Content = formatted
	return res, nil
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
				fmt.Fprintf(w, "  %s+%s %s (%s): would create\n", cGreen, cReset, r.RelPath, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): created\n", cGreen, cReset, r.RelPath, r.Client)
			}
		case mcpInstallUpdated:
			wouldWrite++
			if dryRun {
				fmt.Fprintf(w, "  %s+%s %s (%s): would update\n", cGreen, cReset, r.RelPath, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): updated\n", cGreen, cReset, r.RelPath, r.Client)
			}
		case mcpInstallOverwritten:
			wouldWrite++
			if dryRun {
				fmt.Fprintf(w, "  %s+%s %s (%s): would update (replace existing \"krate\" entry)\n", cGreen, cReset, r.RelPath, r.Client)
			} else {
				fmt.Fprintf(w, "  %s+%s %s (%s): updated (replaced existing \"krate\" entry)\n", cGreen, cReset, r.RelPath, r.Client)
			}
		case mcpInstallUnchanged:
			fmt.Fprintf(w, "  %s-%s %s (%s): unchanged (already configured)\n", cGray, cReset, r.RelPath, r.Client)
		case mcpInstallConflict:
			fmt.Fprintf(w, "  %s!%s %s (%s): skipped (existing \"krate\" entry differs; re-run with --force to replace)\n", cYellow, cReset, r.RelPath, r.Client)
		}
	}
	if dryRun && wouldWrite > 0 {
		fmt.Fprintf(w, "Re-run without --dry-run to write these files.\n")
	}
}
