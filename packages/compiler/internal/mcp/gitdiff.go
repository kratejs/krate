package mcp

import (
	"context"
	"path/filepath"
	"strings"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/execx"
)

const gitDiffDefaultBytes = 20000

// toolGitDiff reports the working-tree changes against HEAD: changed and
// untracked files, then a unified diff. Paths the policy refuses to read are
// listed by name only. Outside a repository it falls back to the MCP
// transaction history.
func (s *Service) toolGitDiff(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	maxBytes := argInt(args, "maxBytes", gitDiffDefaultBytes)
	if maxBytes < 1000 {
		maxBytes = 1000
	}
	if maxBytes > 200000 {
		maxBytes = 200000
	}
	var scope []string
	if p := strings.TrimSpace(argString(args, "path")); p != "" {
		_, rel, err := s.resolveEditTarget(p)
		if err != nil {
			return ErrorResult(err.Error()), nil
		}
		scope = []string{"--", rel}
	}
	git := func(gitArgs ...string) (string, error) {
		full := append([]string{"-C", s.root, "-c", "core.quotepath=off"}, gitArgs...)
		out, err := execx.Output(ctx, execx.Timeout("KRATE_GIT_TIMEOUT", 30*time.Second), "", []string{"GIT_OPTIONAL_LOCKS=0"}, "git", full...)
		return string(out), err
	}
	if _, err := git("rev-parse", "--is-inside-work-tree"); err != nil {
		return s.toolListChanges(ctx, map[string]any{"limit": 20.0})
	}

	head, _ := git("log", "-1", "--format=%h %s")
	branch, _ := git("rev-parse", "--abbrev-ref", "HEAD")
	status, err := git(append([]string{"status", "--porcelain=v1", "--untracked-files=all"}, scope...)...)
	if err != nil {
		return ErrorResult("git status: " + err.Error()), nil
	}
	type change struct {
		Path   string `json:"path"`
		Status string `json:"status"`
	}
	changes := []change{}
	var hidden []string
	for _, line := range strings.Split(strings.TrimRight(status, "\n"), "\n") {
		if len(line) < 4 {
			continue
		}
		path := strings.TrimSpace(line[3:])
		if i := strings.Index(path, " -> "); i >= 0 {
			path = path[i+4:]
		}
		path = strings.Trim(path, `"`)
		if s.policy != nil && s.policy.denied(filepath.ToSlash(path)) {
			hidden = append(hidden, path)
			continue
		}
		changes = append(changes, change{Path: path, Status: gitStatusWord(line[:2])})
	}

	diff, err := git(append([]string{"diff", "HEAD", "--no-color", "--no-ext-diff", "--find-renames"}, scope...)...)
	if err != nil {
		// A repository without commits has no HEAD to diff against.
		diff, _ = git(append([]string{"diff", "--no-color", "--no-ext-diff"}, scope...)...)
	}
	diff = s.dropDeniedDiffSections(diff)
	truncated := false
	if len(diff) > maxBytes {
		diff = diff[:maxBytes]
		truncated = true
	}
	out := map[string]any{
		"branch":  strings.TrimSpace(branch),
		"head":    strings.TrimSpace(head),
		"changes": changes,
		"count":   len(changes),
		"diff":    diff,
		"note":    "untracked files are listed but not diffed; read them with read_file",
	}
	if truncated {
		out["truncated"] = true
		out["hint"] = "the diff was cut at maxBytes; pass path to see one file"
	}
	if len(hidden) > 0 {
		out["withheld"] = hidden
	}
	return JSONResult(out)
}

// gitStatusWord turns a porcelain XY code into a word.
func gitStatusWord(xy string) string {
	switch {
	case xy == "??":
		return "untracked"
	case strings.ContainsRune(xy, 'D'):
		return "deleted"
	case strings.ContainsRune(xy, 'R'):
		return "renamed"
	case strings.ContainsRune(xy, 'A'):
		return "added"
	case strings.ContainsRune(xy, 'U'):
		return "conflicted"
	default:
		return "modified"
	}
}

// dropDeniedDiffSections removes the per-file sections of a unified diff for
// files the policy refuses to read, so git_diff cannot leak an .env file.
func (s *Service) dropDeniedDiffSections(diff string) string {
	if s.policy == nil || diff == "" {
		return diff
	}
	var b strings.Builder
	keep := true
	for _, line := range strings.SplitAfter(diff, "\n") {
		if strings.HasPrefix(line, "diff --git ") {
			fields := strings.Fields(line)
			keep = true
			for _, f := range fields[2:] {
				p := strings.TrimPrefix(strings.TrimPrefix(f, "a/"), "b/")
				if s.policy.denied(p) {
					keep = false
				}
			}
		}
		if keep {
			b.WriteString(line)
		}
	}
	return b.String()
}
