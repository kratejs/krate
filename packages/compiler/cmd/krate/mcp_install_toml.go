package main

import (
	"fmt"
	"os"
	"regexp"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/pluginapi"
)

var (
	// tomlKrateHeader matches [mcp_servers.krate] and its sub-tables such as
	// [mcp_servers.krate.env].
	tomlKrateHeader = regexp.MustCompile(`^\s*\[\s*mcp_servers\s*\.\s*("krate"|krate)\s*(\.[^\]]*)?\]\s*(#.*)?$`)
	// tomlAnyHeader matches any table or array-of-tables header line.
	tomlAnyHeader = regexp.MustCompile(`^\s*\[`)
	// tomlOpaqueMCP matches forms of mcp_servers that line-based editing
	// cannot reason about: a bare [mcp_servers] table, or a dotted or inline
	// mcp_servers key.
	tomlOpaqueMCP = regexp.MustCompile(`^\s*(\[\s*mcp_servers\s*\]|mcp_servers\s*[.=])`)
)

// tomlString quotes s as a TOML basic string.
func tomlString(s string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch {
		case r == '"':
			b.WriteString(`\"`)
		case r == '\\':
			b.WriteString(`\\`)
		case r == '\n':
			b.WriteString(`\n`)
		case r == '\t':
			b.WriteString(`\t`)
		case r < 0x20 || r == 0x7f:
			fmt.Fprintf(&b, `\u%04X`, r)
		default:
			b.WriteRune(r)
		}
	}
	b.WriteByte('"')
	return b.String()
}

// codexTOMLBlock is the table Codex reads for the krate server.
func codexTOMLBlock(command string, args []string) string {
	quoted := make([]string, len(args))
	for i, a := range args {
		quoted[i] = tomlString(a)
	}
	return "[mcp_servers.krate]\ncommand = " + tomlString(command) + "\nargs = [" + strings.Join(quoted, ", ") + "]\n"
}

// tomlMeaningfulLines returns trimmed non-blank, non-comment lines.
func tomlMeaningfulLines(s string) []string {
	var out []string
	for _, l := range strings.Split(strings.ReplaceAll(s, "\r\n", "\n"), "\n") {
		l = strings.TrimSpace(l)
		if l == "" || strings.HasPrefix(l, "#") {
			continue
		}
		out = append(out, l)
	}
	return out
}

// planMCPTOMLFile plans the Codex config.toml edit without a TOML library.
// It only ever appends a new [mcp_servers.krate] table, or, with force,
// replaces an existing krate table delimited by table headers. Anything it
// cannot reason about line by line (multi-line strings, an inline or dotted
// mcp_servers key) is left untouched and the snippet is returned instead.
func planMCPTOMLFile(root string, target mcpClientTarget, command string, args []string, force bool) (mcpInstallResult, error) {
	absPath, err := pluginapi.SafeJoin(root, target.RelPath)
	if err != nil {
		return mcpInstallResult{}, diag.Diagnostic{
			File:    target.RelPath,
			Message: err.Error(),
			Hint:    fmt.Sprintf("ensure %s stays inside the project root without symlinks pointing outside", target.RelPath),
		}
	}
	block := codexTOMLBlock(command, args)
	res := mcpInstallResult{Client: target.Client, RelPath: target.RelPath, AbsPath: absPath, Display: target.RelPath}

	existingBytes, err := os.ReadFile(absPath)
	if err != nil {
		if !os.IsNotExist(err) {
			return mcpInstallResult{}, diag.Diagnostic{
				File:    target.RelPath,
				Message: fmt.Sprintf("reading %s: %v", target.RelPath, err),
				Hint:    fmt.Sprintf("check permissions on %s and re-run `krate mcp install`", target.RelPath),
			}
		}
		res.Status = mcpInstallCreated
		res.Content = []byte(block)
		return res, nil
	}

	text := string(existingBytes)
	nl := "\n"
	if strings.Contains(text, "\r\n") {
		nl = "\r\n"
	}
	unsafe := strings.Contains(text, `"""`) || strings.Contains(text, `'''`)
	lines := strings.Split(strings.ReplaceAll(text, "\r\n", "\n"), "\n")
	first := -1
	for i, l := range lines {
		if tomlOpaqueMCP.MatchString(l) {
			unsafe = true
		}
		if tomlKrateHeader.MatchString(l) {
			if first < 0 {
				first = i
			}
		}
	}
	if unsafe {
		res.Status = mcpInstallSnippet
		res.Snippet = block
		return res, nil
	}

	if first < 0 {
		out := text
		if out != "" && !strings.HasSuffix(out, "\n") {
			out += nl
		}
		if strings.TrimSpace(out) != "" {
			out += nl
		}
		out += strings.ReplaceAll(block, "\n", nl)
		res.Status = mcpInstallUpdated
		res.Content = []byte(out)
		return res, nil
	}

	// The existing krate table runs from the first krate header to the next
	// header that is not a krate sub-table. Krate headers must be contiguous.
	end := first + 1
	for end < len(lines) && (!tomlAnyHeader.MatchString(lines[end]) || tomlKrateHeader.MatchString(lines[end])) {
		end++
	}
	for i := end; i < len(lines); i++ {
		if tomlKrateHeader.MatchString(lines[i]) {
			res.Status = mcpInstallSnippet
			res.Snippet = block
			return res, nil
		}
	}
	existingBlock := strings.Join(lines[first:end], "\n")
	if strings.Join(tomlMeaningfulLines(existingBlock), "\n") == strings.Join(tomlMeaningfulLines(block), "\n") {
		res.Status = mcpInstallUnchanged
		return res, nil
	}
	if !force {
		res.Status = mcpInstallConflict
		return res, nil
	}
	var kept []string
	kept = append(kept, lines[:first]...)
	kept = append(kept, strings.Split(strings.TrimSuffix(block, "\n"), "\n")...)
	if end < len(lines) {
		kept = append(kept, "")
		kept = append(kept, lines[end:]...)
	} else {
		kept = append(kept, "")
	}
	res.Status = mcpInstallOverwritten
	res.Content = []byte(strings.Join(kept, nl))
	return res, nil
}
