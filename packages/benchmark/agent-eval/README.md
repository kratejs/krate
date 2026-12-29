# Agent eval

A reproducible eval of how well coding agents complete the same web tasks in a
Krate app and in a Next.js 16 app, each with its own official agent setup. The
published results table is
[Agent eval](https://krate.js.org/docs/guides/agent-eval/), generated from
`packages/web/src/data/agent-eval.json`.

30 framework-neutral tasks x 2 frameworks x 2 agents (Claude Code with
`--model sonnet`, Codex with its default model) = 120 runs, one attempt each,
strictly sequential, 10 minutes per run.

## What each side gets

- **Krate:** the app `create-krate-app --template react` scaffolds (home, about,
  layout with nav, counter, 404), including its `AGENTS.md`, a `CLAUDE.md` that
  imports it, and `.mcp.json` (`npx --no krate mcp --allow-tasks typecheck`) for
  Claude Code. For Codex, `krate mcp install --client codex` writes
  `.codex/config.toml` with the same server. `@krate/{core,runtime,components}`
  are symlinked to this checkout's built packages, and the compiler is a source
  build in `packages/core/bin/krate`. `npx --no krate` resolves to that binary:
  `node_modules/.bin/krate` -> `@krate/core/bin/krate.js`, and a source checkout's
  `bin/krate` wins over a platform package (see `packages/core/src/binary.ts`), so
  no fixture change is needed.
- **Next.js:** `create-next-app@16.5.1` (App Router, TypeScript, no Tailwind, npm)
  with the `AGENTS.md` it generates (pointing to the docs bundled in
  `node_modules/next/dist/docs`), a `CLAUDE.md` importing it, and
  `next-devtools-mcp@0.4.2` installed locally and configured for both agents
  (`.mcp.json`, `.codex/config.toml`). Pages, content and CSS match the Krate app
  (the global CSS and counter styles are copied from the Krate scaffold).
  `create-next-app` defaults apply otherwise, including Cache Components.

Both agents run with a scrubbed environment (no `CLAUDE*`, `T3*`, `IMPECCABLE*`,
`MCP*`, `ANTHROPIC*`, `OPENAI*`, `CODEX*`, `KRATE*` variables). Claude Code gets
a private `CLAUDE_CONFIG_DIR` with only a copy of the OAuth credentials,
`--disable-slash-commands`, and `--strict-mcp-config` with the project's own
`.mcp.json` (account connectors and plugin MCP servers are not loaded). Codex gets
a private `CODEX_HOME` per run with a symlink to `~/.codex/auth.json` and a config
that sets `approval_policy = "never"`, the `workspace-write` sandbox and network
access, plus `--trust` so the project's `.codex/config.toml` loads. The Claude
credentials copy is kept in sync with `~/.claude/.credentials.json` (the newer one
wins) so a token refresh in a run does not strand your own login.

## Run it

Requirements: Rust and Cargo, Node 20+, pnpm, `claude` and `codex` logged in, Playwright with
Chromium (`pnpm exec playwright install chromium`), network for `create-next-app`.

```sh
# from the repo root
pnpm install --frozen-lockfile
pnpm sync:docs                                   # so search_docs has docs
cargo build --release -p krate-cli
cp target/release/krate-rs packages/core/bin/krate
pnpm --filter @krate/core --filter @krate/runtime --filter @krate/components --filter create-krate-app run build

export AGENT_EVAL_HOME=~/wt/agent-eval           # never under /tmp
cd packages/benchmark/agent-eval
node src/fixtures.mjs                            # build the two templates once
node src/baseline.mjs                            # every task must FAIL on the untouched app
node src/run.mjs --tasks static-page,api-post    # a pilot; omit --tasks for all 120 runs
node src/regrade.mjs                             # regrade final app states after fixing a grader
node src/analyze.mjs                             # writes packages/web/src/data/agent-eval.json
pnpm sync:docs                                   # regenerates the docs page
node --test test/*.test.mjs                      # harness unit tests
```

`run.mjs` is resumable (it skips finished runs; `--force` redoes them) and takes
`--tasks`, `--fws`, `--agents`, `--timeout-min` and `--results`. Per run it writes
`results/<task>__<fw>__<agent>.json` and, under `transcripts/`, the raw agent
transcript, its stderr and the patch the agent made. Transcripts are not committed.

This directory is not a pnpm workspace member (`pnpm-workspace.yaml` globs only
`packages/*`) and has no dependencies; Playwright is resolved from the repo.

## Grading

For each run the final app is rebuilt from scratch (a build failure fails the task),
served in production mode (`krate start`, `next start`) and checked with HTTP and
headless Chromium. Graders (`src/tasks.mjs`) read behaviour only: text, clicks,
status codes, titles, accessible names. The same code grades both frameworks.
Krate diagnostics (`KR` codes) printed during the grading build are recorded in
the result as `krateWarnings`.

## Metrics

Pass or fail, wall time of the agent, tool calls (for Claude Code also its own
turn count), build attempts (agent shell commands that run a build), whether MCP
tools were used, tokens, and Claude Code's reported cost. Codex does not report cost.

## Files

- `src/tasks.mjs` - the 30 tasks, seeds and graders.
- `src/fixtures.mjs` - builds the two template apps; `fixtures/next/overlay` is the Next app's source.
- `src/agents.mjs` - runs Claude Code and Codex, parses their transcripts.
- `src/grade.mjs` - build, serve and Playwright helpers.
- `src/run.mjs`, `src/baseline.mjs`, `src/regrade.mjs`, `src/analyze.mjs`.
