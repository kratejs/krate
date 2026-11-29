package mcp

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

// toolApplyPatch applies a unified diff as one atomic transaction.
func (s *Service) toolApplyPatch(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	patch := argString(args, "patch")
	if patch == "" {
		return ErrorResult("provide patch (a unified diff)"), nil
	}
	apply := argBool(args, "apply", false)
	expected := argStringMap(args, "expected")
	expectedHash := func(rel string) string {
		if v, ok := expected[rel].(string); ok {
			return v
		}
		return ""
	}

	files, err := parseUnifiedPatch(patch)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	tx := newFileTransaction(s)
	for _, pf := range files {
		switch {
		case pf.createOnly():
			abs, rel, err := s.resolveEditTarget(pf.NewPath)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			if _, statErr := os.Stat(abs); statErr == nil {
				return ErrorResult("patch creates " + rel + " but it already exists"), nil
			}
			newText, err := applyFilePatch("", pf)
			if err != nil {
				return ErrorResult(rel + ": " + err.Error()), nil
			}
			if err := validateGoSource(rel, newText); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageWrite(abs, rel, newText, ""); err != nil {
				return ErrorResult(err.Error()), nil
			}
		case pf.deleteOnly():
			abs, rel, err := s.resolveEditTarget(pf.OldPath)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageDelete(abs, rel, expectedHash(rel)); err != nil {
				return ErrorResult(err.Error()), nil
			}
		case pf.rename():
			oldAbs, oldRel, err := s.resolveEditTarget(pf.OldPath)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			newAbs, newRel, err := s.resolveEditTarget(pf.NewPath)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			if _, statErr := os.Stat(newAbs); statErr == nil {
				return ErrorResult("patch moves to " + newRel + " but it already exists"), nil
			}
			data, readErr := os.ReadFile(oldAbs)
			if readErr != nil {
				return ErrorResult("reading " + oldRel + ": " + readErr.Error()), nil
			}
			if h := expectedHash(oldRel); h != "" && hashString(string(data)) != h {
				return ErrorResult(oldRel + " changed since it was read; refresh and retry"), nil
			}
			newText, err := applyFilePatch(string(data), pf)
			if err != nil {
				return ErrorResult(oldRel + ": " + err.Error()), nil
			}
			if err := validateGoSource(newRel, newText); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageWrite(newAbs, newRel, newText, ""); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageDelete(oldAbs, oldRel, hashString(string(data))); err != nil {
				return ErrorResult(err.Error()), nil
			}
		default:
			abs, rel, err := s.resolveEditTarget(pf.OldPath)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			data, readErr := os.ReadFile(abs)
			if readErr != nil {
				return ErrorResult("reading " + rel + ": " + readErr.Error()), nil
			}
			newText, err := applyFilePatch(string(data), pf)
			if err != nil {
				return ErrorResult(rel + ": " + err.Error()), nil
			}
			if err := validateGoSource(rel, newText); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageWrite(abs, rel, newText, expectedHash(rel)); err != nil {
				return ErrorResult(err.Error()), nil
			}
		}
	}
	return s.finishTransaction(tx, apply, "apply patch")
}

// toolBatchEdit applies structured file operations as one transaction.
func (s *Service) toolBatchEdit(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	raw, ok := args["edits"].([]any)
	if !ok || len(raw) == 0 {
		return ErrorResult("provide edits (a non-empty array)"), nil
	}
	apply := argBool(args, "apply", false)
	tx := newFileTransaction(s)
	for i, item := range raw {
		m, ok := item.(map[string]any)
		if !ok {
			return ErrorResult(fmt.Sprintf("edits[%d] must be an object", i)), nil
		}
		target := argString(m, "path")
		if target == "" {
			target = argString(m, "route")
		}
		if target == "" {
			return ErrorResult(fmt.Sprintf("edits[%d] needs path", i)), nil
		}
		expected := argString(m, "expectedSha256")
		op := argString(m, "op")
		to := argString(m, "to")
		if to == "" {
			to = argString(m, "moveTo")
		}
		if op == "move" && to == "" {
			return ErrorResult(fmt.Sprintf("edits[%d] move needs to/moveTo", i)), nil
		}
		if op == "delete" || argBool(m, "delete", false) {
			abs, rel, err := s.resolveEditTarget(target)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageDelete(abs, rel, expected); err != nil {
				return ErrorResult(err.Error()), nil
			}
			continue
		}
		if to != "" || op == "move" {
			fromAbs, fromRel, err := s.resolveEditTarget(target)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			toAbs, toRel, err := s.resolveEditTarget(to)
			if err != nil {
				return ErrorResult(err.Error()), nil
			}
			if _, statErr := os.Stat(toAbs); statErr == nil {
				return ErrorResult("destination already exists: " + toRel), nil
			}
			data, readErr := os.ReadFile(fromAbs)
			if readErr != nil {
				return ErrorResult("reading " + fromRel + ": " + readErr.Error()), nil
			}
			if expected != "" && hashString(string(data)) != expected {
				return ErrorResult(fromRel + " changed since it was read; refresh and retry"), nil
			}
			if err := validateGoSource(toRel, string(data)); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageWrite(toAbs, toRel, string(data), ""); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.stageDelete(fromAbs, fromRel, hashString(string(data))); err != nil {
				return ErrorResult(err.Error()), nil
			}
			continue
		}
		abs, rel, err := s.resolveEditTarget(target)
		if err != nil {
			return ErrorResult(err.Error()), nil
		}
		// A second edit to a file earlier in this batch applies on top of
		// the first instead of failing.
		if prev, ok := tx.staged(rel); ok && op != "create" {
			out, msg := batchEditContent(m, prev, rel, i)
			if msg != "" {
				return ErrorResult(msg), nil
			}
			if err := validateGoSource(rel, out); err != nil {
				return ErrorResult(err.Error()), nil
			}
			if err := tx.restage(rel, out); err != nil {
				return ErrorResult(err.Error()), nil
			}
			continue
		}
		var original string
		data, readErr := os.ReadFile(abs)
		if readErr == nil {
			if op == "create" {
				return ErrorResult("file already exists: " + rel), nil
			}
			original = string(data)
		} else if !os.IsNotExist(readErr) {
			return ErrorResult("reading " + rel + ": " + readErr.Error()), nil
		}
		out, msg := batchEditContent(m, original, rel, i)
		if msg != "" {
			return ErrorResult(msg), nil
		}
		if strings.Contains(original, "\r\n") && out != original {
			out = strings.ReplaceAll(out, "\n", "\r\n")
		}
		if err := validateGoSource(rel, out); err != nil {
			return ErrorResult(err.Error()), nil
		}
		if err := tx.stageWrite(abs, rel, out, expected); err != nil {
			return ErrorResult(err.Error()), nil
		}
	}
	return s.finishTransaction(tx, apply, "batch edit")
}

