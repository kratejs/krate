# Krate JS reliability and performance register

Updated 1 January 2027. The earlier local P0 pass uses `e30d116` as its baseline.
Earlier results use the candidate based on `d39e93b`. See
[AGENTS.md](AGENTS.md) for local checks. Keep the original IDs
when updating a finding. The K01â€“K12 findings and the 80 coverage scenarios
use separate numbering. In particular, scenario K5 concerns images and
finding K05 concerns navigation.

## Native starter and build recovery, 1 January 2027

AR07 follow-up against `fc74006e3`. A file at `src` left a partial starter
that blocked the next init. Check starter folders and existing links first
and create files exclusively. A later filesystem failure can still leave
partial output. The next steps use the local npm script. Quote paths and
print the absolute launch path for the current target.

Keep the app executable separate from the app/ directory. Fail on shell
copy errors and wait for the directory release report before printing Done.
Deduplicate package targets, reject conflicting rollout flags and accept
project-relative test globs with a leading ./.

Local macOS arm64 checks passed for the Native library, CLI Native tests
with KRATE_REQUIRE_E2E=1 and the build-only Rust Native smoke using a beta
shell. Windows PowerShell, Linux, GUI behavior and installers remain untested
in this pass. This does not qualify a release candidate.

## Scripts of pages that need little, 1 January 2027

In the product catalogue of `kratejs/index-benchmarks` (`2afe1cb`, 0.6.0)
Astro was ahead, 169.8 to 160.5. Transfer made the difference: 87.3 KiB
against 3.4. The page filters a list, and loaded the whole runtime, the
client router and its fixed markup a second time.

- `compact.js` stands in for the client helpers and the runtime's signal,
  dom, list and effects modules when `compact::fits` shows that the code of
  every page gets by with it, and `holds` finds nothing else in the bundle.
  Events, fields and refs stay the runtime's own modules.
- `compact::settle` leaves fixed elements of page and layout roots to the
  document. A layout has to show its children always: a page inside a
  provider of a package, or behind a condition, can render later without
  the server's markup (`a_page_its_layout_can_hide_comes_back_whole`).
- A site of one page gets no router when no code asks for it.

The browser differential runs 126 of its 211 fixtures on both runtimes. Any
change of signal.ts, dom.ts, list.ts, effects.ts or prelude.js has to be
made in compact.js too. Inline callback refs of new rows attach at once
there and a microtask later in the whole runtime, as listed.

Medians on a shared Linux machine under load, all four alternating (21
visits, 15 rebuilds), with the index that the suite's weights give:

| | 0.6.0 | beta 1 | branch | Astro 7.5.5 |
| --- | ---: | ---: | ---: | ---: |
| Transfer, KiB | 87.29 | 59.28 | 18.39 | 3.36 |
| Heap, MiB | 2.41 | 2.41 | 2.13 | 1.87 |
| Rebuild, ms | 412 | 190 | 152 | 1678 |
| First view, ms | 42.4 | 44.3 | 44.7 | 41.2 |
| Index | 148.5 | 155.9 | 164.7 | 157.7 |

First view and input move by a display frame from run to run. Only a run on
the suite's own machine gives numbers to compare with the published ones.
The static apps of the six-app pilot went from about 45 to 22 KB of script
and passed its functional checks; the request-time one is unchanged.
Remaining: one page that uses context, portals, spread props or an island
puts the whole site on the whole runtime, because its pages share one.

## The runtime of each page, 1 January 2027

Each page has one of three, the first that does all of it. Nothing is mixed
on a page, and pages of one site can differ. Preact and React only come with
islands.

1. Direct code: `direct.rs` writes components as code that walks the server's
   nodes and binds what changes, with the helpers of `direct.js` it calls.
2. The compact runtime: `compact.js`, and the files in `client/compact/` that
   the page's code uses (context, spread props, portals, icons, storage, CSS
   signals, form actions, resources, code that looks into children, Suspense
   with `lazy`, `use` and transitions).
3. The whole runtime: class components and error boundaries, islands, error
   pages, custom elements, `<title>` and `<meta>` in a component.

`KRATE_DIRECT_REPORT=1` tells what each page has and why. `KRATE_DIRECT=0` and
`KRATE_COMPACT=0` turn the first two off, for comparing them.

- A module that uses the runtime is in the bundle once for each of the three
  that has it (`krate:direct/<path>`, `krate:compact/<path>`). Modules of
  @krate/runtime that only need signals are copied in the same way.
- A visitor who goes from page to page keeps the state of modules. One that
  only has signals and memos gets them from `state.js`, which holds the values
  and uses the signals of the page that is shown. Pages that share other state
  (effects, a `Map`) get the same runtime. See `share.rs`.
- Packages are only seen in the bundle. A page whose package needs the whole
  runtime gets that, and the bundle is made again.
- On every page, an element that never changes is only described when the
  document does not have it (`fixed`). It took 6 to 10 % off the script time of
  pages with much of that, and nothing measurable off others.
- The browser differential runs 144 fixtures as direct code and 182 on the
  compact runtime. They match React but for two that are listed. It found that
  an element rendered again with other `dangerouslySetInnerHTML` kept the old
  HTML on the whole runtime (`review/same_shape`).

- On the compact runtime, what waits while the server's markup becomes live
  stops the whole boundary, which starts again over the same nodes when the
  promise settles, as React does it. The whole runtime makes a copy of them.
- A transition keeps what is shown. Neither runtime did: a read that waited
  always showed the fallback, and a transition started outside of a click was
  over before its updates ran (`review/suspense_transition`).
- Direct code can load a module later when that has no components. It is then
  written as direct code too. The docs load their search client that way.
- Each page has the pictures of the icons that its own modules can name. They
  were in the helpers that all pages share.

Docs, 158 pages: 150 are direct, 8 compact, none has the whole runtime.
Examples, 35 pages with a script: 15 direct, 17 compact, 3 whole. Script of the
median page: docs 102 KB (151 with the whole runtime), examples 61 KB (120).

Medians of 9 loads with the processor slowed four times, on a shared machine.
Script time is the profiler's: `ScriptDuration` leaves out what runs in the
callbacks of modules. The three numbers are for the whole runtime, compact for
all pages, and what the page has now:

| Page | Script, KB gzip | Script time, ms | Heap, MB |
| --- | ---: | ---: | ---: |
| Docs, installation (direct) | 48.8, 36.9, 33.6 | 584, 377, 359 | 3.84, 3.36, 2.74 |
| Docs, runtime API (direct) | 49.5, 37.7, 34.4 | 612, 469, 384 | 4.07, 4.32, 3.74 |
| Docs, home (direct) | 63.3, 51.5, 30.8 | 478, 338, 194 | 2.88, 2.52, 1.90 |
| Docs, tasks demo (compact) | 57.5, 43.6, 43.8 | 280, 259, 207 | 2.40, 2.13, 2.14 |
| Example, keyed lists (direct) | 42.6, 14.5, 10.2 | 199, 169, 121 | 1.93, 1.64, 1.48 |
| Example, effects (direct) | 41.5, 13.4, 8.9 | 116, 78, 51 | 1.45, 1.28, 1.20 |
| Example, events (compact) | 42.2, 14.1, 14.1 | 118, 103, 121 | 1.62, 1.45, 1.45 |
| One counter | 11.0, 4.1, 1.0 | | |

Icons per page and the search client on demand came after that table. Script,
KB gzip, before and after: home 30.9, 26.1; installation 40.1, 36.0; runtime API
40.9, 36.8. These include `docs-reader.js`, which the table leaves out.

The two compact pages have the same scripts in both of the last columns, so
their differences show how far the times can be trusted: about 20 %.

- Every button, field and tab of 91 pages was clicked on all three: about
  2,700 comparisons of the whole document, equal but for clocks, random data,
  generated ids and the address in error messages. One differed: after
  closing a controlled dialog, the whole runtime left the page inert. The
  inputs of a CSS scope had `checked`, which a new render set again; they have
  `defaultChecked` now.
- A script can change the document before the page is live. The root of a
  direct page says how many elements it has; when that is not so, `repair.js`
  is loaded, sets aside what is not from the server and puts it back after.
  The docs' own reader did that on each page, for 80 ms, and now waits for the
  page's module.

Not done: as direct code, markup with state in code that runs again (early
returns around state, render props), reads of `window` or `Date` while
rendering, stored signals, text in a `<textarea>` and pages rendered per
request. On the compact runtime, class components and error boundaries.

## The script of CSS scopes, 1 January 2027

Every page with a scope that has a widget role, but for lone tab lists, had
all of `cssaria.js` inline: 12.6 KB (4.2 compressed). `scope_script.rs` now
cuts the parts (`//#if modal menu`) that neither the page's markup nor its
scripts can use, and minifies the rest: 5.0 KB (2.1) for an accordion, 6.4
(2.6) for a dialog or a menu. A page that is rendered for a request, streams
or has islands gets all of it. When the router goes to a page whose script
has more parts, that one takes the place of the last.

Open: an option with the value `x` has the id of the closed state (`-r-x`),
so its panel cannot open. The old script did the same.

## Regressions of 0.7.0-beta.1 against 0.6.0, 31 December 2026

The six small apps of `kratejs/index-benchmarks` (`a7f043a`), built with
0.6.0, 0.7.0-beta.1 and this branch, gave the published 0.6.0 and beta
transfer sizes (53.65 and 46.14 KiB). On a shared Linux machine under load
the beta also showed the published regressions. They had two causes.

- Interactions: a keyed row had two comments around it and each dynamic
  text two more. The inventory grid replaces 100 rows of three texts, and
  `disposeNode` alone took 6.4 ms of its clicks. Rows of one element and
  regions of a text have no markers now.
- First requests of a Node process: `resolveTree` made a promise for each
  node, the request and its headers were built twice, finished HTML went
  through a stream and the same head was parsed for each request.

Medians, 8 alternating visits per app (weighted as published) and 25
alternating fresh servers with 10 requests at once:

| | 0.6.0 | beta 1 | branch |
| --- | ---: | ---: | ---: |
| Interaction p95, ms | 18.6 | 19.8 | 17.8 |
| Click handler, mean ms | 3.04 | 3.71 | 2.92 |
| Server response p95, ms | 31.3 | 37.9 | 31.9 |
| Transfer, KiB | 53.65 | 46.14 | 45.98 |
| Deployment, KiB | 131.3 | 116.0 | 105.4 |
| Peak memory, MiB | 456.6 | 458.9 | 458.3 |
| Repeat load, ms | 37.4 | 48.7 | 45.0 |

Cold load, CPU and median memory differed by less than the runs did.
Remaining: memory is nearly all the browser's own. Repeat loads were
slower than 0.6.0 here, by about a display frame, while the published Mac
run had them level. Probably a module script runs after the first frame has
been taken, and a classic one before. A quiet machine has to confirm the
absolute numbers. The benchmark's functional checks passed for all six
apps with three seeds.

A component whose body has no JSX and no hooks, such as one that returns a
template string, was not compiled as a component and did not follow its
props. Such functions stay as they are, since other code may call them, and
run in a region where they are placed as a component
(`review/plain_components`). An anonymous default export and a function
declared inside another one are still not recognised.

## Optional lazy imports and disk cache reuse, 30 December 2026

At `63d9ea111`, a page loaded a helper that caught the failure of
`import('./late')`. The first build succeeded with KR1002. Adding
`late.ts` and rebuilding kept the warning and omitted the new chunk.
The clean build emitted the chunk. A missing target had no input digest.

Disk cache version 7 skips pages with unresolved imports and skips
persisting bundles that watch those importers. Other pages still hit.
The repaired build can be cached again. With the runtime built, run the warm build tests.

```sh
KRATE_REQUIRE_E2E=1 cargo test --locked -p krate-build --test it pipeline::warm::
```

The regression checks the first diagnostic, repaired JavaScript, unchanged
control page, subsequent bundle hit and clean asset bytes. This covers
repeated production builds. An open dev session uses a separate bundle cache.

## Vue and Vite project detection, 30 December 2026

At `63d9ea111`, a minimal Vite application with a Vue dependency returned
`Unknown migration`. Giving that same app the package name `next` selected
the Next.js planner. Detection now looks at dependency keys and Next config.
Vue + Vite receives a read-only source inventory, with separate checks for
the flags that could write files and a real Next dependency as a control.

Run `cargo test --locked -p krate-cli --test it migrate_cli::` and
`cargo test --locked -p krate-tools migrate`. Both passed locally, including
the historical Next.js plan corpus. Counts only cover regular files inside
`src/`. Inline styles, custom source roots and plugin behaviour need review.
No Vue compilation or automatic template conversion is implied.

## Responsive verification and MCP vision, 30 December 2026

At 360px, a 378px header on two routes produced one grouped 18px finding.
A nested scroller passed. The three cases used one Chromium launch, five
navigations including confirmations, and zero screenshots. An overlaid MCP
crop took under 3 KB. After one edit, recheck reported one resolved and one
persistent instance. Removing the target made the case inconclusive. The
stdio session accepted a text-only inspection after cancellation.

Chromium caught an overflow at 408px and passed at 407px and 409px. A
failed image made coverage incomplete. Chromium, Firefox and WebKit
distinguished late overflow from scroll snap. WebKit needed a temporary
libevent runtime. On two static pages the sequential and concurrent case
lists and findings agreed. A page edit selected one route, shared CSS
selected both, and watch mode observed a rebuilt defect.

