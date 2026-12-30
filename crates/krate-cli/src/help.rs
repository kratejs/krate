//! `krate help` and `krate <command> --help`.

pub const USAGE: &str = "Usage: krate [flags] <command> [dir]

Commands:
  build     Build the project for production
  dev       Start the development server with hot reload
  serve     Build, then serve for preview (alias: preview)
  start     Serve the existing build without rebuilding (production)
  types     Generate route/content TypeScript declarations
  typecheck Generate types and run tsc
  go:init   Set up go.mod/go.work so editors resolve Go API route helpers
  check     Run compiler-enforced quality gates (a11y/SEO/perf)
  verify    Check responsive layouts in a real browser
  fix       Apply safe source fixes (dry-run unless --apply)
  migrate   Plan or apply a framework migration
  inspect   Print the compiled site model (--json for machine-readable)
  deploy    Build and write host adapter files (netlify/vercel/...)
  clean     Remove build output (dist) and the compiler cache (.krate/cache)
  doctor    Print a diagnostic summary of the project and toolchain
  upgrade   Upgrade @krate/* packages to latest or a given version
  info      Print a paste-ready environment report for bug reports
  explain   Explain a diagnostic code (krate explain KR7110)
  config    Print the fully resolved configuration
  plugin    Manage plugins (add <pkg>)
  native    Desktop target (experimental): check, init, dev, build, ...
  init      Scaffold a new project (alias: create; via the npm wrapper)
  mcp       Run the MCP server (Model Context Protocol; --http for HTTP)
  version   Print the version
  help      Print this help, or `krate help <command>`

Flags:
  --config <path>   Path to config file (default: project/krate.config.ts)
  --out-dir <path>  Override output directory
  --watch           Rebuild on file changes (krate build)
  --verbose         Print diagnostic details
  --simple          Plain output: no progress tree, no redrawn lines, no keys
  --profile         Print per-stage build timings and what the cache reused
  --sourcemap       Emit source maps for generated JS
  --no-dce          Disable CSS/JS dead-code elimination
  --table           Print the size of each route (krate build)
  --precompress     Write .br/.gz siblings for compressible assets
  --mode <name>     Environment mode (like KRATE_ENV): loads .env.<name>
  --target <name>   Deploy adapter target (netlify|vercel|cloudflare|gh-pages|docker|node)
  --static-only     Deploy only the static pages of a project that also uses server features
  --json            Machine-readable output (inspect, info, explain, migrate)
  --apply           Write changes (krate fix, krate migrate); dry-run otherwise
  --verify, --force, --no-update-package, --report <path>   krate migrate options
  --schema          Print a JSON Schema instead of the config (krate config)
  --port <n>        Listen port for dev/serve/start
  --host <addr>     Bind address for dev/serve/start
  --no-build        With serve and check: use the existing output
";

/// The help of one command.
pub fn command(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "build" => {
            "Usage: krate build [dir] [--config <path>] [--out-dir <path>] [--mode <name>] [--watch] [--precompress] [--table] [--simple] [--keep-going] [--replace-out-dir] [--profile] [--verbose]

Compile the project to static output.
--watch builds again when files change; a config change is read first.
--profile prints the time of each stage, what the build cache reused and what changed in the output.
--table prints the gzip size of each route and its change since the last build.
--simple prints plain lines, without the progress tree a terminal shows while the build runs.
--keep-going publishes the pages that built when others failed (the build still fails).
The output directory is only replaced when a Krate build wrote it; --replace-out-dir allows replacing another directory (its dotfiles are kept).
Files in the output that no build wrote (.git, CNAME) are kept.
For large script-free static sites, set KRATE_STATIC_BATCH_SIZE to a positive page count (e.g. 4096). This disables build and compression caches and keeps publication atomic where supported.
"
        }
        "dev" => {
            "Usage: krate dev [dir] [--config <path>] [--port <n>] [--host <addr>] [--open] [--qr] [--simple] [--verbose] [--eager] [--warm]

Start the dev server with file watching and live reload. Pages build on
their first request. In a terminal: o opens the browser, r restarts, c clears,
q quits, ? lists the keys.
  --open        Open the browser once the server is up
  --host 0.0.0.0  Listen on the network; the LAN URL is printed for phone testing
  --qr          Print a QR code for the network URL (with --host)
  --simple      Plain lines, no keys
  --port <n>    Listen port. Without it a busy port moves to the next free one; with it a busy port is an error
  --eager       Build every page before serving
  --warm        Build the pages nobody asked for yet in the background while idle
"
        }
        "serve" => {
            "Usage: krate serve [dir] [--config <path>] [--port <n>] [--host <addr>] [--no-build]

Build, then serve the output (preview production locally).
`preview` is an alias for `serve`; use `krate start` to serve an existing build.
Port precedence: --port, KRATE_SERVE_PORT, PORT, then server.port / devServer.port.
"
        }
        "preview" => {
            "Usage: krate preview [dir] [--config <path>] [--port <n>] [--host <addr>] [--no-build]

Build, then serve the output (preview production locally).
`preview` is an alias for `serve`; use `krate start` to serve an existing build.
Port precedence: --port, KRATE_SERVE_PORT, PORT, then server.port / devServer.port.
"
        }
        "start" => {
            "Usage: krate start [dir] [--config <path>] [--port <n>] [--host <addr>]

Serve the existing build output without rebuilding (production start).
Run `krate build` first. `krate serve` builds and then serves.
Port precedence: --port, KRATE_SERVE_PORT, PORT, then server.port / devServer.port.
"
        }
        "types" => {
            "Usage: krate types [dir]

Generate route/content TypeScript declarations (krate-env.d.ts, .krate/types).
"
        }
        "typecheck" => {
            "Usage: krate typecheck [dir]

Generate types, then run tsc --noEmit without its errors about tier decorators.
"
        }
        "go:init" => {
            "Usage: krate go:init [dir]

Set up go.mod/go.work and vendored helpers so editors understand Go API routes (src/api/*.go).
"
        }
        "verify" => "Usage: krate verify [dir] [/route...] [--viewport WIDTHxHEIGHT] [--json]
  --dir PATH          Project directory (use for absolute paths)
  --from build|dev    Use existing output or the running local dev session
  --port N            Use a running loopback server for request-time pages
  --ci                Require a fresh build and complete coverage
  --changed [--base REF]   Check changed pages, widening for shared edits
  --sample N          Check a labeled subset of pages outside CI
  --strict            Include non-blocking clipping and coverage observations
  --profile NAME      responsive, rtl, dark, touch, large-text, long-text, reduced-motion
  --engine NAME       chromium, firefox, webkit (project Playwright required)
  --locale TAG        Browser locale
  --state NAME        Named steps from krate.verify.json
  --watch             Recheck on source or build changes
  --sequential        Use one fresh browser context at a time
  --visual            Save a public PNG under .krate (base64 with --json)
  --view MODE         viewport, crop (--selector CSS), sheet, full (--tile N)
  --overlay           Mark measured regions in the capture
Exit codes: 0 passed, 1 confirmed findings, 2 incomplete or invalid.
",
        "check" => {
            "Usage: krate check [dir] [--no-build]

Run compiler-enforced quality gates (a11y/SEO/perf) on the built output.
--no-build checks the current output without building it first.
"
        }
        "fix" => {
            "Usage: krate fix [dir] [--apply]

Apply conservative, parse-gated source fixes. Dry-run by default.
"
        }
        "migrate" => {
            "Usage: krate migrate [nextjs] [dir] [--apply] [--install] [--verify] [--serve-check] [--probe <path>] [--browser-check] [--responsive] [--compare-origin <url>] [--visual-threshold <percent>] [--generate-content] [--force] [--no-update-package] [--offline] [--skip-libs] [--diff] [--backup-dir <dir>] [--report <path>] [--json]
       krate migrate verify [dir] [--backup <dir>] [--serve-check] [--probe <path>] [--browser-check] [--responsive] [--compare-origin <url>] [--visual-threshold <percent>] [--generate-content] [--json]
       krate migrate backups [dir] [--clean] [--json]
       krate migrate rollback <backup-dir> | --latest [dir]

Plan, apply, verify, or roll back a framework migration. Dry-run by default.
Next.js updates package.json on apply unless --no-update-package.
Vue + Vite: krate migrate [dir] [--offline] [--json] prints a read-only inventory.
Vue components require a manual port. No apply or verification step is available.
"
        }
        "deploy" => {
            "Usage: krate deploy [dir] [--target netlify|vercel|cloudflare|gh-pages|docker|node] [--static-only]

Build the site and write host adapter files (_redirects/_headers, vercel.json, Dockerfile).
Projects with SSR/ISR, API routes, actions or middleware deploy to vercel, netlify and
cloudflare as a serverless function/worker, to --target node as a plain Node server
(dist/.krate/server/server.mjs, no krate binary), or to --target docker. Go and Rust API
routes need docker. --static-only publishes just the static pages.
"
        }
        "inspect" => {
            "Usage: krate inspect [dir] [--json]

Build the site and print its model (routes, sources, modes, deps, outputs).
"
        }
        "clean" => {
            "Usage: krate clean [dir] [--dist | --cache | --all]

Remove build output (dist) and the compiler cache (.krate/cache), and print the space freed.
  --dist    Remove only the build output directory
  --cache   Remove only the compiler cache (.krate/cache)
  --all     Remove the build output and the whole .krate directory (types, logs, cache)
"
        }
        "upgrade" => {
            "Usage: krate upgrade [version|tag] [dir] [--global] [--dry-run]

Move the project's @krate/* packages to the latest version, or to a version or dist-tag you give.
  --global, -g   Upgrade the globally installed krate CLI instead of the project
  --dry-run      Print the plan and the commands without running them
"
        }
        "info" => {
            "Usage: krate info [dir] [--config <path>] [--json]

Print a paste-ready environment report (OS, Node, package manager, @krate versions, config summary) for bug reports.
"
        }
        "explain" => {
            "Usage: krate explain <code> [--json]

Print the cause, the fix and a docs link for a diagnostic code, e.g. krate explain KR7110.
"
        }
        "doctor" => {
            "Usage: krate doctor [dir] [--fix]

Print a diagnostic summary of the project and toolchain.
  --fix   Repair what it can: an older @krate/core than this binary, a missing .gitignore entry, a stale .krate cache, a Cargo.toml for src/api/*.rs
"
        }
        "config" => {
            "Usage: krate config [dir] [--mode <mode>] [--config <path>] [--schema]

Print the fully resolved configuration as JSON (--schema prints a JSON Schema).
"
        }
        "plugin" => {
            "Usage: krate plugin add <package> [dir]

Install a JavaScript or TypeScript plugin and print the config that registers it.
Go binary plugins (runtime: \"go\") are not supported.
"
        }
        "init" | "create" => {
            "Usage: krate init [dir] [--template react|krate|dashboard] [--tailwind|--no-tailwind] [--with auth,drizzle,vitest] [--yes] [--use-npm|--use-pnpm|--use-yarn|--use-bun] [--skip-install] [--no-git]
       krate init add <add-on...>

Scaffold a new Krate project (alias: create), or add auth, drizzle or vitest to the project you are in.
  --with <add-ons>  Start with these add-ons, separated by commas
  --yes             Ask nothing: take the default of every option not given
Provided by the @krate/core npm wrapper, which delegates to create-krate-app.
"
        }
        "mcp" => {
            "Usage: krate mcp [dir] [--http] [--host 127.0.0.1] [--port 7331] [--token TOKEN]
       krate mcp install [dir] [--client C[,C...]|all] [--allow-tasks L] [--dry-run] [--force]

Run the MCP server (Model Context Protocol) over stdio by default.
  --http        Serve Streamable HTTP at /mcp instead
  --host H      HTTP bind host (default 127.0.0.1; non-loopback needs --token)
  --port N      HTTP port (default 7331)
  --token T     Bearer token (or KRATE_MCP_TOKEN)
  --root N=P    Add a read/index workspace root (repeatable; paths use N:path)
  --allow-tasks L  Enable tools that run project code: dev, browser, typecheck, format, test (comma list; adds to allowTasks in .krate/mcp.json)
  --tools P     Tool profile to list: core (default) or all

Subcommands:
  install       Write project MCP client config; see krate mcp install --help
"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_listed_command_has_help() {
        let listed = super::USAGE
            .split("Commands:\n")
            .nth(1)
            .and_then(|t| t.split("\n\n").next())
            .unwrap();
        for line in listed.lines() {
            let cmd = line.split_whitespace().next().unwrap();
            // `native` prints its own.
            if !matches!(cmd, "native" | "version" | "help") {
                let text = super::command(cmd).unwrap_or_else(|| panic!("{cmd}"));
                assert!(text.starts_with(&format!("Usage: krate {cmd}")), "{text}");
            }
        }
    }
}
