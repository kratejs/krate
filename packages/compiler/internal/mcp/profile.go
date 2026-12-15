package mcp

import (
	"fmt"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/migrate"
)

// Tool profiles. "core" (the default) lists the tools agents use for everyday
// work; "all" lists every tool. migrate_nextjs joins core automatically in a
// project that has next.config.* or a next dependency, so migration is
// discoverable where it applies without costing every other session context. Each listed tool costs context on every
// request, so the core profile leaves out aliases, tools another tool already
// covers, and one-off migrations. Unlisted tools stay callable by name.
const (
	profileCore = "core"
	profileAll  = "all"
)

// outsideCore are the tools the core profile does not list, with the reason
// shown in the server instructions.
var outsideCore = map[string]string{
	"get_history":    "alias of list_changes",
	"list_changes":   "git_diff shows working-tree changes; undo reverts MCP edits",
	"explain":        "explain_page and impact cover it",
	"apply_fix":      "edit_file makes the same find/replace edit",
	"upgrade":        "one-time 0.4 to 0.5 upgrade",
	"migrate_nextjs": "one-time Next.js migration plan",
	// Visual editors call these by source location; agents
	// edit code with edit_file.
	"jsx_inspect":     "visual editor tool: one element at a data-krate-src location",
	"jsx_edit":        "visual editor tool: edit_file makes code edits",
	"list_components": "visual editor tool: workspace_symbols finds components",
}

// gatedTools are tools that run project code and need an allowTasks entry.
var gatedTools = map[string]string{
	"dev_server":   "dev",
	"page_check":   "browser",
	"browser_eval": "browser",
	"typecheck":    "typecheck",
	"format_file":  "format",
}

// toolProfile resolves the profile from the CLI option, then the policy file.
func (s *Service) toolProfile() string {
	p := strings.TrimSpace(s.toolsOption)
	if p == "" && s.policy != nil {
		p = strings.TrimSpace(s.policy.Tools)
	}
	if p == profileAll {
		return profileAll
	}
	return profileCore
}

// hiddenTools lists the registered tools left out of tools/list: those
// outside the profile and gated tools this project has not enabled.
func (s *Service) hiddenTools() (profile []string, gated []string) {
	if s.toolProfile() == profileCore {
		next := migrate.IsNextProject(s.root)
		for name := range outsideCore {
			if name == "migrate_nextjs" && next {
				continue
			}
			profile = append(profile, name)
		}
	}
	allowed := s.allowedTasks()
	for name, task := range gatedTools {
		if !allowed[task] {
			gated = append(gated, name)
		}
	}
	sort.Strings(profile)
	sort.Strings(gated)
	return profile, gated
}

// gatedRefusal is the error for a gated tool the project has not enabled. It
// tells the agent to report the gap instead of working around it.
func gatedRefusal(tool, task, why string) string {
	return fmt.Sprintf("%s is off in this project because it %s. Do not work around this: tell the user it is unavailable and continue with the other tools. "+
		"The user can enable it by adding %q to allowTasks in .krate/mcp.json or by starting the server with krate mcp --allow-tasks %s.", tool, why, task, task)
}

// baseInstructions is the initialize guidance: how to work, plus the Krate API
// facts agents most often guess wrong.
const baseInstructions = "Krate is a TSX web framework: pages in src/pages (root layout src/pages/_layout.tsx), components in src/components, API routes in src/api, content collections configured under content: in krate.config.ts. " +
	"Start with get_project_metadata or list_routes. Before guessing any Krate API, call search_docs (it searches the framework docs, not the project); pass slug from a result to read a whole page. " +
	"Write tools (edit_file, create_file, batch_edit, apply_patch, create_page, create_content, edit_content, move_file, delete_file) return a dry-run diff unless apply:true; undo reverts an applied edit, and git_diff shows what changed in the working tree. " +
	"Verify with build, check or get_diagnostics (source \"build\" errors fail the build; source \"check\" findings are a11y/SEO/perf gates), and explain_page or why_hydrated for what a page ships. " +
	"Krate API essentials: state is createSignal from '@krate/runtime' (const [n, setN] = createSignal(0); read n()); " +
	"a page sets <title>/description with export const metadata = { title, description } or a <Head> element (no import); " +
	"pages are static by default, export const config = { ssr: true } renders per request and { isr: true, revalidate: 300 } caches and regenerates; " +
	"dynamic routes ([slug].tsx) export generateStaticParams(); getCollection('name') from 'krate/content' returns entries with slug, data and html; " +
	"client:visible/client:idle only defer npm package islands, a Krate component with state hydrates with its page (KR8012); " +
	"a module whose first statement is \"use server\" exports server actions used as <form action={fn}>; " +
	"API routes are src/api/<name>.ts exporting GET/POST(request) that return a Response; middleware.ts exports middleware and config.matcher; " +
	"site-wide SEO defaults (url, name, description, image) live under site: in krate.config.ts."

// instructions returns the initialize instructions for this session, naming
// the tools that are not listed and how to get them.
func (s *Service) instructions() string {
	var b strings.Builder
	b.WriteString(baseInstructions)
	profile, gated := s.hiddenTools()
	if s.toolProfile() == profileCore && migrate.IsNextProject(s.root) {
		b.WriteString(" This project has a Next.js setup: migrate_nextjs plans the move to Krate (preflight summary, route inventory, manual items) and writes nothing.")
	}
	if len(gated) > 0 {
		tasks := map[string]bool{}
		for _, name := range gated {
			tasks[gatedTools[name]] = true
		}
		var list []string
		for t := range tasks {
			list = append(list, t)
		}
		sort.Strings(list)
		fmt.Fprintf(&b, " Not enabled in this project (they run project code): %s. If a task needs one, say so to the user, who can enable it with krate mcp --allow-tasks %s or allowTasks in .krate/mcp.json.",
			strings.Join(gated, ", "), strings.Join(list, ","))
	}
	if len(profile) > 0 {
		fmt.Fprintf(&b, " Also available with krate mcp --tools all: %s.", strings.Join(profile, ", "))
	}
	return b.String()
}