These are synthetic checks. The local homepage passed 20 Chromium layouts
on the existing build before the docs edit. Independent site calibration
and pinned cold and warm trials remain open. Changed selection relies on
direct page sources and widens on unknown files. It cannot prove transitive
coverage. Use a fresh full build for release checks. No warm result cache
or instrumented TSX span map is used. Clipping and occlusion candidates
remain review-only.

## Next.js migration CLI trial on ten public sites, 29 December 2026

Tested the Linux debug CLI from e3ab73929, reporting v0.6.0, with Node
24.22.2. The first five sources match the page-load benchmark pins. Started
from upstream archives without the benchmark's hand edits. The other five
extend coverage to store, docs, portfolio, landing and mixed-router projects.
Counts below include both page and API routes where planned. The last column
uses matching workspace Krate packages, with no edits to generated TSX.

| Project and commit | Planned | Manual items | Result with local packages |
| --- | ---: | ---: | --- |
| timlrx/tailwind-nextjs-starter-blog b45bef66 | 10 | 11 | KR1006 on contentlayer/generated. Running contentlayer2 produced 13 documents, then Header.tsx:20 rendered an SVG URL as an element. The plan warns about both. |
| vercel/next-learn bb255844, dashboard/final-example | 9 | 6 | Built. Six 503s without AUTH_SECRET. With test auth settings the home page returned 200, four protected pages redirected and login needed a native bcrypt binding. |
| nextjs/saas-starter 6e33e58b | 12 | 3 | Built. Four 503s without POSTGRES_URL and four redirects. With placeholder configuration, three pages returned 200 and pricing needed Stripe. |
| Skolaczk/next-starter a4d25f24 | 3 | 21 | KR7130 in robots.ts without application settings. With placeholders, sitemap.ts failed to resolve @opentelemetry/api through Next. |
| vercel/virtual-event-starter-kit 52db0ef6 | 16 | 16 | Passed six HTTP checks, skipped four dynamic pages. Three broken islands in Chromium. |
| web3templates/nextly-template 97b3fe2b | 1 | 3 | KR8013 on src/components/data.js. The page consumes data containing Heroicons JSX. No matching blocker in the plan. |
| vercel/commerce f7521d57 | 6 | 11 | KR7130 in opengraph-image.tsx. The build evaluator lacks the named readFile export from fs/promises. |
| vercel/nextjs-portfolio-starter 90cfee0f | 6 | 5 | Passed five HTTP checks, skipped one dynamic page. The retained RSS build command fails. |
| shuding/nextra-docs-template 7178f367 | 5 | 2 | Passed five HTTP checks. Counter worked, but all titles were Krate App and the configured theme navigation was absent. |
| shadcn-ui/taxonomy 298a8857 | 21 | 27 | KR1006 on contentlayer/generated. Contentlayer wrote 15 documents and logged an exitCode type error. Verification then failed on an unexpected assert token. |

### Method and controls

- On fresh copies, run `krate migrate . --offline --json`, then explicit
  nextjs plans with --diff and --skip-libs. All ten plans preserved source
  hashes. The library switch made no difference on this sample. Of 89 route
  entries, 14 were marked manual. Apply needed --force on nine copies.
  `migrate backups . --json` retained all route counts. After apply alone,
  `migrate rollback --latest .` restored all ten source file sets and hashes
  outside generated state. Removing /about from Nextra correctly failed
  verification against the saved manifest. Without it, all four remaining
  pages were reported as extra instead of explaining the missing baseline.
- On separate copies, run `krate migrate nextjs . --apply --force --offline
  --install --json`, then `krate migrate verify . --serve-check --json`.
  Offline controls font downloads. Package installation used the network
  with lifecycle scripts disabled. Used pnpm 10.33, Yarn 1.22 or 3.6.1 and
  npm 11.19 according to lockfiles. Corrected an npm wrapper path and Yarn
  environment options on fresh landing and blog copies. All builds ran
  isolated from external networking. No live credentials or services.
- The checkout version table wrote ^0.1.0 on all ten. Dashboard, landing
  and Taxonomy could not install @krate/auth in that range. Seven installed
  but failed with KR1004 against registry runtime 0.1.5. The identical
  CLI passed portfolio and Nextra with public 0.6.0 Krate packages substituted
  for the selected packages. This identifies a checkout versioning problem.
  It does not establish that release-stamped binaries ship the same table.
- For the local control, supply matching workspace packages in node_modules.
  Reuse third-party installs or, where auth blocked installation, install
  third-party dependencies separately with npm --legacy-peer-deps. Run
  `migrate nextjs . --offline --apply --force --verify --serve-check --json`
  and replay standalone verification. Five built and passed route and static
  checks. Three passed HTTP probes. Probe all 16 concrete URLs from those
  three builds using Chromium with local files and external requests blocked.
  No original Next production build comparison, authenticated interaction,
  deployment or pixel parity claim. Earlier setup runs with inaccessible
  dependency mounts were discarded and repeated with the mounts corrected.
  Native modules, third-party versions and missing services limit attribution.

### Original findings in recommended order

1. Test the final package ranges against a registry fixture before release.
   Detect incompatible installed runtimes explicitly. Preserve package
   manager stdout as well as stderr. For dashboard and Taxonomy the CLI
   hid the pnpm no-matching-version message. Check the planned version of
   auth before modifying the app.
2. Back up lockfiles before installation. All seven successful installs
   left changed lockfiles after a successful rollback (four pnpm, three
   Yarn). Restore only if unchanged since install, otherwise report a
   conflict. Explain that node_modules may need a fresh install.
3. Include serveCheck in combined apply JSON. Dashboard and SaaS exited 1
   while the JSON showed buildOk and checkOk true and no HTTP failures.
   Standalone verification exposed them. Separate redirects, untested
   routes, manual items and runtime failures. Support concrete fixtures.
4. Add an opt-in browser check. The conference plan flags getStaticProps,
   but /expo, /jobs and /schedule still passed HTTP 200. Two Chromium
   probes confirmed undefined filter, reduce and map operands respectively.
   A fresh replay waited for data-krate-island-error on each and found
   "This component could not load." Detect that marker and report the
   original data dependency. Avoid failing on arbitrary empty pages.
5. Check project scripts for references to moved paths. The portfolio
   script scripts/gen-rss.js succeeded before migration and failed with
   ENOENT on pages/posts afterwards. Its package build still runs it before
   krate build. Verification skips it. Taxonomy similarly retains its
   content generation step. Report skipped prerequisites without silently
   executing arbitrary project scripts.
6. Replace substring checks in migrate/mod.rs with syntax-aware detection.
   Portfolio pages/posts/pages.md is documentation. Prose and fenced examples
   produced two blockers and a manual route. In the landing layout the
   getLocale diagnostic pointed at next-intl on line 4 instead of the
   next-intl/server import on line 5. Carry spans from the original match.
7. Make --diff show target creation and moves even for identical content.
   git apply --check rejected all ten previews against clean inputs. The
   output compares old source to new target without complete move records.
   Label it review-only or provide a separately tested patch format.

### Follow-up on the migration branch

See the [ten-site reproduction guide](MIGRATION-TRIAL.md) for pinned archives,
commands, unresolved failures and checks for closing each one.

The ten source archives above now have a repeatable control. Run
`node scripts/migrate-sites.mjs /absolute/path/to/krate-rs /path/to/archives`
in an isolated environment. The script expects the directories named in its
project list. It copies them before planning and leaves the originals alone.
It does not download sources, verify upstream revisions, install packages
or execute a project build. Next configuration can execute during planning.

- All ten dry runs preserved file hashes. All ten Git patches applied and
  produced the same file sets and bytes as forced apply outside generated
  state. The saved inventories covered 89 routes. Source rollback passed on
  all ten. Git is now required for patch output only.
- The checkout selected published 0.6.0 Krate packages. All ten installs
  succeeded with lifecycle scripts disabled and previously populated
  dependency caches. Includes six pnpm, three Yarn and one npm lockfile.
  The install journal covers these root lockfiles, including new files and
  failed installs. It does not roll back node_modules or generator outputs.
- Combined apply and verify correctly returned failure with buildOk and
  checkOk true on Dashboard (six 503s, no AUTH_SECRET) and Nextra (five
  successes and an intentional missing URL). JSON includes the HTTP results.
  A browser control caught both an uncaught exception and a failed island,
  and accepted a healthy page. The repeatable control in
  `node --test scripts/migrate-browser.test.mjs` also covers empty pages,
  hydration errors and storage isolation.
- On Portfolio the retained RSS command produced matching output before
  and after migration except for lastBuildDate. The posts index lists both
  articles. Prose no longer creates data export blockers. The next-intl
  server diagnostic on the landing layout now points to line five.
  Nextra produced a document title from the heading and navigation from
  local metadata entries. Portfolio and Nextra each passed five Chromium
  checks. The browser check tests initial loads in fresh contexts with
  external HTTP requests blocked. It does not prove theme or interaction parity.
- Dashboard and SaaS built with the published runtime using buffered
  rendering where the streaming API is unavailable. SaaS still needs
  POSTGRES_URL and payment credentials. Landing validates project settings
  in robots.ts. No real credentials or external services were used.
- Nextly passed its Chromium check with JSX in application .js files, a
  client boundary around the component composition and Preact's store hook
  as fallback for older runtime extras.
- Blog now builds after content generation. The compiler follows local
  client wrappers, package boundaries and imported component maps. Two
  generated posts loaded in Chromium with visible content and islands.
  Canonical URLs returned 53 HTTP 200s and three 404s on draft and
  pagination paths. All four dynamic patterns had examples.
  Taxonomy cleared KR8013 on the icon registry and now stops at the app's
  environment validator. Plans and verification list missing key names,
  categories and source locations. No configured auth flow was tested.
- Commerce generated a 1200 by 630 image with the SVG logo and a test
  SITE_NAME through the Node evaluator. Both storefront probes returned
  503 on unresolved next/cache imports. The plan retains those dependencies
  and reports unsupported cache functions for manual porting.
- The archive control passed again after adding Next plugin cleanup. The
  196-plan compatibility corpus, CLI and MCP migration tests, 41 island
  and tier integration tests, SVG pixel tests and browser controls passed.
  Comparing Portfolio with its production Next build at three widths
  detected text and screenshot differences on all five tested routes.
  The tag pattern still needs an example. This test establishes detection,
  with no claim of theme parity.
- Conference initially returned HTTP 200 on six pages even when the islands
  failed. With data loaders translated and the store hook preserved, all six
  passed Chromium, including /expo, /jobs and /schedule. Four dynamic patterns
  remained unprobed. The verifier also reported 52 non-blocking warnings.
- In the install cohort, rollback restored package.json and the original
  lockfile bytes or absence on all ten projects. Generated folders were set
  aside for the comparison. The build and browser results above are from
  successive fixes on the branch. They are separate from the archive control.
## Web homepage and non-docs layouts, 29 December 2026

The homepage links a keyboard configurator to a packing desk using Krate
signals. The desk is a browser demonstration. Orders last until reload and
the downloaded slip uses the selected order. The comparison reads the
published counter benchmark. The compiler examples and full tables remain
available under the expandable summary.

Chromium checked the finish change, price, slip contents, packed and reopened
orders, empty queue, and the original demo suite. The marketing pages fit
widths from 320 to 1440 CSS pixels. The reader test covered search, mobile
docs and the expanded SSR chart. These checks do not exercise a native shell
or a real checkout.

A fresh playground build could not resolve the workspace primitives.
Bundling them exposed a Slider guard unsupported by the Go WASM compiler.
The playground now uses the site's pinned runtime and components. The
smoke test built every example with and without minification, including
the static Markdown example, and passed 20 rebuilds. Check these examples
again when updating either package.

## Unified search and commands, 29 December 2026

The production and development builds use one eligibility check for Pagefind
and JSON. Standalone pages opt in. Docs retain their plugin settings. The
server resolves policies per request. Applications still enforce record and
destination access and signal changes made outside the Krate auth client.

Two Rust search tests and nine client/server tests passed. Chromium, Firefox
and WebKit found a late heading and exercised the palette, session changes,
IME and focus return. Chromium also checked removal of the previous fragment
on revocation and no index with search disabled. A dev write changed the JSON
title and a file replacement with private content emptied the index. A local
serve check returned no guest matches and the authorised invoice. A separate
/site/ docs fixture excluded protected and draft pages. Assistive technology
and production network behaviour remain unmeasured.

Run `node packages/search/browser.mjs target/debug/krate-rs` after building.
One three-page debug build took 11.5 s on a busy Linux host. Chromium loaded
76,297 external script bytes initially, including the runtime. No index
requests preceded intent. The first query used 150,463 raw Pagefind bytes.
These are fixture file sizes before transport compression.

`pnpm exec tsx packages/search/benchmark.ts` used 1,000 synthetic rows
(95,694 JSON bytes, 8,355 gzip) and 70 in-memory queries per condition.
Krate found 7 of 7 expected titles in the top three. The substring control
found 2. Cold p50/p95 in ms were 8.14/19.41 for Krate and 1.54/31.89 for
the control. Warm values were 0.30/0.63 and 0.35/1.42 respectively. Preparing
tokens adds cold work. This small corpus cannot establish production latency
or justify replacing Pagefind.

The primitives base fixed OTP initial value and dismissable layer adoption.
The Chromium smoke probes verified hydration and the expanded Go rename
fixture compared 244 files and 264 sites without lowering the threshold.

## Native CI after branch consolidation Â· 28 December 2026

