# Next.js migration trial on ten open-source sites

29 December 2026 · [Migration PR #189](https://github.com/kratejs/krate/pull/189) · [Original audit](entries.md#nextjs-migration-cli-trial-on-ten-public-sites-29-december-2026)

**Baseline at `dc72646ec`**. Six sites built and four passed all 17
concrete URLs tested in Chromium. The follow-up on this branch rebuilt
Blog and Commerce successfully. Taxonomy reached application configuration
validation. Rechecks used the same pinned archives and isolated test installs.
The table distinguishes a successful build from a working application.

All ten projects passed dry-run source preservation, patch application, backup
inventory and source rollback across **89 planned routes**. All ten installed
with lifecycle scripts disabled and previously populated dependency caches.
Rollback restored each original package manifest and root lockfile, including
absence of a lockfile where applicable. These checks cover separate stages.
A successful install says nothing about whether a native binding can load.

## Site inventory

The project name links to the tested revision. Use the ID in the commands
below. Planned counts include page and API entries. Browser counts cover
concrete page URLs only.

| ID | Project | Planned | Package manager | Furthest verified outcome |
| --- | --- | ---: | --- | --- |
| `blog` | [timlrx/tailwind-nextjs-starter-blog](https://github.com/timlrx/tailwind-nextjs-starter-blog/tree/b45bef66b40c63b6f57c15ee8cd090682238df4c) | 10 | Yarn 3 | Built, 53 HTTP 200s and three 404s |
| `dashboard` | [vercel/next-learn](https://github.com/vercel/next-learn/tree/bb2558441a6673ab76c89914c25018bffa27a2ba/dashboard/final-example) | 9 | pnpm | Built, six HTTP 503s |
| `saas` | [nextjs/saas-starter](https://github.com/nextjs/saas-starter/tree/6e33e58b1e553a41fe22e6b941a7229a002de361) | 12 | pnpm | Built, four HTTP 503s and four 307s |
| `landing` | [Skolaczk/next-starter](https://github.com/Skolaczk/next-starter/tree/a4d25f24c1761a9476c81c2ef15f34b5897a0261) | 3 | npm | Build failed with KR7130 in robots.ts |
| `event` | [vercel/virtual-event-starter-kit](https://github.com/vercel/virtual-event-starter-kit/tree/52db0ef6207af55f80a2cd9fc920c397eb20afeb) | 16 | pnpm | Chromium passed 6/6, four dynamic patterns skipped |
| `nextly` | [web3templates/nextly-template](https://github.com/web3templates/nextly-template/tree/97b3fe2b2bf0a40cf3ca2350752f9aec42748867) | 1 | Yarn 1 | Chromium passed 1/1 |
| `commerce` | [vercel/commerce](https://github.com/vercel/commerce/tree/f7521d57d29f0eb3d23c1399cf9bb299d61fcd21) | 6 | pnpm | Built, two HTTP 503s on next/cache |
| `portfolio` | [vercel/nextjs-portfolio-starter](https://github.com/vercel/nextjs-portfolio-starter/tree/90cfee0f74c25bb3688369a0587e435f8b8f114d) | 6 | Yarn 1 | Chromium passed 5/5, one dynamic pattern skipped |
| `nextra` | [shuding/nextra-docs-template](https://github.com/shuding/nextra-docs-template/tree/7178f3676d2b6fb886b26cdee1c4b1134f37b428) | 5 | pnpm | Chromium passed 5/5 |
| `taxonomy` | [shadcn-ui/taxonomy](https://github.com/shadcn-ui/taxonomy/tree/298a8857c7128a0d121e7f699dfd729f23b3966d) | 21 | pnpm | Build reached application environment validation |

## Reproduce the trial

The initial baseline was `e3ab73929`. Build and browser results were recorded
across successive fixes that landed in `dc72646ec`. The archive control
was repeated after the follow-up changes. The trial used Linux, the debug CLI reporting 0.6.0,
Node 24.22.2 and published Krate 0.6.0 packages. Dependency ranges and
registry contents can change between runs.

Use an isolated, disposable Linux environment without personal credentials.
Planning can evaluate Next config. Installs, generators and builds can run
third-party code. The commands below assume Bash and do not create a sandbox.
Allow downloads for setup and installation, then disable external networking
for verification while retaining loopback. `--offline` only skips font downloads.

### 1. Prepare Krate and the source archives

Start at the Krate repository root. Use the Rust and pnpm versions specified
in the workspace. Keep this shell open for the subsequent steps.

```bash
repo="$PWD"
scratch="$(mktemp -d)"
archives="$scratch/archives"
mkdir -p "$archives" "$scratch/apps" "$scratch/logs"
pnpm install --frozen-lockfile
pnpm build
cargo build -p krate-cli
cli="$repo/target/debug/krate-rs"
pnpm exec playwright install chromium

while read -r id upstream sha; do
  archive="$scratch/$id.tar.gz"
  curl -fsSL --retry 3 "https://codeload.github.com/$upstream/tar.gz/$sha" -o "$archive" || exit 1
  actual="$(gzip -dc "$archive" | git get-tar-commit-id)"
  [[ "$actual" == "$sha" ]] || exit 1
  mkdir "$archives/$id" || exit 1
  tar -xzf "$archive" --strip-components=1 -C "$archives/$id" || exit 1
done <<'SITES'
blog timlrx/tailwind-nextjs-starter-blog b45bef66b40c63b6f57c15ee8cd090682238df4c
dashboard vercel/next-learn bb2558441a6673ab76c89914c25018bffa27a2ba
saas nextjs/saas-starter 6e33e58b1e553a41fe22e6b941a7229a002de361
landing Skolaczk/next-starter a4d25f24c1761a9476c81c2ef15f34b5897a0261
event vercel/virtual-event-starter-kit 52db0ef6207af55f80a2cd9fc920c397eb20afeb
nextly web3templates/nextly-template 97b3fe2b2bf0a40cf3ca2350752f9aec42748867
commerce vercel/commerce f7521d57d29f0eb3d23c1399cf9bb299d61fcd21
portfolio vercel/nextjs-portfolio-starter 90cfee0f74c25bb3688369a0587e435f8b8f114d
nextra shuding/nextra-docs-template 7178f3676d2b6fb886b26cdee1c4b1134f37b428
taxonomy shadcn-ui/taxonomy 298a8857c7128a0d121e7f699dfd729f23b3966d
SITES
```

### 2. Check migration mechanics independently

```bash
node scripts/migrate-sites.mjs "$cli" "$archives"
node --test scripts/migrate-browser.test.mjs
```

The [archive control](scripts/migrate-sites.mjs) copies each tree, checks
dry-run hashes, applies the Git patch to a second copy, compares it with
forced apply, checks saved route counts and verifies rollback. Expect ten
pass lines. The [browser control](scripts/migrate-browser.test.mjs) uses
synthetic pages to check startup errors, failed islands and context isolation.
Neither command builds the ten apps.

### 3. Install and verify one site

Select an ID from the table. Use a fresh copy for each run. The trial used
pnpm 10.33, npm 11.19, Yarn 1.22 and Yarn 3.6.1 for Blog. Ensure the matching
executable is on PATH in the isolated environment. Blog ships its own Yarn
release under `.yarn/releases`. Keep reports outside the application.

```bash
id=blog
source_dir="$archives/$id"
if [[ "$id" == dashboard ]]; then
  source_dir="$source_dir/dashboard/final-example"
fi
app="$(mktemp -d "$scratch/apps/$id.XXXXXX")"
cp -a "$source_dir/." "$app/"
log="$scratch/logs/${app##*/}"
cd "$app" || exit 1
export npm_config_ignore_scripts=true YARN_ENABLE_SCRIPTS=false
if [[ "$id" == blog ]]; then
  unset YARN_IGNORE_SCRIPTS
else
  export YARN_IGNORE_SCRIPTS=true
fi
"$cli" migrate . --offline --json > "$log.plan.json"
"$cli" migrate nextjs . --offline --apply --force --install --json \
  > "$log.install.json" 2> "$log.install.err"
```

Stop if installation failed. Inspect the error log before continuing.
Keep the saved migration manifest in `.krate/migrate/`. Disable external
network access now. The following selects the probe used for each site.
`NODE_PATH` makes the workspace Playwright available without editing the
migrated package manifest.

```bash
case "$id" in
  blog|taxonomy) checks=(--generate-content --serve-check) ;;
  event|nextly|portfolio|nextra) checks=(--browser-check) ;;
  *) checks=(--serve-check) ;;
esac
NODE_PATH="$repo/node_modules" "$cli" migrate verify . "${checks[@]}" --json \
  > "$log.verify.json" 2> "$log.verify.err"
status=$?
printf 'Verification exit %s, logs at %s.*\n' "$status" "$log"
```

When verification exits with 1, inspect `prerequisites` and `buildError` first,
then `checkOk`, `serveCheck.routes`, `browserChecked`, `skipped` and overall
`ok`. Combined apply and verify nests those details under `verification`.
A generator failure or an installation failure is an earlier outcome and
should be recorded separately.

### 4. Check rollback after installation

Run this after inspecting the migrated source and saving any diagnostics.

```bash
"$cli" migrate rollback --latest .
for file in package.json pnpm-lock.yaml yarn.lock package-lock.json npm-shrinkwrap.json bun.lock bun.lockb; do
  if [[ -e "$source_dir/$file" || -e "$app/$file" ]]; then
    cmp "$source_dir/$file" "$app/$file" || exit 1
  fi
done
cd "$repo" || exit 1
```

Expect matching bytes and file presence. A user edit to a recorded lockfile
after installation should cause a conflict. Rollback leaves dependencies and
generator outputs on disk. Discard the disposable app after the comparison.

## Follow-up results and remaining blockers

Use steps 1–3 with the indicated ID and no application secrets. The closure
checks describe what remains to be tested with configured services.

### Blog · `id=blog` · Generated posts now build

- **Reproduce** with Contentlayer2 generation enabled. Inspect
  `src/pages/blog/[...slug].tsx`, the layout map and `components/Comments.tsx`.
- **Earlier failure** was KR7128 on React hooks in Comments and Pliny.
  Explicit layout branches and transitive island detection cleared that failure.
  Chromium loaded the generated HTML for `/blog/code-sample` and
  `/blog/new-features-in-v1` with visible text, links and islands.
- **HTTP verification** reached 53 successful URLs and three 404s after
  applying the configured trailing slash to pages, including the slug ending
  in `v2.0`. The 404s were `/blog/my-fancy-title/`, `/blog/page/3/` and
  `/tags/hello/page/1/`. The source includes a draft tagged `hello` and
  generates parameters before filtering drafts. Compare those paths with
  the original production build before changing the route inventory.
- **Still to test** are live comments and newsletter submissions. Use a
  running server for the homepage and blog index, which need request rendering.

### Taxonomy · `id=taxonomy` · Configuration validation

- **Reproduce** with Contentlayer generation enabled. Inspect
  `components/icons.tsx`, its consumers and `env.mjs`.
- **Observed** KR8013 on the icon registry before the boundary changes.
  The follow-up reached KR8019 on the docs catch-all page. The environment
  validator reported missing auth, database, mail, payment and app URL settings.
  See `prerequisites` for names and source locations.
- **Close when** a configured build renders static and dynamic icons and
  protected routes work with a test account.

### Commerce · `id=commerce` · Storefront runtime

- **Reproduce** with HTTP verification. Follow `src/pages/opengraph-image.tsx`
  into `components/opengraph-image.tsx` and `components/icons/logo.tsx`.
- **Observed** KR7131 before the SVG renderer and Node fallback changes.
  With `SITE_NAME="Test Store"` the logo and title rendered in a 1200 × 630 image.
  The storefront returned 503 on `/` and `/search` because Node could not resolve the
  remaining `next/cache` imports. Check the manual items for `updateTag`,
  `unstable_cacheLife` and `unstable_cacheTag`.
- **Close when** the cache policy and invalidation behavior are ported
  and tested with a configured Shopify test store.

### Dashboard · `id=dashboard` · Authentication and native dependencies

- **Reproduce** from `dashboard/final-example` with `AUTH_SECRET` unset.
- **Observed** HTTP 503 on `/`, `/login`, `/dashboard`, `/dashboard/customers`,
  `/dashboard/invoices` and `/dashboard/invoices/create`. An earlier control
  with test auth settings returned 200 on the homepage and redirected four
  protected URLs. Login then required a native bcrypt binding. Disabled
  lifecycle scripts may explain the missing binding.
- **Close when** the CLI identifies missing auth settings and native modules
  separately. In a configured test environment, check anonymous redirects,
  login and a protected page backed by a test database. Use a real invoice
  ID to probe `/dashboard/invoices/[id]/edit`.

### SaaS · `id=saas` · Database and payment services

- **Reproduce** without `POSTGRES_URL`. Inspect the app's `.env.example`.
- **Observed** HTTP 503 on `/`, `/pricing`, `/sign-in` and `/sign-up`.
  The dashboard and its activity, general and security pages returned 307.
  An earlier placeholder configuration got three pages to 200 before
  pricing required Stripe. A redirect leaves its destination untested.
- **Close when** diagnostics distinguish a missing database URL from a
  Stripe failure. With seeded PostgreSQL and a Stripe test account, exercise
  pricing, sign-in and the protected dashboard. Keep secrets out of reports.

### Next Starter · `id=landing` · Environment validation during metadata generation

- **Reproduce** without application settings. Inspect `src/env.mjs` and
  `src/pages/robots.ts`. Check stderr for the validator's missing key names.
- **Observed** KR7130 while evaluating `robots.ts`. The schema requires
  database, app URL, GitHub, auth and Stripe settings. An earlier placeholder
  run progressed to `sitemap.ts` and failed to resolve `@opentelemetry/api`
  through Next. Recheck that second failure with valid test settings.
- **Close when** the CLI reports missing keys before metadata evaluation,
  both metadata routes build with test settings, and a concrete locale
  URL works. Review `next-intl` and `cacheLife` migration warnings separately.

## Initial Chromium passes and coverage gaps

| ID | Chromium URLs that passed | Additional evidence and gaps |
| --- | --- | --- |
| `event` | `/`, `/expo`, `/jobs`, `/schedule`, `/speakers`, `/ticket-image` | HTTP 200 previously hid failed islands. All six now mounted without detected errors. The verifier still reported 52 warnings. Supply values for `/expo/[slug]`, `/speakers/[slug]`, `/stage/[slug]` and `/tickets/[username]`. |
| `nextly` | `/` | The Heroicons JSX data module and Preact store hook now work on initial load. Exercise interactive controls separately. |
| `portfolio` | `/`, `/photos`, `/posts`, `/posts/markdown`, `/posts/pages` | Both articles appeared. The retained RSS command matched the original feed except for `lastBuildDate`. Supply a real tag for `/tags/[tag]`. |
| `nextra` | `/`, `/about`, `/advanced`, `/advanced/satori`, `/another` | The home title and local navigation returned. Theme and interaction parity remain unverified. |

Use repeatable `--probe` arguments with concrete URLs before rollback.
For example, set `slug` to an existing conference speaker slug and run
`NODE_PATH="$repo/node_modules" "$cli" migrate verify . --browser-check --probe "/speakers/$slug" --json`.
Verification reports patterns without matching examples in
`serveCheck.uncoveredPatterns`. Automatic examples come from emitted routes
and same-site links. Explicit probes can supply missing fixture data.

## Original and migrated comparison

Build an untouched copy of Portfolio with Next.js, serve it on loopback,
and run the following in the migrated copy with the original server port.

```bash
NODE_PATH="$repo/node_modules" "$cli" migrate verify . \
  --compare-origin http://127.0.0.1:3100 --responsive --json
```

The production comparison covered five routes at 375, 768 and 1440 CSS pixels.
Both servers returned pages. The comparison failed on visible text and visual
differences. Inspect `serveCheck.routes[].views` and the saved screenshot pairs.
The original server needs its actual hostname and port for image optimization.
No authenticated sessions or external services were exercised.