// batchEditContent applies one batch_edit operation (full content or
// find+replace) to original. A non-empty message is the error to report.
func batchEditContent(m map[string]any, original, rel string, i int) (string, string) {
	if content := argString(m, "content"); content != "" {
		return content, ""
	}
	find := argString(m, "find")
	if find == "" {
		return "", fmt.Sprintf("edits[%d] needs content or find+replace", i)
	}
	matches := strings.Count(original, find)
	if matches == 0 {
		return "", "find text not found in " + rel
	}
	if matches > 1 && !argBool(m, "replaceAll", false) {
		return "", fmt.Sprintf("%q matches %d places in %s; pass replaceAll: true or narrow the find text", find, matches, rel)
	}
	return strings.ReplaceAll(original, find, argString(m, "replace")), ""
}

func (s *Service) finishTransaction(tx *fileTransaction, apply bool, label string) (ToolResult, *rpcError) {
	diff := tx.diff()
	if !apply {
		return TextResult("Dry run (apply: true to " + label + ").\n\n" + diff), nil
	}
	if err := tx.commit(); err != nil {
		return ErrorResult(err.Error()), nil
	}
	return TextResult("Applied " + label + " (" + fmt.Sprint(tx.count()) + " file(s)).\n\n" + diff), nil
}

func (s *Service) toolUndo(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	force := argBool(args, "force", false)
	var id string
	var err error
	if tid := argString(args, "id"); tid != "" {
		id, err = s.undoByID(tid, force)
	} else {
		id, err = s.undoLatest(force)
	}
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	return TextResult("Undid transaction " + id), nil
}

func (s *Service) toolFormatFile(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	target := argString(args, "path")
	if target == "" {
		target = argString(args, "route")
	}
	if target == "" {
		return ErrorResult("provide path"), nil
	}
	apply := argBool(args, "apply", false)
	expected := argString(args, "expectedSha256")
	abs, rel, err := s.resolveEditTarget(target)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	data, readErr := os.ReadFile(abs)
	if readErr != nil {
		return ErrorResult("reading " + rel + ": " + readErr.Error()), nil
	}
	if !isEditableSourceExt(rel) {
		return ErrorResult("no formatter for " + rel + " (supported: .tsx, .ts, .jsx, .js)"), nil
	}
	out, ferr := s.runProjectFormatter(ctx, rel, string(data))
	if ferr != "" {
		return ErrorResult(ferr), nil
	}
	if out == string(data) {
		return TextResult(rel + " is already formatted"), nil
	}
	tx := newFileTransaction(s)
	if err := tx.stageWrite(abs, rel, out, expected); err != nil {
		return ErrorResult(err.Error()), nil
	}
	return s.finishTransaction(tx, apply, "format")
}

// projectFormatter finds the formatter the project has installed, with the
// arguments that format one file from stdin. Krate has no formatter of its own:
// the compiler's printer normalizes the AST and throws layout away.
func (s *Service) projectFormatter(rel string) (bin string, args []string) {
	for _, f := range []struct {
		name string
		args []string
	}{
		{"prettier", []string{"--stdin-filepath", rel}},
		{"biome", []string{"format", "--stdin-file-path=" + rel}},
	} {
		name := f.name
		if runtime.GOOS == "windows" {
			name += ".cmd"
		}
		candidate := filepath.Join(s.root, "node_modules", ".bin", name)
		if _, err := os.Stat(candidate); err == nil {
			return candidate, f.args
		}
	}
	return "", nil
}

// runProjectFormatter formats text with the project's formatter. The second
// result is a message for the caller when it cannot.
func (s *Service) runProjectFormatter(ctx context.Context, rel, text string) (string, string) {
	bin, args := s.projectFormatter(rel)
	if bin == "" {
		return "", "no formatter found for this project: install prettier or @biomejs/biome, then retry. Krate does not format source itself."
	}
	if !s.allowedTasks()["format"] {
		return "", `format_file runs the project's formatter, which loads project config; add "format" to allowTasks in .krate/mcp.json to enable it`
	}
	runCtx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	cmd := exec.CommandContext(runCtx, bin, args...)
	cmd.Dir = s.root
	cmd.Stdin = strings.NewReader(text)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if err := cmd.Run(); err != nil {
		return "", "formatting " + rel + " failed: " + err.Error() + "\n" + strings.TrimSpace(stderr.String())
	}
	return stdout.String(), ""
}