The QA branch rehearsals depended on pinned, temporary artifacts. Their workflows,
unpacker and disposable signing harness remain in Git at `20d1c01b6`. Rust CI
covers styling, input and renderer regressions. The Windows GPUI preview runs on
relevant dev pushes and by manual dispatch. Release signing checks still run
through `scripts/rust-native-smoke.mjs`. For local package comparisons use
`node scripts/native-package-audit.mjs <transfer-dir> <evidence-dir> <version>`.
The [Intel Mac runner](scripts/intel-mac/README.md) remains available.
[Desktop reports](TESTING.md) label their source and separate display timing
from app frame timing. CI tests filtering, blocked states and issue routing.

## First paint of a migrated Pages Router site Â· 27 December 2026

The conference site of the page-load comparison (virtual-event-starter-kit)
painted at 2.25 s on Krate 0.6.0 and at 0.66 s on Next.js. Its `/` had an
empty body: the providers of `_app` are an island whose `children` had no
build-time value. The page behind it was lost to four more causes: a CSS
module in an island, islands the HTML and the browser disagreed on, the
generated `next/router` helper, and `krateCurrentRoute()` keeping the first
page's route. Harness, Lighthouse mobile profile, medians, other hosts
blocked, on a busy machine (load 25 to 35). Each group of rows is a run of
its own, with the sites taking turns:

| `/` | Runs | First paint | Main content | HTML |
| --- | --- | --- | --- | --- |
| Next.js 14.2.35 | 5 | 756 ms | 2,936 ms | 4.2 KB |
| 0.7.0-alpha.8 | 5 | 2,644 ms | 2,644 ms | 1.1 KB |
| Next.js 14.2.35 | 9 | 916 ms | 3,316 ms | 4.2 KB |
| this change | 9 | 976 ms | 2,796 ms | 4.0 KB |
| this change, one stylesheet | 9 | 892 ms | 2,656 ms | 4.1 KB |

Two more runs of this change against Next.js gave a first paint of 1,004 against
800 ms (9 loads) and 1,060 against 696 ms (5 loads). The main content is the
heading on both sites, which fades in once.

Covered by `island_ssr.rs`, `island_browser.rs` (hydration in place, nothing
leaves the document, state across a navigation), `runtime_apis.rs`,
`class_helpers.rs` and `navigation-prerender.test.ts`. Remaining: real React wrappers in layouts
still render the page in the browser only, and a Krate context around a
Preact island does not reach it at build time. The page links nine
stylesheets (Next.js: two), more than the six connections a browser opens
to a host: the last row is the same build with them joined by hand.

## Intel Mac follow-up Â· 28 December 2026

A private source build of `6436a0ec4` used the current desktop benchmarks.
The smoke test now includes a no-burst control and reports each missed
deadline relative to the synchronous allocation interval. The control
missed 8 of 660 deadlines. The 64 MiB run missed 46 of 660, with 45
before the burst, one during it and none afterward. Both windows stayed
visible and foregrounded. The zero-skip check still fails. Profile ordinary
scrolling separately from allocation stalls. Short runs cannot establish
a performance change or replace the full stability test.

All six exact Chromium fixtures passed and the negative control failed
as expected. The mismatch counts on all 498 tile samples were unchanged
from the earlier run. A disabled-script capture now distinguishes existing
local script preloads blocked by Chromium from failed resource requests.
The browser test retains missing scripts and stylesheets as failures.
Threshold checks also inspect browser failures on cached comparisons.
Direct key posting to the release binary remains blocked by macOS.

## Physical Intel smoke run Â· 28 December 2026

The physical 60 Hz Intel iMac ran candidate `089f782e4` against alpha
`c0298889a`. Short samples measured 18.0 ms frame and 44.3 ms input p95.
These samples do not establish the full paired limits. All six strict
Chromium comparisons passed. Of 249 CSS cases, 114 matched exactly at
1Ã— and 115 at 2Ã—. Two repeat 64 MiB bursts each missed one scroll slot,
compared with zero for the idle control. All 12 Chromium and in-process
AppKit keyboard scenarios passed. macOS blocked direct event delivery to
the release shell. See [the runner](scripts/intel-mac/README.md) for the
full protocol. A later full run on this older candidate completed 60
reopens and 1,200 view switches over two hours. The scroll check failed.

## Wrapped link hit testing Â· 28 December 2026

The last collapsed space in a wrapped link extended its hit area past the
painted text. Keep the cluster for caret layout and exclude it from link
hits for normal and pre-line text. The new test failed at 1Ã— before the
fix and checks both scales and preserved spaces. All 387 krate-doc
integration tests passed on macOS. Mixed-direction text and other inline
edge cases still need separate comparison.

## Intel Mac display cadence Â· 27 December 2026

The dry candidate measured 65.162 ms at frame p95 in the Intel
[comparison](https://github.com/kratejs/krate/actions/runs/52144176599),
above the 33 ms limit. The [follow-up](https://github.com/kratejs/krate/actions/runs/52148262395)
measured a nominal 31 fps maximum with 152 windowless AppKit callbacks
in five seconds. Their p95 interval was 38.764 ms. An experimental
display-link and tile policy failed to improve the alternating trials
consistently. It stays on the experiment branch. The workflow now
captures the independent AppKit timing after each Mac comparison.
A 60 Hz physical Intel Mac should repeat the original workload before
any performance approval. The proposed limit is unchanged.

## Desktop capture clocks Â· 27 December 2026

The [Apple silicon comparison](https://github.com/kratejs/krate/actions/runs/52144176599)
contained 28 alpha and 29 candidate dispatch timestamps at or before the
preceding recorded handoff. The native script epoch is anchored at startup
while the renderer records wall time at each submission. Reject overlaps
including reset actions and bursts during collection. The driver never
clamps or drops a slow sample. A separate [macOS 15 run](https://github.com/kratejs/krate/actions/runs/52148246173)
had no overlap. The test reproduces the out-of-order input and the
zero-length interval. A fresh [macOS 26 run](https://github.com/kratejs/krate/actions/runs/52154327699)
on the same release artifacts passed the stricter clock checks with
19.680 ms input and 23.912 ms frame p95. Ten updates missed their slots.

## Windows native desktop follow-up · 28 December 2026

Local agent work on `781b236d6` added WebView benchmark support, backend
checks for GPUI reliability runs and target-specific native user agents.
Opaque windows skip redundant DWM blur calls. The platform GUI harness
accepts Cargo capture and thread flags. The Windows note comparison now
requires two matching captures and saves a CPU/GPUI difference image.
At 100%, 125%, 150% and 200% zoom the Chromium gates allow 5.5%, 9.5%,
8.5% and 3.5% of pixels respectively above 32 in any channel. The
corresponding mean error limits are 7.5, 12.5, 12 and 5.5 per channel.
GPUI may exceed CPU by at most 0.5 percentage points.

Local checks passed 13 reliability tests, 29 benchmark tests and 8 Node
tests. The Windows platform page scenario passed with both
`--test-threads=1` and `--nocapture`. A live WebView2 round completed
after handling delayed browser profile unlocks on Windows.

The original 520 x 320 note captures had 8,670 different pixels at 100%
zoom. None differed by more than 32 in any channel. Capturing consecutive
matching frames with the same binaries left 8 differences in the bottom
right 4 x 4 pixels. The other zooms still matched exactly. This implicates
desktop capture timing but does not establish a GPU raster defect. Original
Chromium comparisons peaked at 7.28% above 32 and 9.08 channel mean error.

In the qualification logs the two DWM errors occurred during opaque
title-bar changes. Original click medians were 0.919 ms (CPU) and 1.569 ms
(GPUI), with 0.088 and 0.554 ms spent presenting. Dialog medians were
1.153 and 2.635 ms, including 0.205 and 1.515 ms presenting. A local
diagnostic run of the original binaries under build load found 15/455 CPU
and 19/445 GPUI intervals above 33 ms. Median summed phases on those
ending frames were 1.55 and 3.41 ms. Do not attribute the whole delay to
raster or upload. Use the display wait trace to investigate pacing.

An optimized build and 52 krate-soft unit tests passed. With
`KRATE_NATIVE_GUI=1`, the focused `title-bar` test on CPU and GPUI
switched title bars and toggled blur without either DWM warning. This
checks the calls, not per-pixel transparency on other hardware.

Eight alternating launches of one work fixture (old/new/new/old, twice)
reduced the median GPUI working set after six seconds from 92.38 to
88.51 MiB. The candidate frees idle CPU pixels, packing scratch, scene
and atlas entries. The first two-round run was noisier (99.30 and
88.42 MiB). Its GPUI click and dialog medians were 1.364 and 2.503 ms.
The input trace uploaded a median 2 of 20 tiles. Scroll still uploaded
all 20, with median packing and upload 1.436 ms and draw 0.260 ms.
Traces are diagnostic and the runs overlapped other builds. The two
untraced rounds still had 34/892 GPUI and 33/902 CPU intervals over
33 ms. This is an open pacing issue, with no demonstrated reduction.
In separate instrumented scroll runs, 16/456 GPUI and 20/442 CPU
intervals exceeded 33 ms. Neither logged a DwmFlush call over 16 ms.
The maximum GPUI submission was 7.34 ms. The gap remains unattributed.

The final optimized shell on Intel UHD Graphics passed the note
save/reopen, accessibility and Chromium checks. CPU and GPUI had zero
different pixels at all four zooms with the compositor flush and stable
capture check. Both reported Windows NT 10.0, Win64 and x64. A one-cycle
GPUI reliability smoke and final reopen passed. This is not a two-hour
qualification. The CLI and stripped control were from the original
qualification at the same commit. Local edits were in the tested shell,
SDK checkout and harnesses.

## Native desktop two-hour runs Â· 27 December 2026

The [Windows](https://github.com/kratejs/krate/actions/runs/52145180313),
[Apple silicon and Intel Mac](https://github.com/kratejs/krate/actions/runs/52144354383)
and [Linux X11](https://github.com/kratejs/krate/actions/runs/52139916114)
release runs completed 237 edits, 237 verified reopens, 4,740 view changes
and 2,370 idle observations. All four preserved the saved bytes, exited
cleanly and left no observed descendants. Each job ran for at least
7,200 seconds. Windows and both Macs passed the proposed memory checks.
RSS still rose within all 59 sessions on each Mac. The median first-to-last
increase was 1.78 MiB on Apple silicon and 2.94 MiB on Intel. On both,
the third quarter remained within the baseline margin. Investigate both
Mac trends when repeating the test with the Linux fixes below.

## Native cleanup after a route change Â· 27 December 2026

The [Linux desktop loop](https://github.com/kratejs/krate/actions/runs/52139916114)
preserved 60 saves. At the first and tenth idle positions, the medians
across 60 launches were 47,722,496 and 49,747,968 bytes. All 60 launches
showed rising RSS. The median paired increase was 1.94 MiB. The
within-launch check failed, while memory across restarts passed.
This interval alone cannot establish an unbounded leak.

A [weak reference check](https://github.com/kratejs/krate/actions/runs/52155356579)
in a single process found 12 previous editor elements still reachable
after step 13 and none at step 14. With 40 additional redraws at steps
4, 12 and 20, the old elements and synthetic cycles cleared after each
of those idle periods. A route can replace a tree well before 30 pictures.

A same-document path change now arms the existing three-second idle watch.
Initial loads and changes to the query or fragment alone do not arm it.
A headless test observed a removed element clear after idle at the same
picture count and sampled color. If any page is busy, the watch retries
at idle. The regression holds a page as a dialog would and verifies that
cleanup no longer runs just as the script resumes. Evicting offscreen
tiles can add work during later navigation.

The embedded script engine kept its 24 MiB loading threshold after
initial collection. Its first idle pass now restores the threshold to
the greater of 3 MiB and 1.5 times the remaining heap. One heap scan
per document accounts for that size. The regression test loads twice
and verifies that later collections respect the engine's own adjustment.
A separate engine created by a late debugging query in a compiled page
can still wait for another idle trigger.

The [longer Linux controls](https://github.com/kratejs/krate/actions/runs/52155244692)
compared five sessions of 108 idle periods on one runner. RSS rose
3.45 MiB while navigating, 0.07 MiB without navigation and 2.92 MiB
when replacing history entries. In a [separate comparison](https://github.com/kratejs/krate/actions/runs/52155855626)
both shells shared one runner, CLI and SDK. The difference between
median RSS over the first and last ten of 60 samples fell from 1.506
to 0.447 MiB. In the 24-step diagnostic the follow-up released the old
elements and synthetic cycles after every idle period. The dry build
finished with ten of each still reachable. These short controls do
not replace the two-hour check on a new release build.

A [repeat across eight Linux launches](https://github.com/kratejs/krate/actions/runs/52157253777)
per shell used all ten pairs per launch and the original 12-second idle
periods. Median paired growth fell from 1.71 to 0.13 MiB. The new build
started higher at 47.04 versus 45.69 MiB and ended slightly lower at
47.16 versus 47.44 MiB. Only the original triggered the within-launch
growth flag. The follow-up includes the busy-page guard.

On a local Apple silicon Mac, both shells at 77393a95d and 81f8a1508
scrolled 10,000 rows after four seconds idle with no skipped updates
in two runs each. With a 64 MiB allocation burst the dry shell missed
11â€“12 updates. The follow-up missed zero and its longest handoff gap
was 23.902 ms. After seven seconds at rest, the follow-up still held
75â€“78 MiB above pre-scroll RSS versus 64â€“66 MiB for the dry shell.
At 128 MiB, both builds missed 12 updates in a further run each. The
tracked cycle disappeared at 52 MiB allocated on the original and
86 MiB on the follow-up. Their longest gaps were 217.627 and 229.213 ms.
The final tracked buffer cleared in both builds. This test predates
the busy-page guard and does not qualify a release.

## Native sustained scroll and idle cleanup Â· 27 December 2026

At 84a921d59 a ten-second deadline could still interrupt a continuous
scroll. An actively drawing window with its normal idle watcher armed
now leaves cleanup to that watcher at the deadline. Quiet windows and
windows without a watcher still collect. The tests in `native.rs` check
both watch states before, at and after the deadline.

In five visible 11-second runs per build on macOS arm64, the 10,000-row
CPU list went from 12 or 13 skipped updates to zero at 60 Hz. The largest
handoff intervals went from 227â€“248 ms to 17â€“20 ms. The windows remained
unobscured at the checks. Activation changed in several runs, including
all three continuously monitored baseline runs. In each patched run an
unreachable cycle survived scrolling and cleared within seven seconds
of idle. Median idle RSS was 503.77 MiB after vs 494.20 MiB before. The
respective pre-scroll medians were 512.02 and 499.66 MiB.

Under a separate 64 MiB allocation burst both engines still collected
during motion. The patched trial paused for 210 ms and retained 54.64
MiB above its pre-scroll RSS after idle. The normal allocation trigger
remains synchronous. No OS pressure event or other platform was tested.
An always-moving window may retain its caches longer.

Releasing a keep-alive window and restoring it reuses the view ID.
At af484359b the first document in each page also received the same
number, so a delayed cleanup could match the restored document. Each
load now gets a distinct document ID. The deterministic regression in
`page.rs` reproduced the collision and now passes with and without
scripts. The existing release-and-restore test also passed. The new
test checks document identity without waiting for a timer.

## Native initial cleanup during scroll Â· 27 December 2026

On macOS arm64 the 10,000-row CPU list paused about two seconds after
document arrival. Main-thread samples showed QuickJS collection in the
initial trim callback. That callback now waits for 200 ms without a window
draw, with a cap at document age ten seconds. A replacement document gets
its own timer. Tests in `native.rs` check the wait and its upper bound.

Two visible five-second runs per build on the same Mac, in A/B then B/A
order at 60 Hz and 4,000 CSS px/s, went from 11 skipped updates each to
zero each. The largest gaps between CPU handoffs were 221.858 and 209.384
ms before, 20.619 and 20.727 ms after. A patched run with matching debug
stripping also skipped zero. Sampling caught the collection after the
scroll stopped. Continuous drawing still reached a 220.383 ms gap near
the cap in an eleven-second control. Allocation retention and effects on
other platforms remain unmeasured. These are local follow-up results on
77393a95d, separate from the frozen candidate.

## Native desktop release rehearsal Â· 27 December 2026

Release workflow [52136137593](https://github.com/kratejs/krate/actions/runs/52136137593)
uses the manual dry-run version `0.0.0-dry.2026122703`. Its product source
matches `77393a95d`. Its harness also includes the streaming and browser
shutdown tests and the dispatch workflow. The comparison build uses
`c0298889a`. Keep the measured packages distinct from subsequent changes.

- [Pilot Note](scripts/native-pilot-health.md) now confirms after hydration,
  the saved value, a successful host acknowledgment and a pending status.
  The wire probe counts calls. The native window checks a receipt for the
  current version after `markHealthy` resolves. The local Apple silicon
  probes passed with four rollback paths, a normal start, a successful
  upgrade and reload, and an interrupted transfer resumed from byte 131072.
  The key and local feed were disposable. These checks establish no
  distribution signature or notarization.
- [Keyboard Note](scripts/native-keyboard-note.mjs) exercises an editor,
  validation error, modal and grid at 100% and 150%. A 3 CSS px outline at
  1.5Ã— snaps to four physical pixels. The initial X11 comparison kept the
  reference at 3 CSS px. Applying the effective zoom to the Chromium root
  reproduced 2.66667 CSS px. All 12 cases passed on the
  [repeat](https://github.com/kratejs/krate/actions/runs/52140535705).
  [Orca 46 on X11](https://github.com/kratejs/krate/actions/runs/52140575069)
  emitted the 58 expected speech strings at both zoom levels combined.
  A single letter may be key echo. Physical keyboards and human review with
  Narrator, VoiceOver and Orca remain open.
- The [paired driver](crates/krate-native-shell/tools/bench/README.md)
  alternates 30 launches on fresh profiles for each build with OS caches
  retained. It times 1,000 in-process inputs per build through renderer
  handoff and schedules 300 scroll updates. On
  [hosted Linux x64](https://github.com/kratejs/krate/actions/runs/52139925554)
  the candidate p95 input and frame times were 15.475 and 17.298 ms.
  On the local Mac, a normal run passed and the repeat missed both limits.
  In a controlled test using one candidate process, p95 was 8.646 ms
  visible, 248.765 ms completely covered and 10.041 ms visible again.
  Hidden windows use a 250 ms cadence. The paired experiment with a
  window-enabled fixture held above other windows during input and scroll
  measured 9.039 ms and 17.610 ms, with one 202.698 ms gap. These numbers
  exclude hardware delivery, compositing and display scan-out.
- The [two-hour desktop loop](scripts/native-reliability.md) preserves
  each note revision across launches and checks process lifetimes and
  idle resident memory. A short rehearsal cannot qualify a desktop.

## Native text wrapping Â· 27 December 2026

At 120 CSS px, four repetitions of `à¸ à¸²à¸©à¸²à¹„à¸—à¸¢` without spaces overflowed a
single line. Enabling the Parley segmentation dictionaries through Blitz
restored the four lines seen in Chromium. The regression in
`sprint_wrap_table.rs` checks word boundaries, missing glyphs and an
unwrapped control on macOS at 1Ã— and 2Ã—.

On Apple silicon with macOS 27.2.1 and Chromium 161.0.8219.4, two strings,
three font lists and ten widths per language gave the same totals at
each scale. Exact Thai line breaks rose from 2 to 58 of 60. The two
remaining differences used system-ui. Chinese stayed at 39 of 60 and
Japanese at 60 of 60. The native Chinese face was STHeiti SC while
Chromium used PingFang SC. The debug krate-doc binary grew by 3.8 MiB.

Changing only `white-space` from normal to nowrap left the old line
breaks in the window even when the computed style reported nowrap.
Blitz now rebuilds the collected text when the wrap mode changes.
The Inter fixture in `sprint_wrap_table.rs` went from 96 px to 32 px
and back at a fixed width of 120 px. In two fresh Mac app processes,
all six paragraphs collapsed to one line and recovered their original
heights. Of 24 height readings, 22 matched Chromium, up from 16.
The same Chinese paragraph accounted for both remaining differences.

A separate local macOS follow-up to `77393a95d` tried the installed
`.ThonburiUI` after the author's font list when it starts with
`system-ui` or `BlinkMacSystemFont`. The 20 px Thai phrase measured
81 CSS px with the UI face in Chromium and 79.765625 px with Thonburi.
Three repetitions crossed the 240 px limit only with the UI face.
The regression in `sprint_wrap_table.rs` covers both orders of the
named and generic families. At each simulated scale, exact Thai line
breaks rose from 58 to 60 of 60 and matching PostScript names from
40 to 60. A separate 540-case comparison including mixed scripts
rose from 439 to 457 exact line matches with no lost matches or missing
glyph IDs. Some Latin and Thai joins still break differently.

Chinese stayed at 39 of 60 and Japanese at 60 of 60. On this Mac,
Fontique excludes PingFang SC because its outlines use `hvgl`.
The renderer still uses Heiti SC. The same six Han characters at 20 px
measured 122.28125 CSS px in Chromium with PingFang SC and 120 px with
Heiti SC. In a separate paint sample the Thai system-ui row at 2Ã—
went from 10,498 unequal pixels to 165. Both named Thai controls and
the Chinese row retained their previous native pixels. All 397 document
tests and 17 renderer library tests without scripts passed locally.

## Native renderer follow-up Â· 26 December 2026

These local checks follow the alpha candidate on Apple silicon, macOS
27.2.1, with Chromium 161.0.8219.4. Keep their results separate from
the hosted checks on the earlier revision.

- Mixed-font case 2389 now breaks at the same word as Chromium at 253,
  254 and 255 CSS px. All 1,200 pretty, 1,200 balanced and 420 padded
  samples agreed. Link hits rose from 124 to 154 of 156 at both 1Ã— and
  2Ã— after accounting for the next fragment at a standalone space. The
  two remaining queries start at x = âˆ’0.1, outside the native viewport.
  At each scale 3,949 of 52,224 additional probes changed to agree with
  Chromium. No earlier match was lost in these samples.
- All 72 header rectangles and inner widths matched. The same set now
  has 72 matching body layouts, up from 18. All 648 cell hits agreed.
  The document tests in `sprint_wrap_table.rs` cover the reduced cases.
- On the 96 vertical samples the eight missing break fragments now
  agree, bringing the geometry count to 270 of 270 within one CSS px.
  The mixed Japanese and Latin probe agreed on 192 caret clicks and
  24 selection drags. It does not cover every writing system.
- Perspective kept 112 of 112 rectangles within 0.02 CSS px. Hidden
  back faces no longer receive clicks. Oversized surfaces use a smaller
  raster. Six of 182 clicks still differ when a plane crosses the eye.
- `tools/boxdiff/run.mjs --scale 2` sets both engines to two device
  pixels per CSS px. The 1Ã— grid retained 490 of 540 exact variable
  font tiles. Rounding ascent, descent and leading on the CSS grid
  raised 2Ã— matches from 194 to 486, retaining every prior match. All
  288 coverage samples agreed at both scales. The remaining variable
  font differences are in the system UI face.
- The 47 gradient tiles and 144 ramps stayed within one channel level
  at 1Ã—. At 2Ã—, two pixels differed by 255 on a repeating conic edge
  and nine by two on a transparent radial overlay. Phone transitions
  gradient interiors differed by at most one level at 0, 1, 127, 384
  and 700 CSS px of scroll in both schemes. Each engine preserved its
  own pattern at matching document coordinates.
- Conic centres now resolve lengths and percentages in CSS pixels.
  The `chromium_css` test compares lengths, percentages and mixed
  `calc()` positions at 1Ã—, 1.5Ã— and 2Ã—. On 144 additional conic tiles
  at 2Ã—, pixels differing from Chromium by more than one channel level
  fell from 4,816,470 to 12,319. Both original gradient grids stayed
  byte-identical, including the two open 2Ã— differences above.
- QuickJS and compiled editing each matched 247 of 252 unchanged
  recordings with Mac shortcuts. Measuring the interval from the last
  delivered press fixed duplicate selection during slow target lookup.
  With eight workers and injected delays, QuickJS duplicates fell from
  48 of 64 trials to zero. The compiled run had none in 32 trials.
  The two editor drops, link drag, Tab traversal and raw undo keys
  remain different. Run `node --test crates/krate-script/tools/scriptdiff/editing/press.test.mjs`
  to check the driver independently.
- Compiled scripts preserve function text for a direct `toString` read
  on a function expression or a name with one known function. The theme
  provider produced the same startup script as QuickJS in two local
  replays. The loader still reports that a script created at runtime
  runs on the script engine. The `loads.js` fixture checks the original
  text, a method override and the native spelling of a built-in.
- On the Mac, `KRATE_EXAMPLE_CHROMIUM=1 KRATE_SMOKE_SHOTS=<dir> node scripts/native-example-input.mjs`
  checked 41 hydrated states in Tasks, Files and Views. All nine Tasks
  snapshots also matched Chromium. The installed note checked ten states
  across save, restart and the default webview on the local alpha package.
  The checks rejected a missing focus transition, console error, empty
  host reply and missing saved note. The file drop uses an app-private
  pasteboard. A manual Finder drop is still outstanding.
- The desktop CPU benchmark now records process memory, first content,
  scroll frames and the time from synthetic DOM input to a presented
  frame. The packaged arm64 alpha completed 50 individual events and a
  separate burst of 200. These timings exclude OS input delivery.
- A Recharts page computed 16 px text and painted it like a 12 px
  control. Inline SVGs now preserve the page's font size. All seven
  labels match the explicit 16 px control. The 450 Ã— 280 chart differs
  from Chromium at 812 pixels, down from 859. The 27 December follow-up
  projects the seven shaped text boxes into viewport coordinates on
  both engines. Five of 28 rounded fields still differ by a pixel. The
  largest raw error was under 0.282 CSS px. Six document tests cover
  scaling, transforms, ambiguous labels and recovery after a failed
  SVG parse. A failed parse no longer exposes stale text measurements.
  Local getBBox origins and getComputedTextLength are still missing.
- On a programmatically focused element outside the Tab order, Tab
  and Shift-Tab now start from its place in the flat tree. All seven
  focused Sonner checks agree with Chromium on QuickJS. The compiled
  runtime had swapped the Shift and Alt flags in keyboard, click and
  wheel events. With that corrected, all seven Sonner cases agree in
  both modes, including five Alt+T paths. Shift+T stays inactive.
  The historical 48-page roster remains unavailable. Keep these probes
  separate.
- Moving a row with appendChild or insertBefore now clears focus and
  resets its scroll offset in both compiled hosts. The DOM comparison
  covers moving an ancestor, self-insertion, overflow with and without
  focus, and invalid anchors. Both native modes deliver blur and
  focusout through the old parent before an ordinary move, while
  moveBefore keeps focus silently. A compiled text field keeps its
  outstanding edit until Tab moves focus and change fires once.
  The six supplemental
  Dnd Kit focus traces matched between modes. Shift+Tab at the document boundary still differs from
  Chromium in both modes.
- Window visibility now reaches both script engines. QuickJS and
  compiled pages each emitted one visibilitychange per transition,
  stayed hidden during a navigation and remained visible on focus loss
  alone in the renderer tests. The original Windows test timed out on
  the first hidden transition.
- The Windows input run on 253473ffe passed 16 checks and failed six.
  A Unicode packet could insert a replacement character before an emoji.
  The keyboard driver now leaves those packets to the UTF-16 decoder
  and recovers missing scan codes from the current layout. The input
  probe targets a focused edit field for both context menus and verifies
  the cursor on the test window's input queue when the desktop gives
  no identifiable shape. The 16842b359 run passed all 22 checks. On
  3bb595766 the suppressed cursor read as an I-beam in all four places.
  The test now waits for the page to confirm mouse coordinates and asks
  the app to reapply its own cursor after attaching the input queues.
  The hosted job requires two clean runs, including injected touch.
- The note, table, error and modal fixtures matched Chromium in 17 focus
  steps on Apple silicon. Each step checks the blue focus indicator and
  inspects the native accessibility adapter. Screen reader testing is
  still open.
- In both packaged launch modes, the log view could neither read nor
  write the note. The ungranted file stayed unchanged and the blocked
  URL received no request. The main view exported and reopened the
  accessible table when printing and Canvas were unavailable.
- Six strict paint and text captures were exact and a one-level pixel
  change was rejected. The final replay matched all 607 prior native PNGs
  after narrowing the inline rounding fix. All boxes stayed within one CSS
  px of Chromium in 572 of 600 site views. There were 4,082,895 unequal
  pixels, including 485,209 over 16. Of 249 CSS tiles, 108 were exact.
  None of these site views were pixel-identical to Chromium.

## Native renderer internal alpha 1 Â· 26 December 2026

The integration combines `rust-native` at `6c403f8fc` with `rust` at
`111616011`. The build evaluator and TypeScript host use Opon. QuickJS
bytecode for pages belongs to the native builder. The system webview remains
the default. This is a preview, with no installer or hardware sign-off.

- The macOS release test missed a rollback once. Its original assertion
  omitted the second boot result, so the cause remains uncertain. On Unix
  a duplicate descriptor could hold the install lock after the guard was
  dropped. The new regression test failed before explicit unlock and
  passed afterward. All 45 updater tests and three release update cases
  passed locally. The release test now records the boot result and saved
  state on failure.
- With a 105-byte HOME and no XDG runtime directory, a second file
  launch on Apple silicon opened another copy. After exhausting the
  normal paths, macOS can use a short socket under an existing private
  temporary directory. Both processes need the same temporary root.
  A process-local file handoff passed twice with short and long homes,
  including denial of an unrelated file. All 150 shell tests passed.
  Finder launches and a signed sandboxed build remain open in #174.
- On the hosted Intel Mac, AppKit reported a minimized window without
  completing the Dock animation within 40 seconds. The CPU backend now
  checks the minimized flag after window commands and occlusion changes.
  The macOS window test requires a hidden event, a redraw while minimized,
  a visible event on restore and keyboard focus. Only the hosted Intel
  runner can warn on a missing Dock completion. Physical qualification
  remains open in #173.
- After the JS packages and debug CLI are built, run
  `node scripts/native-example-input.mjs` on macOS with Go available.
  The test links AppKit input into a separate example. It checks host calls,
  file grants and a denied sibling, pane limits and message delivery. The
  drop uses a private pasteboard and the window's callbacks. A Finder drag
  still needs a human check.
- With an unpublished version and a built platform package, run
  `node scripts/smoke-install.mjs`. It checks the installed compiler, both
  release builds and KR7323 with the native shell hidden. For real input,
  set `KRATE_SMOKE_SHOTS` to an output directory on a Mac with permission
  to post events and capture windows, or run under the isolated X11 display
  in CI. The note fixture lives under `scripts/fixtures/installed-note`.
  Its two launches check UTF-8 storage, the DOM and the effective backend
  with `KRATE_RENDERER_TRACE=1`. The third checks the default webview.
  Startup measures spawn to the first hydrated host response. RSS covers
  the app process one second later. These samples are smoke checks.
- Replaying the frozen comparison below on Apple silicon produced the same
  native PNGs for 600 views and seven CSS grids. All six fresh exact checks
  passed and the one-level red-channel control failed as intended. The
  112 earlier increases above 16 and three strict-only increases were
  reviewed against the frozen pages, starting with desktop search. The
  additional high-difference pixels were within text bounds. Rendering
  owns the page fixtures, 141 non-exact CSS cases and 42 box misses.
  Four missed boxes intersect the viewport, all range inputs on
  `/demos/chart/` (129 CSS px wide against Chromium's 156).

Physical qualification and signing remain open on
[Windows x64](https://github.com/kratejs/krate/issues/172),
[Intel Mac](https://github.com/kratejs/krate/issues/173),
[Apple silicon Mac](https://github.com/kratejs/krate/issues/174) and
[Linux x64 X11](https://github.com/kratejs/krate/issues/175).

## Native styling compared with Chromium Â· 26 December 2026

The same Chromium 161.0.8219.4 screenshots were used to compare the original
`rust-native` revision `d12b1c47b`, the fourth local styling pass and the
current build. These were local tests on Apple silicon. The 150 static pages
from `packages/web/dist` ran at 1280 Ã— 800 and 390 Ã— 844 in both themes with
matched fonts. Chromium had page scripts disabled. A one-pixel scroll kept
the screenshots to the viewport at 1Ã—. Chromium recorded failed requests for
scripts. No other resource failures or missing native files were reported.

| Metric | Original | Previous | Current |
| --- | ---: | ---: | ---: |
| Matching element trees | 596/600 | 600/600 | 600/600 |
| Boxes with four edges within 1 CSS px | 528,084/599,224 | 598,852/598,934 | 598,892/598,934 |
| Views with every compared box within 1 CSS px | 192 | 556 | 572 |
| Pixels with identical RGB | 92.56% | 98.97% | 98.99% |
| Pixels differing by more than 16 on any RGB channel | 4.01% | 0.14% | 0.12% |
| Pixel-identical site views | 0 | 0 | 0 |

The box counts cover each whole page with the exclusions in
`crates/krate-doc/tools/boxdiff/compare.mjs`. Correct HTML parsing on the
Vite migration page changed the denominator. Against the previous pass,
20 views gained matches and none lost any.

Of 405,948,000 pixels, unequal pixels fell from 4,179,445 to 4,082,895.
Differences above 16 fell from 551,608 to 485,209. Compared with the
previous pass, 476 views had fewer unequal pixels and 104 had more. At the
threshold of 16, 418 improved and 112 regressed. The largest increase was
363 pixels on the desktop search guide. All 600 improved at that threshold
relative to the original. The phone transitions demo in light mode still
has more unequal pixels than the original, mostly in the dither pattern.

Of 249 CSS samples, 108 matched exactly. None regressed on either
pixel measure compared with the previous pass. The total above 16 fell
from 16,771 to 10,624. Full-width text conversion still had more
differences above 16 than the original.

Additional comparisons on the same Mac covered the changes in this pass.

- All 288 samples of coloured and translucent Arial text matched exactly.
  Variable fonts matched in 490 of 540 cases, including every Inter and
  JetBrains Mono case. Eleven larger text pages had 4,043 unequal pixels
  out of 37,928,960, down from 12,058.
- All 47 main gradient samples and 144 further tests of angles, colour
  spaces and hints differed by at most one level on any RGB channel.
- In mixed-font paragraphs, 1,200 of 1,200 balanced wraps and 1,199 of
  1,200 pretty wraps agreed. All 420 emergency wrap cases agreed. All 72
  positioned table header rectangles and their inner row widths matched.
- All 96 vertical writing samples improved. 34 were pixel-identical.
  The number of pixels over 16 fell from 146,958 to 20,674. The remaining
  eight box misses were line breaks.
- All 112 flat and perspective transform rectangles matched within 0.02
  CSS pixels. Nine images were identical. Resampling and group boundaries
  still affect the others. Shared 3D depth sorting is unsupported.

The [strict paint check](crates/krate-doc/tools/boxdiff/README.md#strict-paint-check)
matched six paint samples and twelve lines of text at zero tolerance in
both schemes. Rust reported 365 document tests and 84 renderer tests
passing, plus 16 renderer tests without default features. All 109 styling
checks ran. Of the 365, 22 older tests returned early because Linux fonts
were absent. Hydration, live windows, other operating systems and other
device scales require separate verification. See [KNOWN.md](KNOWN.md).

## Native CI follow-up Â· 24 December 2026

PR #168 at `51878d0c3` failed lint with 2,100 diagnostics, also reproducible
on the base. The Linux smoke package linked against glibc 2.43, exceeding
the 2.35 limit. Build it on Ubuntu 22.04 as in the release workflow.
Lint the JavaScript fragments together in their two runtime scopes and
limit exceptions to deliberate test constructs and browser semantics.
Moving the inert setter initially broke the compiler's extraction boundary.
The updated boundary passed 287 targeted Rust tests. All three JavaScript
fixtures retained identical Node output and matched compiled execution.

Restoring the shadowed lodash.clonedeep driver exposed a fourth library
mismatch. Cloning Object(1) returned a primitive because argument conversion
cleared new.target. Number and String now retain the target across conversion.
The added comparison covers plain calls, wrapper clones and subclasses.

## Rust native renderer on macOS Â· 24 December 2026

Apple silicon, macOS 27.2.1, Rust 1.100.1, Node 26.0.0, based on `728f51ddb`.
The default locked workspace test run reported 2,478 passes, 0 failures and
8 ignored. Both ignored native compilation tests also passed separately.
The separate stress test rendered 250,000 Markdown entries into one page,
edited the last entry and confirmed all 250,000 rows after the rebuild.
Seven macOS platform tests passed on real windows. Windows, system-wide
input, the live date picker and the complete CI matrix remain unverified.

- Without the script feature the fallback lacked the CSS event hook.
  `cargo test --locked -p krate-native-renderer --no-default-features --lib`
  passed 16 tests. Run it separately to prevent feature unification.
- The default renderer passed 16 unit and 68 headless integration tests.
  The library fixture now writes one complete record at a time and waits
  for both records. It passed 25 isolated runs. Editing tests use the
  platform command and word modifiers. Option+Left stays on the Mac page.
- A concurrent request for runtime names could publish a private
  `.server.mjs.map` on the second build. The bundler now filters the maps
  identified by Rolldown. All 110 bundler integration tests passed.
- The native cache now removes superseded generated packages under Cargo's
  nested build layout. The test checks that the runtime artifact survives.
- The runtime handles NaN in the integer conversion fast path on ARM and
  truncates fractional digit counts before checking the range of `toFixed`.
  The compiled runtime now handles detached and immutable buffers,
  half-precision views, iterator helpers, keyed promises, async delegation,
  parameter initialization order and proxy receivers. Indexed getters and
  setters can change later elements during a sort. JSON revivers receive
  the original primitive token while the value is unchanged. Borrowed array
  methods read properties as callbacks run. Function.prototype is callable,
  and async functions have their own prototype chain.
- Strict-script test262 on the same 4,817 IDs went from 4,219 to 4,747
  compiled and from 4,665 to 4,786 on QuickJS. The 528 compiled gains
  include three negative syntax tests whose metadata used extra spaces.
  These count only when the parser rejects the source. The retained 70
  IDs were already failing before this follow-up. The compiler now preserves
  side effects in delete expressions and handles grouped typeof references.
  Strict arguments objects have their own brand and restricted callee.
- Converting computed update keys once instead of twice improved three
  Test262 cases but reduced the Node comparison from 500 to 448 matches.
  Reverting that change restored the Node behavior. The three cases remain
  in the expected failures. A new fixture also checks nullish receivers.
- Compiled and QuickJS editing went from 240 to 247 matches in 252 recorded
  Chromium cases with `--mac-shortcuts`, Liberation Sans and US date order.
  Literal input matched 169. The 12 macOS CI cases passed. The original
  recording is unchanged. A concurrent QuickJS run also delivered one
  duplicate select event. A full retry matched the compiled run.
- The editing changes cover date keys, range geometry, rich text commands
  and dragging selected page text into a field. Remaining differences cover
  link hit testing, two editor drops, Tab leaving a field and raw undo keys.
- All three language fixtures matched Node, including 100,000 nested arrays
  and objects. The library drivers reached 34 of 34 from 31. All 500 seeded
  programs matched. Nested destructuring, a limited numeric date formatter
  and references to eval account for the three library fixes.
- The native runtime pack now declares every external source it reads as a
  build dependency. Fresh install jobs had failed to find thin-vec in Cargo's
  registry while a warm workspace build succeeded.
- A concurrent workspace run exposed a missing idle callback in two
  mixed-engine tests and a cache sweep failure.
  The fixture now implements `still`. A second run exposed a regression
  in repeated host text writes. The host keeps its single-child update
  contract and the JavaScript setter replaces DOM children itself.
  The cache now explicitly releases the writer lock when done. The cause
  of the intermittent cache failure was not proven. The cache sweep
  passed 50 repeats and all three mixed-engine tests passed 12 repeats.
- Compiled clipboard reads now respect the app's permission decision. The
  harness grants access only to its in-memory clipboard for editing cases.
  All 26 clipboard scenarios matched with Mac shortcuts. A denied read
  test also passed. The Apple silicon CI job checks 12 scenarios with
  `--check`, which also rejects an empty selection.
- The runtime supports `unescape` on UTF-16 code units. The UUID driver
  now matches Node. On ARM64, long nondecimal numbers in radices other
  than powers of two use fused multiply-add for each digit group. All 500
  seeded programs matched, as did 4,640 additional parseInt conversions.
- The earlier optimized shell-profile native app smoke test passed with and without
  webview support. The shell profile produced 11,576,512 bytes for the
  system shell, 28,470,624 for native with defaults, 27,905,600 without
  webview support and 26,889,472 without either webview or page engine.
  All native variants retained SQLite and TypeScript host support.

## Unstyled UI primitives Â· 28 December 2026

PR 185 exposed two install failures. A root-only pnpm install left
the styled barrel without its workspace links and produced 38 export errors.
Including @krate/components in the filtered install resolved all 38. The
dashboard server bundle imported react-dom through Portal and returned 500
for signed-in customer requests. Portal now uses the Krate runtime and skips
placement outside the browser. The same scaffold passed sign-in, customer
filtering and missing-record checks with krate start and the deployed Node
server on Linux. Other platforms still depend on CI.
The Chromium Toggle check initially read the old state after Space. It now
waits for the touch and keyboard clicks individually. All 69 routes passed.

On the Rust line, shared controls now live in `@krate/primitives`. The
`@krate/components` entry points add theme CSS. A seven-page fixture built
with local packed runtime, primitives and components packages. Its plain
checkbox page emitted 41 bytes of structural CSS and no script. The styled
page retained the checkbox rules and emitted no script. These observations
apply to that fixture only.

The first browser check found a dismissable layer consuming Escape while a
native command dialog was open. After the fix, the regression in
`components_browser.rs` passed through the smoke runner in Chromium, Firefox
and WebKit. The catalogue tests check 30 families and six utilities by root
and subpath. They do not establish Radix API parity, screen reader behaviour
or isolation of theme selectors when both versions share a document.

The follow-up audit found nested Command links, duplicate Toast close
controls in the example, a Toggle announced as a checkbox, no roving toolbar
focus, and undersized accordion and OTP targets. The CSS scope transform also
replaced a slotted button with two labels. Nested slots initially reused the
outer spread during HTML lowering. The Rust compiler now preserves a single
slotted trigger, keeps each spread separate, and links it to the hidden
controller. Ordinary labels retain their CSS activation path.

The expanded harness in `packages/primitives/browser` builds 69 routes with
the local Rust CLI. All 69 passed in Chromium, Firefox and WebKit.
A 12-page app built from packed runtime, primitives and
components packages without diagnostics. The compiler now attributes JSX
forwarded through props to the source that wrote it. Previously the gallery
could panic while reporting a span outside the receiving file. The harness
checks the initial HTML for Slottable sibling order, Presence and submenu
content before running any client code.

Compound Select lost its trigger name, showed the raw value until opened,
ignored Escape and wrote rejected changes to the form. Empty range thumbs
measured zero by zero and had no pointer handling. The compiled checks now
cover initial labels, keyboard selection, rejected controlled changes, form
values, thumb drag, RTL, inverted touch controls, nested dialog focus,
submenu dismissal, scroll position, toast swipe and interrupted exit.
The 53-example tailnet gallery passed a Chromium axe scan and a mobile
viewport check of the select, nested dialogs and share submenu.

Chromium measured 21 routes without scripts, 238 gzip bytes for Toggle, 198
for Toast, 959 for standalone Tabs and 4,171 for the shared CSS scope enhancer.
The compound range used 31,513 bytes, Select 37,061 and the submenu 40,483.
The budgets count inline code, preloads, shared chunks and the idle router
on each route. The driver starts the router and waits for it before measuring.
Otherwise WebKit could charge its delayed request to the following page.
These figures exclude later lazy loads and depend on the fixture set.
Automated checks cannot certify a user's theme, actual screen reader output,
physical touch devices or every Radix part combination.

## Rust general build speed Â· 22 December 2026

Release builds on 12 cores and ext4 with a 6 GB cgroup limit, medians
of alternating runs of `ba8c297c` and this change (5, 5, 7 and 3 rounds).
"Edit" changes one source file. Peak is the largest process RSS.

| Site | Build | Before | After | Peak before | Peak after |
| --- | --- | --- | --- | --- | --- |
| `packages/web` | cold | 4.20 s | 3.12 s | 370 MB | 319 MB |
| | edit | 3.15 s | 2.57 s | 261 MB | 252 MB |
| | unchanged | 2.42 s | 0.99 s | 226 MB | 180 MB |
| `examples` | cold | 2.36 s | 2.28 s | 182 MB | 170 MB |
| | edit | 1.47 s | 1.44 s | 152 MB | 142 MB |
| | unchanged | 1.47 s | 1.45 s | 150 MB | 138 MB |
| 200 interactive pages | cold | 0.98 s | 0.99 s | 129 MB | 130 MB |
| | edit | 0.82 s | 0.82 s | 106 MB | 104 MB |
| | unchanged | 0.32 s | 0.27 s | 47 MB | 47 MB |
| private production app | cold | 14.07 s | 12.21 s | 1,163 MB | 1,093 MB |
| | edit | 9.44 s | 7.80 s | 795 MB | 671 MB |
| | unchanged | 5.41 s | 4.31 s | 389 MB | 388 MB |

- Following a name through barrel files parsed each barrel again for every
  import of it. Exports are now read once per module.
- The Pagefind index is built beside the later stages and kept in
  `.krate/cache/pagefind.bin` until a page changes.
- Cached bundles held file contents as JSON number arrays; now as text.
  The server code of prerendered pages comes from the bundle cache too.
  The pages still render on every build.
- `generateStaticParams` runs in parallel across routes, which share
  resolved and compiled modules: 1.53 s to 0.68 s for eight routes that
  import `three`. It does nothing for a site with one such route.
- Tailwind scans files, and the lean runtime check scans modules, in
  parallel. Highlighter rules compile when first tried.
- Every site gave the same bytes as before, cold and after an edit, except
  `.krate/actions/manifest.json`, which differs between any two builds.
- The generated interactive app gains nothing cold or on an edit: page
  compilation, Rolldown and Brotli share its time and none stands out.
  Dev edit latency there is unchanged too (about 125 ms).
- jemalloc in place of glibc malloc was up to 11% faster but raised peak
  memory by 7 to 84%, so the allocator stays.

Open findings, all also in `ba8c297c`:

- A bundle can differ between two builds of one source. In the private app
  one `import()` of a CommonJS package got Node interop (`default,1`) or
  not. The old binary does it when pinned to two CPUs. The likely cause is
  that a module resolved by the Krate plugin carries no package.json while
  one resolved by Rolldown does, and the first to arrive wins.
- `krate dev` did not serve an edit of a docs page within 15 s.
  `a_docs_edit_drops_only_the_pages_it_changes` fails for the same step.
- Sites with page plugins (`examples`) run without the build cache, so an
  unchanged build costs as much as an edit. The private app spends 2 to 3 s
  of every build rendering async pages in Node.
- `scan_matches_go` and `examples_matches_go` still fail as listed below.
  Clippy with `-D warnings` stops at older code in `krate-eval`.

## Rust page-count scaling Â· 21 December 2026

Cold `krate-rs build` of N Markdown pages under one `_layout.tsx`, 12 cores,
ext4, cgroup limit 8 GB without swap. Before and after ran back to back on
a shared host; peak is `memory.peak`, which includes page cache.

| Pages | Before | After | Peak before | Peak after |
| --- | --- | --- | --- | --- |
| 1,000 | 1.60 s | 0.75 s | 122.9 MB | 100.1 MB |
| 10,000 | 15.50 s | 6.02 s | 764.2 MB | 448.1 MB |
| 100,000 | 229.70 s | 67.75 s | 6,917.5 MB | 3,551.5 MB |

- Pages compile in windows of 1,024. A page that ships no client or server
  code then keeps only its document, and the compiler drops its module. A
  module another page imports is compiled again for the bundle. Dev
  sessions keep everything.
- Generated Markdown modules were rendered four to five times per page and
  are now read once. The scan for two files with one URL was quadratic.
- Build cache records go into one append-only pack per build, rewritten
  when mostly dead. Compressed siblings are hard links to their cache
  entry on cold builds too (not on macOS). Publication reuses their
  digests instead of reading the output again.
- Output was byte-identical for 1,000 pages and for `packages/web` (1,191
  files). `released_static_modules_still_reach_the_pages_that_import_them`
  compares cold and cached builds across windows.
- Remaining: most of the 100,000-page peak is page cache and inodes of the
  300,000 output files; process memory was about 0.9 GB. Pages that ship
  client code keep their modules until bundling, so sites of many
  interactive pages do not gain this. macOS and Windows are unmeasured.
- Four tests fail with and without this change: `scan_matches_go`,
  `examples_matches_go`, `a_docs_edit_drops_only_the_pages_it_changes`, and
  `small_forwarders_can_cross_the_ordinary_module_budget` in debug builds
  (stack overflow, passes with `RUST_MIN_STACK=8388608`).

## Phase 2E integration Â· 22 December 2026

- Both CI workflows passed on `e86414c7` after rerunning the two macOS
  jobs that were cancelled before a runner picked them up.
- Integrated the updated Rust base `e5a1d8fb` after those runs. Parallel
  route planning now evaluates the module that owns the static params,
  including layout exports. Client boundary detection uses the shared
  export cache when following re-exports.
- The two local integration runs passed 499 tests with three ignored,
  including the docs edit, scan and examples comparisons, forwarders,
  re-export tests, layout params and Chromium hydration.

## Rust migration and runtime review Â· 21 December 2026

- Phase 2E found that a staged directory could replace an occupied file
  on Windows and an empty directory on macOS. Use exclusive renames for
  direct moves, staged publication and restoration on Windows, Apple
  systems, Linux and Android. Other targets check the destination first
  and still have a race with concurrent writers. The regression with an
  empty destination failed locally before the change. All 75 tools and
  CLI tests passed locally afterward, including recovery after a failed
  publication and preservation of dangling links.
- The Windows migration tests passed on `9cfe02ac`. An additional macOS
  CLI test used a temporary APFS disk image for the backup. All 27 files
  matched after rollback. A dangling link stopped copying safely. The
  eleven-site trial also passed on the release CLI from this commit.
- In the Go accessibility check, Chromium timed out loading the component
  demo. Holding its external avatar request open reproduced the timeout.
  Playwright now fulfills that request from the built fixture and checks
  that the avatar decoded. The stalled-request control and all three
  browser engines passed locally with the original layout checks.

- Rebased onto `ba8c297c`. Builds without static GET handlers release the
  compiler before trimming the heap. The server-marker cache now drops
  entries alongside released page modules. In a 2,304-page Markdown
  fixture with an index and a static GET, the cold and warm builds agreed
  on all 6,916 public files. After five edits across compilation windows
  and an endpoint change, a four-thread rebuild matched a clean eight-thread
  build byte for byte.
- An interrupted apply could remove an
  original module when rollback ran before its route tree moved. Only
  remove stubs for trees present in the backup. Preflight links and
  non-file targets, require a fresh backup and stage cross-device copies.
  Tests exercise copy, publication failure and recovery in temporary
  directories. No physical two-volume move was tested.
- Fixed overlapping document and async provider rewrites, nested index
  titles and re-exported island detection. Exact static GET routes now
  precede dynamic SSR matches. Conditional and byte-range responses use
  the validators sent to the client. The build rejects static GET files
  that would collide with a gzip or Brotli sibling and keeps the previous
  output. A standalone download with either extension is still valid.
- A late startup notification caused a full reload on the first CSS
  edit once in 18 runs. The dev server now checks a small route script
  before and after compilation and again on notification. The same test
  passed 24 consecutive runs. Rescans still invalidate changed inputs.
- Cross-browser runs exposed a shared fixture directory and five
  Chromium-only checks that returned early on the other engines.
  Isolated the fixtures and ran the hydration and island suites on
  Chromium, Firefox and WebKit. Added runtime tests for deferred hook
  dependencies, disposal and the order of branch and ordinary effects.
- Reproduced four stale Go `ownJs` budgets twice on unmodified
  `199a0581`. Set the baselines to those gzip byte counts. The candidate
  adds 54 bytes apiece on /docs, /docs/apis, /docs/guide and /react-island.
  The tolerance and other budgets are unchanged.
- All 24 incremental checks passed across 10, 1,000 and 10,000 generated
  pages plus an index. Checked failed edits, repair of missing and damaged
  output, additions, deletions and decoded gzip and Brotli bytes. These
  checks do not update the earlier million-page timing. The separate
  250,000-file collection test rendered the edited final row on rebuild.
- Repeated the eleven-site trial at `8f510c0c` with matching results.
  Each unforced apply refused existing files. The forced runs on
  disposable copies verified all routes and restored all 633 source
  files on rollback. The six time-dependent comparisons below still
  need controlled clock and random inputs.

## Authentication in the Rust server Â· 21 December 2026

- The Rust build ignored the `auth` block of krate.config.ts, so its
  `protect` rules reached no server bundle. Every server bundle now starts
  with it, as in the Go build.
- `krate serve` applies `protect` rules, counts sign-in attempts and runs
  the post-quantum operations of `@krate/auth`. Vectors written by the
  package (`pnpm --filter @krate/auth vectors`) hold the Rust side to its
  tokens, patterns, middleware answers and sealed values.
- Middleware saw a URL built from the decoded path and the raw Host header.
  A double-encoded path or a Host with a path in it could name an exempt
  route while a protected one was served. Both are closed, also for
  middleware that runs in JavaScript.
- Remaining: `krate dev` leaves protection to the JavaScript middleware.
  The Redis limiter speaks plain RESP2 without TLS, as the shared cache
  does, and was tested against a stub, not a live Redis. Native and
  JavaScript post-quantum speed has not been measured.

## Rust Next.js migration follow-up on eleven sites Â· 21 December 2026

- Repeated the seven-site cohort from `cb56c435` on macOS arm64 and
  added a research profile, a loan calculator, an Italian study app
  and a multilingual recipe site. At `390874a9`, the built-in
  `migrate nextjs . --json --apply --force --verify` passed on 11/11
  disposable copies. The earlier seven moved from 4/7 to 7/7. The same
  compiler binary handled all eleven with local Krate dependencies.
  No hand edits to migrated sites. All eleven dry runs and rollbacks
  preserved the source file sets and hashes outside the backup directory.
- The directory site now keeps its server data out of the browser
  dependency graph and emits two static GET responses. The conference
  site builds both 1200 Ã— 630 previews and supports motion hooks. The
  invitation keeps its async provider, lazy locale modules and cookie
  context. Probed the sidecar in-process with English, Indonesian and
  English requests. Two suspended islands still need JS for content.
- The new sample caught forwarded page exports and missing parent
  parameters, metadata and path context on prerendered pages. A language
  switch now opens the translated recipe. Three RSS feeds and both
  directory endpoints matched the Next.js bytes. Static handlers run
  once per generated path and again on matching development requests.
- Offline Chromium checked 49 HTML routes at 1366 Ã— 850 and 390 Ã— 850.
  Status, title, normalized visible text and ordered link destinations
  matched on 92/98 ordinary comparisons. The other six (TinyTinker home,
  timestamp and glitch text) matched in separate fixed clock and random
  runs. Krate passed 42/42 main interactions and four extra wheel checks
  with no uncaught page errors. Screenshots still differ, particularly
  with offline fonts and animations. External images and services were
  blocked. No clean registry installation or live deployment was tested.
- The checker now treats a title over 60 characters as a warning by
  default. Missing titles remain errors and explicit rule overrides
  take priority. The 300 warnings include SEO and accessibility findings.
  The original timestamp hydration error and the resistor range issue
  shared by both versions remain outside the migration changes.
- Rechecked 633 pinned source files and 219,956 dependency files against
  5,088 YARA rules. No detections. Lifecycle scripts were disabled at
  installation. Site builds ran with denied networking and restricted
  file access. Keep external applications and scan data out of this tree.

## Rust Next.js migrations on seven more sites Â· 21 December 2026

- Compared seven pinned projects on macOS arm64 with the built-in Next.js
  migrator, before local changes at `92cfbc91` and after rebasing onto
  `199a0581`. On fresh copies, verification passed on 3 then 4 sites. The
  later build emitted 36 of 38 original HTML routes. Dry runs and rollback
  on source copies preserved all 455 tracked files, excluding Krate state.
- At 1366 and 390 pixels, Chromium matched normalized visible text and
  ordered link destinations on 28 then 64 of 76 route/width combinations.
  With clock and random input fixed, six more TinyTinker comparisons
  matched. This separate control does not measure live output. Across
  the four verified sites, 22/22 interaction checks passed. Tested edits,
  filters, conversion tools, repeated navigation UI, wheel history and
  local persistence. The CV preview needs static page metadata outside
  its client component and implicit image imports during Preact prerender.
  It still has color differences. Build the matching runtime for late
  hook subscriptions. The controls use local dependencies, offline fonts
  and browser interception. No production services were tested.
- Closing the wheel result panel initially left a child reading cleared
  props, even though history updated correctly. Reconcile enclosing JSX
  regions in mount order before child bindings. Both views now complete
  the spin, history and reload checks without uncaught errors. The cost of
  sorting flushes containing structural updates has not been benchmarked.
- AI Atlas builds but ships a server marker to the browser and misses
  two data endpoints. Verification now catches that import. The conference
  social card uses unsupported image features. A wedding layout's server
  action cannot be used as a JSX element. No manual edits were made to
  the migrated apps. The Next.js wedding control needed type annotations.
- The wider checks also exposed stale generated docs after an edit and
  missing hydration hosts on streamed pages. Bind module cache lifetime
  to its Markdown environment. Stream the server tree when runtime holes
  coexist with client islands. This gives up per-hole caching on those
  mixed pages. Standalone holes still use the per-hole cache.

## Rust PR verification Â· 21 December 2026

- Release CLI checks covered eight operations each at 10, 1,000 and 10,000
  routes, including an invalid edit, damaged output repair, changing a
  shared template and adding and removing a route. All 24 passed. The
  10,000-route case used 2,048-page batches and eight build workers.
  Invalid current output inventories now stop publication even when a
  legacy manifest exists. Explicit replacement remains destructive.
- On macOS an unchanged TSX file joined a CSS edit in 19 of 20 isolated
  runs. Rebuild the affected pages and compare small modules with recorded
  digests before classifying the reload. All 20 repeats passed. A separate
  test verifies a real script change still reaches the tab.
- The Chromium examples fixture now resolves its sibling Go compiler.
  The slot-swap fixture links React and react-dom. Portal adoption checks
  retain the original server elements and verify their destination after
  the inert template becomes a comment. The graph parity suite uses pinned
  declaration inputs so local code generation cannot change the oracle.

## Rust Next.js migration trial Â· 21 December 2026

Four pinned GitHub projects ran on disposable copies after source and
dependency scans. The local debug CLI used preinstalled packages. The
final migrate nextjs --apply --verify pass needed no edits to generated
code. Nextly and Formline passed. Their 26 desktop routes matched visible
text and ordered links after JavaScript, and FAQ and cart actions worked
at both screen sizes. Nextfolio matched three of six routes. Verification
now rejects the browser import of fs. Two MDX bodies were lost, which
still requires browser testing. Carbon Neutral Website stops at KR7124
in React packages. Its Pages Router providers and API remain open.
Ten of 32 generated pages delivered no body text in HTML. Live services,
fresh manifest installs and visual parity remain unverified.

Changes cover preflight package entry points, JSX in JS, jsconfig paths,
extensionless JSON imports, build-time working directories, Tailwind
source directories and static cva helper extraction from component modules.
The compiler supplies the project root without changing ScriptEnv literals.
Verification parses published client and island bundles for static Node
imports and re-exports. The four projects reproduced these results after
restricting helper extraction to avoid side effects and filename collisions.
A separate apply and rollback restored all 364 tracked files byte for byte.
The Phase 2D measurements below predate the migration changes.

## Rust phase 2D Â· 21 December 2026

Rebased the local stack onto `cc7e9bbe`. On an 18-core M5 Pro with APFS,
release code `50e6abb5` built 1,000,000 routes from one static template
plus a homepage in **171.55 s at 4.44 GiB peak RSS** using
`KRATE_JS_MEMORY_MB=512 KRATE_BUILD_THREADS=16 KRATE_STATIC_BATCH_SIZE=4096 krate-rs build --profile`.
The CLI timer here includes process startup, normal compression, publication,
digest cache and the size table. Earlier rebased builds with 8,192-page
batches took 182.79 s and 180.31 s. This is a measured pass with limited
margin on one host. No claim for arbitrary source trees or SSR.

- Small eligible static pages overlap compilation, compression and private
  writes, with a bounded queue and at most four disk workers taken from
  the page budget. Unix resolves file creation from the private directory.
  The Brotli window floor is 17, with the quality setting unchanged.
  The size table partitions the heaviest 25 entries and borrows the names.
- Every expected body and both compressed copies passed, including the
  upstream boot style attribute. All three rebased builds matched on file
  hashes, manifest, change report, publication marker and the full CLI
  size table. Two 12,000-route sweeps agreed on output across 1â€“18 workers.
  At 16 workers the mean speedup was 2.71Ã— over one, with no gain at 18.
- The first replacement hit the RSS guard during digest comparison.
  Stream the prior state, deserialize the marker into one set, and clean
  wide trees by subtree. A homepage edit took **479.75 s at 4.93 GiB**.
  One path changed and 3,000,002 were unchanged. Static batching still
  rebuilds all pages. Ordinary caching at 1,000 generated routes hit all
  1,000 on a home edit with one miss. Tests also covered invalid updates,
  missing HTML, corrupt gzip, template edits, add/remove and kept files.
- Preserve internal status routes while exposing the proper directory to
  inspect and deployment. The built-in island descriptor no longer enables
  form helpers on plain counters. Register new routes before exposing
  changed actions in dev. Workspace tests passed (987 passed, five ignored).
  The new-action regression passed 20 consecutive isolated runs. Other
  platforms and low-memory hosts remain untested.

## Rust phase 2C Â· 20 December 2026

Local changes rebased onto `17eb2cc9`. The macOS arm64 release CLI built a
million generated routes and a homepage in 267.19 s at 4.83 GiB peak RSS with
`KRATE_JS_MEMORY_MB=512 KRATE_STATIC_BATCH_SIZE=8192 krate-rs build --profile`.
Full compression, publication and the default size table remained enabled.
The earlier two iterations took 260.71 s and 254.88 s. All three produced
identical file digest inventories. Every expected HTML body and both
compressed copies passed verification. This measures one parameterized
template on cold output. Large independent modules and million-page
replacement builds remain unmeasured.

- Eligible batched pages use bounded 8 MiB HTML blocks. The staged writer
  computes compression, hashes and optional size measurements together.
  Overflow, asset checks and earlier HTML consumers use regular staging.
- An empty image list and final hash processing activated extra workers.
  Static batches now reuse one page pool. Small deferred writes scale up to
  16 workers by default. Two 12,000-route sweeps from 1 to 18 workers
  matched every digest. This 18-core host showed little throughput gain
  past eight workers. Other stages can use separate pools.
- A dev panel request during a refresh could return 404. It now joins
  the prior route's refresh. The watcher no longer takes the entry lock
  while holding the changes lock. The forced race passed ten repeats.
- Workspace tests passed with 951 successes and five ignored.

## Rust phase 2B Â· 19 December 2026

On macOS arm64 the release CLI built one million parameterized static pages
and a homepage in 695.28 seconds at 3.58 GiB peak RSS. Run from the fixture
with `KRATE_JS_MEMORY_MB=512 KRATE_STATIC_BATCH_SIZE=4096 krate-rs build --profile`.
This includes gzip, Brotli, publication and the default route summary.
Use a fresh output. Replacing an existing million-page build was not measured.

- The first attempts reached the 6,000 MiB stop even with 512-page batches.
  Temporary evaluators now release ordinary function prototype cycles after
  page lowering. On 35 generated routes plus home, macOS leaks went from
  880 leaked allocations to zero. See the new evaluator lifetime test.
- Static batching releases render inputs per chunk and publishes once.
  Both caches are disabled. Multi-batch builds reject page hooks, fallback
  templates, keep-going, client bundles, islands and server rendering.
  Planning, reporting and publication still scale with output count.
- All 3,004 output files matched the previous compiler at 1,000 routes.
  At a million routes the independent verifier checked the route manifest,
  publication and change lists, each expected HTML body and both decoded
  siblings. The fixture uses a single parameterized template and short IDs.
- Renderer cluster readiness waited for only the first worker. Waiting for
  the full pool passed the original two-worker check 12 times in a row.
  Workspace tests passed with 920 successes and five ignored.

## Rust overload phases 1 and 2 Â· 19 December 2026

Local follow-up to the stress fixes on `ae83526c`, Apple M5 Pro, macOS
arm64. Runs overlapped other local compilation and filesystem work.
Use these as correctness and capacity observations. Times are single runs.

- A 20,000-module page overflowed the browser reachability stack. The
  iterative traversal retained the expected static text through 100,000
  re-exports. A 180 s timeout needed extending to finish that case in 199 s.
  Oversized graphs now record an error. Ordinary modules still cost more
  than tiny forwarders.
- 100,000 distinct components exceeded 240 s before source location
  indexing. A repeat took 2.78 s. 350,000 components, a million JSX
  siblings, two million CSS rules and a 256 MiB source payload passed.
- The 250,000-document archive timed out, then produced empty HTML after
  field tracking was accelerated. A bounded step allowance for projects
  with large collections restored all rows. A visited set avoids repeated
  linear searches for shared values. The release build and edit took 9.45
  and 6.36 s. Run the separate file-heavy test with
  `cargo test --locked -p krate-build --test it pipeline::quarter_million_entries_render_and_refresh -- --ignored`.
- 250,000 generated pages passed validation. Both 500,000 pages and the
  million-route run with a raised JS heap reached the local 6 GiB RSS
  guard. The default million-route attempt failed earlier in params
  evaluation. The diagnostic now gives a heap hint for a null exception.
- 100 unchanged warm builds matched, 10,000 seeded source edits across
  1,000 builds rendered as expected and 500 interrupted builds recovered.
  macOS filters duplicate source notifications across adjacent batches.
  The sidecar test synchronizes 192 renders after connecting. A burst of
  new TCP connections can still exceed the operating system backlog.

## Rust stress fixes Â· 19 December 2026

Local macOS arm64 release candidate based on `ae83526c`. The baseline
includes the macOS notify dependency repair. Use Rust 1.98 or newer
for the locked dependencies. The local run used Rust 1.100.1.

- A 10,000-module named re-export chain retained its static text. Previously
  the 257-module fixture silently lost it. Graph costs still bound discovery.
- The Strata overload archive emitted all 1,000 cards in HTML and Chromium
  retained them. Large static sorts support simple key comparisons only.
  The regression edits a tracked collection field and checks the new order.
- 2,000 nested JSX elements and 50,000 siblings passed. The 4,000-level
  fixture now exits 1 with a 2,048-level diagnostic and preserves the prior
  generation. This check covers the scanned JSX trees only.
- At 512 clients the two three-second API and SSR bursts had zero failures
  in 241,163 requests, down from 55,742 in 291,202. Soft dispatch limiting
  reduced throughput at 128 clients by 11% for API and 17% for SSR in
  these samples. Test longer runs and other platforms before tuning further.
- At 10,000 pages an unchanged build took 7.59 s, down from 15.17 s.
  Cold took 6.75 s versus 6.17 s with other tests compiling during the
  patched run. A shared edit took 11.82 s versus 12.13 s. All 20,000
  compressed files decoded to the edited HTML. These are single runs.

## Rust hydration Â· 17 December 2026

Chromium adopted 37 of 37 built examples, up from 21. The benchmark
counter and list passed the same mutation check. The React differential
matched 192 of 198 fixtures. All 186 fixtures with server markup retained
their elements during synchronous adoption. The two optimistic fixtures
that access window during render run only the interaction comparison.
The duplicate-key negative test intentionally emits a diagnostic.

The probes compare element identity and typed input values both during
adoption and 100 ms later. The deferred filter removes three specific rows
after its query changes. The test checks those rows and rejects any other
replacement. The time limit leaves slower asynchronous work unmeasured.

A class boundary now retries the children in the browser. The demo throws
again and keeps the fallback and its neighbouring button. A browser-only
child that succeeds replaces the fallback. The server hides the original
exception even when the fallback renders the message. Hook IDs use the
project-relative file path and skip sites reachable from unresolved
regions. Real React islands still mount their own contents in a retained
host.

The runtime checks passed in Chromium with the Go compiler. Its separate
React comparison matched 173 of 181 fixtures with eight P2 differences
and no P0 or P1 differences.

## Rust serving and standalone builds Â· 20 December 2026

The W5 Next Starter root and SaaS dashboard each returned 307 with one
Location on both binaries, pointing to /en and /sign-in respectively.
Rust now skips the sidecar's second copy of the redirect target while
forwarding both cookies in the middleware regression.

On Tailwind Blog, Go (W4 fixture) and debug Rust (W5 fixture) served
identical homepage CSP values and Chromium logged the same rejection of
https://cloud.umami.is/script.js. The two krate.config.ts files match.
Their script-src allows analytics.umami.is and omits cloud.umami.is.
The framework leaves the application's policy intact.

On invalid collections the standalone Rust build retires a fully managed
output under the publication lock. Live builds, symlink targets and
directories with unlisted files retain the previous site. The pipeline
test checks retention, cleanup, generated types and recovery.
Go and Rust each passed 12/12 strict stages against themselves. The
Go-to-Rust semantic control passed 12/12. Strict cross-compiler comparison
passed all candidate clean checks, then failed on the first static stage.
The HTML, CSS path, manifest, publication marker, change report and
krate-env.d.ts differ. The CSS bytes match.

## Rust warm builds and publication Â· 17 December 2026

The pipeline tests build twice with one cache, assert the hit count and
inspect the output. They cover inserted routes, CSS fonts, runtime imports
of async islands, transitive tier changes, edited icons and newly available
Markdown images. The tier test also compares a clean build. A fresh copy of
the docs project rendered the count of five sites on the comparison page.

Publication keeps the original unlisted files reachable through a failed
swap. The regression injects a failure and checks their contents. Encoded
assets are verified on reuse, so an in-place edit to a hard link causes
recompression on the next build. An edit can still affect other readers
of the same inode before that build. The cache retires abandoned objects
by generation under the project lock.

## Local P2 optimisation Â· keyed tables and navigation

The first P2 pass uses the P1 closing runtime and the same compiler for both
builds. In Chromium, 50 updates to 5,000 unchanged keyed rows took 30.8 ms
before and 6.3 ms after. Fifty single-row edits took 27.45 and 7.0 ms.
These are synchronous runtime timings, excluding paint. Matching a live
sequence bypasses move planning. Reorders use one position map. Synthetic
duplicate keys can no longer collide with an explicit key containing a
null character. Keep the tests in `packages/runtime/src/list.test.ts` for
duplicate identity, hydration, late mismatches and value-mode replacement.

The 1,000-row production fixture preserved server-rendered nodes and passed
20 navigation round trips. At rounds 5, 10 and 20, Chromium reported 9,045
nodes and 33 listeners on both versions after releasing probe references.
The list runtime grew by 93 gzip bytes. The counter fixture stayed identical.
Keep the early navigation run out of retention claims because DevTools held
references. The sustained rebuild test under Deferred validation is separate.

Remaining evidence includes shared SSR comparisons, real mobile and GPU
measurements, energy, packaging and cross-platform validation.

## Local P1 pass and follow-up checks

The closing pass compares the saved local P1 build with the current tree.
Earlier P1 measurements compare against the local P0 binary. The deferred endurance IDs are separate
from these priority levels.

### 1. K09 Â· Readers stall during full development rebuilds

The closing pass reduced the time from the last of 24 alternating saves
to fresh HTTP from 3,904 to 2,134 ms on Strata II Overload. The longest
read took 11 ms and all four final readers saw the saved content. In a
separate open-tab comparison Chromium showed the last edit in 2,550 ms
(previously 4,436 ms). All 11,223 dev output file hashes matched.

The full watcher build shares dependency digests within one batch. Each
new batch checks inputs again. Dev can reuse verified public assets and
one large stylesheet after resolving imports, directives and URLs. Keep
`TestDevFullBatchRefreshesInputs` and `TestPageCSSDevMemoInvalidation`.
The server can return recent static documents to eligible anonymous probes
with `X-Krate-Dev-Snapshot: previous` and `no-store`. Browser navigations,
personalized requests and dynamic pages still wait. Measure time to the
final revision separately from the duration of one read.

Chromium preserved independent counters on two routes through eight edits
to a shared import, including two labels and inline emphasis. Median time
for both tabs fell from 232 to 96 ms. The original
eight button edits still preserved state. Atomic saves kept focus. When
one tab had unexpected live text only that tab reloaded. Handler changes
reloaded and the new behavior worked. Both tabs recovered from a syntax
error. Keep `TestDevLabelPatch`, `TestDevBuildSnapshot` and
`text-patch.test.ts`. The fast path is limited to eight routes, 32 changes
per document and supported static leaves. Reload other changes to avoid
retaining stale code or applying a partial update.

The live label scanner used byte 1 as the start of a string slice. A
leading curly quote in a Home notification caused a panic during an
unrelated button edit. Only skip an initial literal ASCII angle bracket.
Keep `live_edits_accept_leading_multibyte_text` for quotes, accents, CJK
and emoji. The original page now updates in Chromium and over HTTP after
ordinary and atomic writes. A syntax error followed by repair recovered
both. This check used a local debug binary on macOS.

### Embedded API scheduling

Queued requests can expire or cancel before acquiring a VM. Keep the shared
worker by default. Reserve `ssr.apiRouteWorkers` only for routes that can
run with independent module state. Five unique streams took 516 ms on P0,
517 ms by default and 108 ms with five dedicated stream workers. All
40,464 measured HTTP probes passed. Repeat concurrent streams and an unrelated
echo request when changing worker allocation or deadlines.

### 2. K07 Â· Collection scaling and repeated build work

The [parameter path](packages/compiler/internal/build/generatestaticparams.go)
now removes an unreferenced, direct slug enumerator before per-page content
inlining. The template still enumerates all routes. Keep the fallback for
observable references, unknown content scope and other projections.
`TestPruneSlugEnumerator` exercises the boundary.

Strata II production medians on the closing P1 pass were 16.766 seconds
for 5,001 pages and 25,000 images, 3.072 seconds for Overload and
164/121/112 ms on Field cold/edit/unchanged. Keep the clean-build digest
checks when changing collection expansion or asset publication.

For K11, six alternating pairs with 4,096 binary assets reduced median
unchanged time from 392 to 327 ms and edit time from 395 to 328 ms.
Each run verified all 8 MiB. Keep `TestPublicCopyWholeDirectory`,
`TestStagePreviousOutput` and the restored-timestamp, corruption and
deletion controls. Windows continues to use ordinary atomic copies.

### 3. K5 Â· Obsolete image variants reach the output

Warm graphics output matched all 995 expected files with zero old variants
(previously three). Only active variants and metadata are published.
Layouts and cached pages contribute their image dependencies. Cache schema
15 rebuilds old page records once. Unused private variants remain reusable.

### 4. M2 Â· Recovery after interrupted publication

The next writer holding the page lock removes recognized temporary page,
index and CSS files. The stage lock protects active output trees. Only
versioned `previous-v2-` stages are reclaimed. Older unmarked stages are
left alone because older writers do not participate in locking. Four kills
around body and index rename recovered with zero abandoned temp files,
previously two. Keep
`TestRecoverInterruptedPageWrites` and the kill-and-restart probes.

### Deferred validation

| ID | Evidence still needed |
| --- | --- |
| P1 | Run an eight-hour development session with periodic edits and freshness probes. Record stalls, errors and recovery. |
| P2 | Run thousands of incremental builds and compare sampled output with clean builds. Include deletion and renames. |
| P3 | Exercise sustained browser navigation, remounts and reconnects. Track listeners, retained objects and graphics resources. |
| P4 | Measure memory and disk retention across repeated workloads, idle periods and restarts. Check whether usage stabilizes. |
| P5 | Install packaged releases on macOS, Linux and Windows. Verify startup, watch events, paths, permissions and production output. |

## Changes verified in bounded runs

The original investigation recorded 12 findings. See K09 and K07 above
for the follow-up measurements. The separate coverage register reached
75 of 80 bounded passes. P1â€“P5 remain deferred. The large run passed 49 groups.
The standalone and collection
controls passed 12 and 13 stages respectively. These counts overlap.

Regression tests live in [build](packages/compiler/internal/build) and
[css](packages/compiler/internal/css). The large generated Strata project,
comparison adapters and raw results are maintained outside this repository.

| ID | Change and evidence | Regression anchor or limit |
| --- | --- | --- |
| K01 | Reconcile recently changed paths and retain parsed content digests. Nine 500-write runs converged and recovered from syntax errors. | `TestDevWatchMissedSourceReplacements`, `TestDevSourceRotation`, `TestDevContentRemembersAllParsedFiles`. Rechecks are bounded. |
| K02 | Apply CommonJS interop to explicit linked .cjs entries. Linked and copied controls passed. | `TestLinkedCommonJSClientBinding`. Ambiguous .js entries retain existing behavior. |
| K03 | Resolve literal lazy package imports with aliases and browser conditions. Chromium loaded package and relative imports. | `TestImportChunkUsesBrowserPackageEntry` |
| K04 | Preserve deep stylesheet order and restore minifier markers in one pass. An 80-level graph with 100,000 selectors passed. | `TestDeepStylesheetCascade`, `TestRestoreCSSMarkers`. Limits are 256 levels and 65,536 expansions. |
| K05 | Include loading templates in runtime feature selection. Both transition settings passed in Chromium. | `TestRuntimeUsagePreservesLoadingTemplate` |
| K06 | Limit renderer connections to 96 per host. Two 250-request waves had zero initial rejections, previously 50â€“74. | Queue time still consumes the request deadline. |
| K07 | Enumerate simple slug projections directly, skip proven unused bindings and batch small public copies. The 12-collection run improved from 154.47 to 31.26 seconds cold and 66.45 to 14.73 after editing, including verification. | `TestCollectionSlugParams`, `TestPageBindingSources`. This run includes verification time. |
| K08 | Narrow invalidation for proven literal cross-collection lookups. One edit fell from 103 misses to 3 with 1,202 hits. Deliberate fanout still missed 104. | `TestPageContentCrossCollectionLookup`. Preserve conservative fallback for unknown dependencies. |
| K10 | Separate Brotli encoder state by size class and invalidate old cache tags. Seven paired builds matched byte for byte. | `TestPrecompressWorkerMixedSizeClasses` |
| K11 | Publish each public file by sibling temporary file and rename. A forced file-size failure left no truncated asset and retry succeeded. | `TestPublicCopyOrderAndContents` covers batch ordering and contents. Atomicity is per file. |
| K12 | Distinct page descriptions eliminated 100 Overload and six Extreme warnings. | External fixture change only. |
| F1 | Bound Node API request starts. A cold burst previously returned 51 HTTP 502s in 192 requests. Six repeats saw zero. | `TestAPITransportBurst`, `TestAPITransportNestedRequest` |
| K5 | Track direct image inputs and bypass disk caching for unresolved image wrappers. Truncated input now fails validation. | `TestImageCacheRejectsChangedMalformedSource`. Output cleanup remains open above. |
