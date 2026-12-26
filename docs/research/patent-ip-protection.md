# Can Krate be patented? Options for protecting it from larger companies

Research date: 30 November 2026. Based on `origin/dev` at `e1e56c1e`.

Compiler paths and features below refer to that historical Go revision.
The 0.7 compiler lives in `crates/` and no longer supports Go components.

**This is research, not legal advice.** I am not a patent attorney or solicitor.
Section 7 lists the points where a UK patent attorney or IP solicitor should be
consulted before money is spent or a deadline is relied on. Items marked
*unverified* could not be confirmed from a source during this research.

## 1. Short answer

- **UK and European patents are effectively off the table for everything already
  public.** The UK and the EPO have no grace period for an inventor's own
  disclosure. Krate has been a public GitHub repo and on npm since 21 August 2026,
  so what is published is prior art against any application filed now.
- **A US patent is still possible** for each feature for 12 months from the date
  that feature first became public. The earliest clock runs out around 21 August
  2027; newer features run into late 2027 (table in section 2).
- **Two or three mechanisms are plausible candidates** on technical grounds (the
  CSS signals compiler, compile-time 3D scene lowering, and possibly shared
  hydration templates or the Native capability pipeline). Most of the rest is
  good engineering on top of well-known ideas, which patents do not cover.
- **A patent would not do the job Ishaaq wants.** Krate is Apache-2.0, so anyone
  using Krate's code already has a patent licence from its contributors. A patent
  could only be asserted against an independent reimplementation, by a solo
  developer, against a company that can spend more on one validity challenge than
  the whole patent cost to obtain. Realistic US enforcement costs start around
  $600,000.
- **Cheaper things protect Krate better:** a registered trade mark on the name, a
  contributor licence agreement while there is only one outside contributor, a
  deliberate licence strategy, and keeping the commercial products (UI Pro,
  Studio, anything hosted) closed.
- **Nothing stops a company copying the ideas.** Cloudflare rebuilt the Next.js
  API surface on Vite in about a week in February 2026 and Vercel's response was
  commercial, not legal. Ideas, APIs and architecture are not protected by
  copyright, and patents are a poor fit. Speed and a recognisable brand are the
  practical defence.

## 2. Time-sensitive items first

| # | Item | Why it is time-sensitive |
|---|---|---|
| 1 | **Do not publish genuinely new mechanisms before deciding whether to file.** | UK and EPO rights are lost the moment something is public. This only matters for work not yet pushed or released. There are 63 local commits not on any remote, plus the private `krate-ui-pro` and `studio` repos. Pushing to the public repo, publishing to npm, a docs page, a blog post or a demo all count as disclosure. |
| 2 | **US grace-period clocks are already running** (table below). | 35 U.S.C. 102(b)(1) gives one year from the inventor's own first public disclosure. A US provisional application filed inside the year stops the clock. |
| 3 | **Trade mark the name soon.** | Trade mark rights in the UK and EU go largely to the first to file. Another software project called "Krate" (desktop app packaging, `.krate` files, planned paid "Krate Cloud") launched on Product Hunt in 2026. See section 5.3. |
| 4 | **Sort out contributor rights now.** | There is one outside contributor today, with about 16,000 added lines including all of `@krate/auth`. Relicensing or dual licensing later needs their agreement. One signature now is easy; twenty later is not. |
| 5 | **After a UK trade mark filing, there is a 6-month priority window** to file abroad with the UK date. | Paris Convention priority. Missing it does not kill foreign filings but loses the earlier date. |

First public dates of the main candidate mechanisms, taken from the first commit
of each path on `origin/dev`. Treat these as the earliest plausible disclosure
date; the actual push or npm release may be a little later. The US deadline is
one year on. Do not plan to file in the last weeks.

| Mechanism | First commit on dev | Approx. US deadline |
|---|---|---|
| Repo and npm first public (core compiler, tiers, hydration markers) | 2026-08-21 | 2027-08-21 |
| CSS signals compiler (`internal/csssignals`) | 2026-09-14 | 2027-09-14 |
| Incremental build page cache (`build/diskcache.go`) | 2026-10-09 | 2027-10-09 |
| Go components and TS type generation (`internal/gotsgen`) | 2026-10-15 | 2027-10-15 |
| Build-time JS interpreter and list folding (`internal/jsvalue`, `irtree/mapfold.go`) | 2026-10-22 | 2027-10-22 |
| Runtime feature manifest and trimming (`build/runtime_features.go`) | 2026-11-04 | 2027-11-04 |
| Build clock and seeded randomness (`jsvalue/clock.go`), tier decorators | 2026-11-05 | 2027-11-05 |
| Krate Native host split, capability analysis, build functions | 2026-11-11 | 2027-11-11 |
| Shared hydration scope templates, runtime shake (`renderer/sharedscope.go`) | 2026-11-18 | 2027-11-18 |
| Region frame protocol (`internal/regionwire`) | 2026-11-20 | 2027-11-20 |
| `@krate/3d` scene compiler (`internal/scene3d`) | 2026-11-21 | 2027-11-21 |

## 3. What the repo says today

Facts checked on 30 November 2026.

- **Licence:** Apache-2.0 throughout (`LICENSE`, every `package.json`). The root
  `LICENSE` appendix says "Copyright 2026 kratejs"; `NOTICE` says "Copyright 2026
  The Krate Authors". Neither "kratejs" nor "The Krate Authors" is obviously a
  legal person, so the actual copyright owner is whoever wrote each part.
- **NOTICE files:** the root `NOTICE` requires redistributors and forks to keep
  the attribution under section 4(d). Three packages add third-party notices:
  `packages/3d` (renders with Google Filament, Apache-2.0, not bundled),
  `packages/three` (contains code ported from react-three-fiber, MIT, Poimandres)
  and `packages/konva` (contains code ported from react-konva, MIT). The compiler
  also vendors Microsoft docfind (MIT) and embeds esbuild, QuickJS, wazero,
  fsnotify and HashiCorp go-plugin.
- **Public disclosure:** the GitHub repo `kratejs/krate` is public (created
  2026-08-21, 3 stars, 2 forks). `@krate/core`, `@krate/runtime` and
  `@krate/components` were first published to npm on 2026-08-21. `latest` is
  0.4.0 (2026-10-16); `rc` is 0.5.0-rc.16 (2026-11-28). The docs site at
  krate.js.org and the in-repo docs describe most mechanisms in detail, including
  `core-concepts/css-signals.md` (2026-10-11),
  `guides/compile-time-evaluation.md` (2026-10-23) and `features/3d.md`
  (2026-11-21). The `dev` branch is public too, so release-candidate features
  count as disclosed.
- **Authorship:** 1,914 of 1,945 commits are by the maintainer. One outside
  contributor has 31 commits (about 16,000 lines added: `@krate/auth` and a set of
  CLI and dev-server features).
- **No CLA or DCO.** `CONTRIBUTING.md` has no contribution terms, so outside
  contributions come in under Apache-2.0 section 5 and the contributor keeps
  their copyright.
- **No trade mark notice, brand policy or patent notice** anywhere in the repo.
  There is a logo at `packages/web/public/logo.svg`.
- **Small inconsistency:** `@krate/3d` on npm has `latest` pointing at a
  `0.0.0-bootstrap.0` placeholder whose licence field is MIT; the real releases
  (0.5.0-rc.x) are Apache-2.0. Worth tidying so the public record is consistent.
- **Not public:** `krate-ui-pro` and `studio` are private repos, and some local
  branches hold unpushed commits. These are the only places where UK or European
  patent rights could still exist.

## 4. Candidate inventions and prior art

The mechanism descriptions come from reading the code on `dev`. The prior-art
notes come from working knowledge of the ecosystem plus the linked sources. They
are a first pass, not a professional prior-art search, and an attorney would
commission one before filing anything.

Two tests matter. **Novelty and inventive step:** is the mechanism new and
non-obvious over what existed? **Technical effect:** in Europe and the UK, does
it make the computer or the generated program work better (less memory, less
CPU, fewer bytes shipped, fewer build resources), as opposed to making the
programmer's job easier? The EPO's own guidelines say builders and compilers
"may well have technical character" and give incremental builds as a positive
example, while "easing the intellectual effort of the programmer is not per se a
technical effect".

### Tier A: worth raising with a patent attorney

**A1. CSS signals compiler.** `packages/compiler/internal/csssignals/`

- *What it does:* the author writes state with a JavaScript-style API
  (`createCSSChoice`, `Toggle`, `Flags`, `Group`, `Range`, `Stack`) and boolean
  `showIf` conditions. The compiler lowers this to hidden radio and checkbox
  inputs, `<label>` triggers and generated CSS rules, so the state machine runs
  in the browser's style engine with no script. Conditions are parsed to
  disjunctive normal form, canonicalised, and equivalent conditions share one
  generated class. Three output modes: `:has()` selectors, a class-based legacy
  mode, and a hybrid behind `@supports selector(:has(*))`. Unsupported shapes are
  compile errors, not silent fallbacks.
- *Prior art:* the "checkbox hack" for CSS-only tabs and accordions is at least
  15 years old. `:has()`-driven state is widely documented (Chrome's own
  guidance). Vue has `v-bind()` in CSS (2021). Hand-authored CSS-only UI kits
  exist (Selur, MistCSS). A search did not find an existing *compiler* that takes
  a signal-style state API and boolean conditions and emits a deduplicated pure
  CSS state machine.
- *Assessment:* the strongest candidate. The building blocks are old, so a claim
  would have to be narrow (the lowering, the condition canonicalisation and
  sharing, the dual-mode output). The technical effect (UI state changes with no
  script download or execution) is the right kind of argument. The feature is
  marked experimental in the docs.

**A2. Compile-time lowering of declarative 3D scenes.**
`packages/compiler/internal/scene3d/`, `packages/3d/src/runtime/`

- *What it does:* a compiler pass finds a `<Canvas>` subtree in TSX, folds
  constant props, multiplies static group and mesh transforms into one world
  matrix at build time, deduplicates geometries and materials, merges identical
  static meshes into one instanced call, unrolls constant lists, converts colours
  and light units at build time, and replaces the JSX with direct engine calls.
  Reactive transforms get a slot in a typed array with a dirty bitmask flushed
  once per frame. Anything not analysable falls back to a runtime renderer with a
  diagnostic. A parallel pass does the same for the provably static part of a
  three.js scene.
- *Prior art:* react-three-fiber, Threlte and TresJS do this at run time through
  a reconciler. Game engines have done static batching and transform baking for
  decades (for example Unity's static batching). `gltfjsx` converts glTF assets
  to JSX with an `--instance` option, but works on assets, not hand-written
  scenes. three.js users set `matrixAutoUpdate = false` by hand. A search did not
  find a compiler doing this for hand-written JSX scenes.
- *Assessment:* a reasonable candidate with a clear technical effect (less work
  per frame and at start-up). The risk is obviousness: an examiner may say it
  applies known game-engine baking to a known declarative syntax. Newest of the
  candidates, so it has the longest US window.

**A3. Shared hydration scope templates.**
`packages/compiler/internal/renderer/sharedscope.go`, `build/sharedchunks.go`

- *What it does:* each eligible client component's generated hydration code is
  rewritten as a function whose compiler-assigned ids and build-time data become
  arguments, so components that produce identical code share one
  content-addressed template across pages. Pages call the template with their own
  argument list. An equivalence-safety check keeps scopes that read page-level
  names, `this`, `eval`, `with` or classes inline.
- *Prior art:* bundler common-chunk splitting; function outlining and identical
  code folding in native compilers and linkers (LLVM MergeFunctions, the machine
  outliner); Qwik's lazy-loaded closures.
- *Assessment:* close in spirit to an example the EPO guidelines treat as
  technical (replacing repeated instruction sets to produce "optimised code of
  reduced memory size"). Novelty over compiler outlining is the weak point.
  Borderline between A and B.

**A4. Krate Native: compiler-derived capabilities and SDK linking.**
`packages/compiler/internal/native/{hostts,capability,bake}/`

- *What it does:* the same compiler sees both the UI and the host side. It cuts
  `@host` functions out of UI modules and replaces them with call stubs, derives
  the exact permission set by static analysis of what the app imports and calls,
  writes that to the app manifest, fails the build if the configured allowlist is
  narrower, and links only the used SDK areas into the release binary via build
  tags.
- *Prior art:* Tauri v2 capabilities and permissions (declared by hand), Wails
  binding generation from Go, Electron context isolation, mobile manifest
  permission linting, and server-function extraction in web frameworks
  (`"use server"`, TanStack Start, Qwik `$`).
- *Assessment:* each piece has precedent. The combination (one analysis feeding
  both the runtime permission grant and what gets linked) is the possibly-new
  part, with a security and binary-size effect. Experimental, and macOS and
  Windows are flagged as lightly tested.

### Tier B: distinctive engineering, weak patent candidates

| Mechanism | Closest prior art | Why it is weak |
|---|---|---|
| Build-time JS interpreter in Go with "unknown, never guess" propagation, copy-on-execute isolation, one build clock, and `Math.random` seeded by call site under `SOURCE_DATE_EPOCH` (`internal/jsvalue`, `irtree`) | Facebook Prepack (2017), Closure Compiler, Svelte, Solid, Marko and React Compiler static analysis; the reproducible-builds `SOURCE_DATE_EPOCH` convention (2015); Google's US 12,411,698 (see note below) | Partial evaluation of UI code is a long-studied field. The determinism details are neat but small. |
| Static shell plus per-request regions, binary frame protocol, cache keys built from the request values a render actually read, with a static proof for Go components (`regionwire`, `build/serve.go`, `gotsgen`) | Edge Side Includes (2001), React 18 streaming Suspense (2022), Next.js Partial Prerendering (2023), Astro Server Islands (2024), HTTP `Vary` | The model is established; Astro's own post says its demo was inspired by Next.js PPR. The read-set cache key is the most specific part and is narrow. |
| Reference-driven runtime trimming with a generated entry module (`build/runtime_features.go`, `runtime_shake.go`) | Tree shaking; Svelte's compile-away runtime; Vue compile-time feature flags | Ordinary tree shaking driven by a custom scanner. |
| Hydration by comment and attribute markers, inactive conditional branches kept bound in hoisted `<template>` elements; router that swaps comment-delimited layout regions | Solid, Marko, Qwik, Astro islands (2019 to 2022); React Suspense comment boundaries | Marker-based hydration is a crowded field. |
| Tier decorators on functions, removed before parsing (`tsstrip/tiers.go`) | Directives such as `"use client"` and `"use server"` | Syntax convenience. Programmer-ease effects do not count in Europe. |
| Go components imported from TSX with generated TypeScript types (`gotsgen`, `gohost`) | tygo, Templ, Wails | Integration, not a new technique. |
| Compile-time signal dependency graph that reports dead signals and feedback cycles (`internal/reactive`) | Lint rules and static analysers | A diagnostic for programmers. |

### Tier C: not patentable or not new

- Sealed server-action closures (AES-GCM token bound to the action id): Next.js
  already encrypts closed-over values for server actions.
- Go-native Tailwind, CSS Modules, image pipeline, OG image renderer, typed
  routes, docs search, the WASM playground: reimplementations of existing
  behaviour in Go.
- Dev-server dependency graph and reload, content-addressed build caches, memory
  budgeting: standard techniques (Bazel, Turborepo, webpack and Parcel caches).
- MCP server, Next.js migration tool, safe fixes, React differential testing:
  tooling and methodology.
- "Go-native TSX compiler in a single binary": an architecture choice. esbuild
  (Go, 2020), SWC, Bun, Hugo and the Go port of TypeScript are all prior art for
  non-JS toolchains, and Krate itself relies on esbuild for TypeScript stripping.

### Notes that apply to all of them

- **Third-party patents exist in this space.** Google holds US 12,411,698 B2,
  "Static reconcilliation of application view hierarchies" (priority 2019-04-25,
  granted 2025-09-09): a compiler splits UI source into initial-render
  instructions for everything and smaller update instructions for the dynamic
  parts only. I could not read the granted claim wording. It is prior art against
  a broad Krate claim on static/dynamic splitting, and it shows that large
  companies do patent in this area. Whether it is relevant to Krate itself is a
  freedom-to-operate question for an attorney, not something this report can
  answer.
- **I found no patents assigned to Vercel.** The tooling could not render Google
  Patents or Justia, so this means "not found", not "none exist". CB Insights
  lists a single 2018 application under Vercel's name. Check USPTO Patent Public
  Search for assignees "Vercel" and "ZEIT" to close this out.
- **Krate's real strength is the integration** (one binary, many subsystems,
  fast builds). That is exactly the kind of value patents do not capture.
- **Inventorship and AI assistance.** A patent needs a human inventor (the UK
  Supreme Court confirmed this in *Thaler v Comptroller* in 2023; from general
  knowledge, not re-checked here). If a mechanism was substantially devised by an
  AI tool, tell the attorney at the start.

## 5. How software patents work for a UK developer

### 5.1 What can be patented

- **The exclusion.** The Patents Act 1977 s.1(2) says "a program for a computer"
  is not an invention, but "only to the extent that a patent or application for a
  patent relates to that thing as such". The European Patent Convention Art 52
  says the same.
- **The UK test changed this year.** In *Emotional Perception AI v
  Comptroller-General* [2026] UKSC 3 (11 February 2026) the Supreme Court held
  that the long-standing *Aerotel* four-step test "should no longer be followed"
  and moved the UK to the EPO's approach. The UK IPO's practice notice of 14 July
  2026 says the judgment "brought about an immediate change" to how section 1 is
  applied. Law-firm commentary says examiners may now use the EPO Guidelines
  (*secondary source; the fate of the older "signposts" and of* Symbian *is
  unverified*).
- **The EPO approach in plain terms.** Anything that runs on hardware gets past
  the first hurdle. The real fight is inventive step, where only features that
  contribute to a *technical* effect count (*Comvik*, T 641/00; G 1/19).
- **What counts as technical for a compiler or build tool** (EPO Guidelines G-II
  3.6.1 and 3.6.2, 2026 edition):
  - "Programs for processing code at low level, such as builders or compilers,
    may well have technical character."
  - Regenerating only the outputs affected by a change contributes to "limiting
    the resources needed for a particular build".
  - Automatically generating "optimised code of reduced memory size" is technical.
  - Defining a programming language "does not per se solve a technical problem",
    and "easing the intellectual effort of the programmer is not per se a
    technical effect" (see also T 1539/09 and T 1105/17).
- **United States.** After *Alice v CLS Bank* (2014), an abstract idea on a
  generic computer is not eligible. *Enfish v Microsoft* (2016) confirmed that
  software that improves how the computer itself works can be. Claims framed as a
  faster or leaner compiled output have the best chance. Reform (PERA) has had
  hearings but no markup and looks stalled.

### 5.2 Novelty and public disclosure

- **UK:** the prior art is "all matter" made available to the public before the
  filing date (s.2(2)). The only exceptions are a 6-month window for disclosure
  in breach of confidence or at a recognised international exhibition (s.2(4)).
  Publishing your own code is not an exception. The EPO rule (Art 55) is the
  same. No reform of this is pending as far as I could find.
- **USA:** one year from the inventor's own disclosure (35 U.S.C. 102(b)(1)). An
  internet publication counts as a "printed publication" if people in the field
  could find it with reasonable diligence (MPEP 2128). A public GitHub repo and
  an npm package almost certainly qualify.
- **Other 12-month grace countries:** Japan (must be claimed), Korea, Canada,
  Australia. Confirm each before relying on it.
- **The upside of having published:** Krate's public history is prior art
  against anyone else too. Vercel cannot validly patent something Krate published
  first. Git history, npm timestamps and the Wayback Machine are the evidence, so
  keep them intact. In effect Krate has already made a defensive publication of
  everything on `dev`.

### 5.3 Routes, timelines and costs

Official fees are current as of the sources. Attorney costs are marketing-page
ranges and vary a lot; get quotes.

| Route | Official fees | Typical attorney cost | Time |
|---|---|---|---|
| **UK IPO** | £75 filing + £200 search + £130 examination = £405 (online, from 1 April 2026) | £3,000 to £10,000 to draft a software case; £10,000 to £20,000 plus VAT to grant for a complex one | Search within about 6 months of request; publication at 18 months; grant often takes years |
| **EPO** | About €5,600 to grant before renewals and validation (filing €135, search €1,595, examination €2,010, designation €720, grant €1,135) | Usually well above a UK-only case (*total unverified*) | Typically 3 to 5 years (*unverified*) |
| **US provisional** | $65 micro entity, $130 small entity, $325 full | About $2,000 to $6,000 for a software case | Not examined. Holds a date for 12 months and allows "patent pending" |
| **US non-provisional** | Micro entity: $400 filing, search and examination, plus $258 issue. Small entity: $800 plus $516 | About $8,000 to $16,000 to file; an illustrative total to grant is around $17,000 | Typically 2 to 3 years (*unverified*) |
| **PCT (international)** | WIPO filing fee CHF 1,330 plus receiving and search office fees | Adds a layer of cost; national fees follow at about 30 months | Defers the country decision |

Practical points for a UK applicant:

- A US provisional is the only step that fits Krate's situation: cheap, quick,
  and it preserves the option for the features still inside their 12 months.
- **Micro entity** status needs: small-entity status, no more than four previous
  applications, and gross income under the limit (reported as $262,380 from 15
  September 2026; confirm on the USPTO page).
- **US counsel is now mandatory.** Since 20 July 2026 foreign-domiciled patent
  applicants must be represented by a registered US practitioner (91 FR 13510).
  A self-filed provisional can still get a filing date, but later papers will not
  be accepted without one.
- A UK resident may file abroad first. The Patents Act s.23 restriction only
  covers military technology and information prejudicial to national security or
  public safety, so it does not apply to a web framework.
- **A provisional only protects what it actually describes.** A thin one filed
  without an attorney can turn out to be worthless when it matters.
- **For future inventions that are not yet public,** a UK application filed
  before publishing gives a priority date for 12 months, during which foreign
  filings can follow. That keeps UK, European and US options all open at low
  initial cost.

### 5.4 Enforcement in practice

- **Cost.** UK Patents Court actions typically cost each side roughly £750,000
  to £1.25 million (2024 guide). The Intellectual Property Enterprise Court caps
  recoverable costs at £60,000 and damages at £500,000, which makes it usable for
  small claimants but only for UK infringement. In the US, the median cost with
  $1 million to $10 million at stake is about $600,000 through discovery and $1
  million through trial (AIPLA 2025, via IPWatchdog).
- **Where the defendant is.** Vercel and its peers are US companies. A UK patent
  only covers acts in the UK. Realistically this means a US patent and a US
  lawsuit.
- **Validity challenges.** A large defendant will try to invalidate the patent
  at the Patent Trial and Appeal Board (inter partes review). Defending one costs
  a patent owner a reported $250,000 to $500,000 (*single secondary source*).
  Institution rates have fallen in 2026, which helps patent owners somewhat.
- **Track record.** A PwC study of 1995 to 2014 US cases found individual
  inventors won 18% of the time (old data). I found no case of a web framework or
  build-tool author enforcing a patent against a competitor.
- **Design-around.** Software claims that survive examination are usually
  narrow. A competitor with a compiler team can implement the same idea a
  different way.
- **Who the opponents are.** Cloudflare fought a patent assertion entity (Sable)
  to a jury verdict of non-infringement and invalidity in 2024 and then had it
  dedicate its patents to the public. These companies do not settle to make small
  claimants go away.

### 5.5 How Apache-2.0 interacts with a patent

Section 3 of the licence in this repo says each Contributor grants "a perpetual,
worldwide, non-exclusive, no-charge, royalty-free, irrevocable ... patent
license" covering the claims "necessarily infringed by their Contribution(s)
alone or by combination of their Contribution(s) with the Work". It ends for a
licensee only if that licensee sues alleging the Work infringes a patent.

What that means (my reading; confirm with a lawyer):

- If Ishaaq patented something already in Krate, **everyone using Krate's code
  under Apache-2.0 would be licensed**, including Vercel if it forked or embedded
  Krate. Versions already released stay licensed forever.
- The patent could still be asserted against someone who **implements the same
  mechanism in their own code** without using Krate's. That is the realistic
  scenario for a large competitor, so a patent is not pointless, just narrow.
- The retaliation clause is a small shield in the other direction: a company
  that uses Krate and sues over Krate loses its own patent licences under the
  licence.
- MIT has no express patent grant. Apache-2.0 is the better permissive choice
  here and nothing about it needs changing for patent reasons.

### 5.6 Reasons to hold a patent other than suing

- **Investors** sometimes value "patent pending" on a pitch. A US provisional is
  the cheapest way to say it honestly.
- **Patent Box** (10% corporation tax on profits from patented products instead
  of 25%) needs a granted qualifying patent and a UK company with profits from
  it. A US-only patent would probably not qualify (*general knowledge; confirm*),
  and UK or EPO patents are closed off for what is already public.
- **Defence.** A small portfolio gives something to trade if a competitor ever
  asserts its own patents. For a solo project this is theoretical.

## 6. Alternatives compared

| Option | Stops | Does not stop | Cost | Fit for Krate |
|---|---|---|---|---|
| **Copyright** (automatic) | Copying the code or docs outside the licence terms | Reimplementing the ideas, APIs or architecture | Free in the UK. US registration is $65 and is needed before suing over a US work and for statutory damages | Already in place. Its value depends on the licence chosen. |
| **Licence: stay Apache-2.0** | Stripping attribution (NOTICE); patent ambush by contributors | Anyone forking, hosting or selling it | Free | Maximises adoption, which is the scarce thing at this stage. |
| **Licence: AGPL-3.0** | Proprietary forks and closed hosted modifications | Use by anyone willing to publish changes; reimplementation | Free, but costs adoption | Poor fit for the core. See 6.1. |
| **Licence: source-available (FSL, BSL, Elastic)** | Competing commercial use or hosting for a period | Reimplementation; use after the conversion date | Free, but not open source, with community cost | Reasonable for separate commercial products, not the framework. |
| **Dual licensing or open core** | Free-riding on the paid parts | Use of the open part | Needs full ownership of the code | Already the direction (UI Pro, Studio). |
| **Trade mark** | Others using the Krate name or logo for a competing or lookalike product, fork or hosting service | Forking under a different name | £265 UK for two classes; about €900 EU; $700 US plus a US attorney | High value for the money. Do it. |
| **CLA** | Being unable to relicense or dual-license later | Nothing external | Free (CLA Assistant bot) | Do it now while there is one outside contributor. |
| **Closed or hosted parts** | Copying of anything never published | Anything shipped to a browser can be read | Free | The real commercial moat. |
| **Patent** | Independent implementations of a specific claimed mechanism, in the country of grant | Everything else; licensed users of Krate's own code | $2,000 to $6,000 to hold a US date; $20,000 or more to grant; six or seven figures to enforce | Low value for the money. Optional. |
| **Speed, brand, community** | Being out-executed | Nothing legally | Time | What actually decides this. |

### 6.1 Licence choice

**What Apache-2.0 already gives.** A patent grant from every contributor, patent
retaliation, mandatory NOTICE retention, and section 6: "This License does not
grant permission to use the trade names, trademarks, service marks, or product
names of the Licensor". That last point is why a trade mark works alongside an
open licence.

**AGPL-3.0.** Requires anyone who modifies the software and lets users interact
with it over a network to offer those users the source. Large companies avoid it:
Google's published policy says "Do not attempt to check AGPL-licensed code into
google3 or use it in a Google product in any way." For a framework there is a
specific trap. A compiler's output is not normally covered by the compiler's
licence, but output that contains copies of the program is (the FSF's Bison
example). Krate copies its runtime into every built site, so an AGPL runtime
would put obligations on every user's website unless the licence carried an
explicit exception (*my inference from the GNU FAQ, not a ruling*). That would
deter exactly the people Krate needs, while a company that only wants the ideas
is unaffected.

**Source-available licences.** The Functional Source License (Sentry, 2023) lets
people do anything "except undermine its producer" and converts to Apache-2.0 or
MIT after two years. The Business Source License (MariaDB, HashiCorp) restricts
production use and converts after up to four years. The SSPL and Elastic License
target hosting as a service. None is open source by the OSI's definition.

**What happened to projects that switched.**

- HashiCorp moved Terraform to BSL in August 2023. The community forked it as
  OpenTofu within weeks under the Linux Foundation. IBM completed its acquisition
  of HashiCorp in February 2025.
- Elastic left open source in 2021; AWS forked it as OpenSearch. Elastic added
  AGPL back in August 2024.
- Redis moved to source-available licences in March 2024; Valkey forked under BSD
  with AWS, Google and Oracle behind it. Redis added AGPLv3 in May 2025, and the
  fork did not go away.
- Sentry, CockroachDB and Liquibase have all moved to source-available terms with
  mixed community reaction.

The pattern: relicensing works for companies whose product is an established
server others resell as a service. It tends to trigger a well-funded fork if the
project is popular, and it slows adoption if the project is not yet popular. A
young framework competing with MIT-licensed Next.js, Astro and SvelteKit would
mostly feel the second effect.

**Relicensing mechanics.** The Apache-2.0 grant is "perpetual ... irrevocable",
so every released version stays Apache-2.0 for everyone who has it. Future
versions can carry a different licence only if the owner holds the rights to all
the code. Under section 5 an outside contribution arrives "under the terms and
conditions of this License, without any additional terms", and the contributor
keeps their copyright. So today, moving `@krate/auth` or the contributed CLI
features to another licence, or selling them under commercial terms beyond what
Apache allows, needs that contributor's agreement.

### 6.2 What copyright does not cover

- **APIs, languages and functionality.** In *SAS Institute v World Programming*
  (CJEU C-406/10; Court of Appeal [2013] EWCA Civ 1482) the functionality of a
  program, its programming language and its data file formats were held not to
  be protected by copyright. In *Google v Oracle* (2021) the US Supreme Court
  held Google's reuse of the Java API declarations was fair use. A competitor may
  lawfully build something that works like Krate and accepts the same code.
- **It has already happened to Next.js.** In February 2026 Cloudflare published
  vinext, a reimplementation of the Next.js API surface on Vite written with AI
  assistance "in under a week" for about $1,100 in API costs, MIT-licensed and
  "written from scratch". Vercel's reported response was to disclose security
  bugs in it and publish a migration guide. No legal action was found. If Vercel
  cannot stop this with its resources and its MIT licence, a licence change or a
  patent will not stop it for Krate.
- **AI-assisted code.** Copyright needs human authorship. In the UK the
  government's March 2026 report still prefers repealing the special protection
  for purely computer-generated works (CDPA s.9(3)), while AI-assisted work
  reflecting human creativity stays protected. The US Copyright Office takes a
  human-authorship position too (*not extracted from the source during this
  research*). Where large parts of a codebase are generated with little human
  shaping, copyright in those parts is weaker, and so is any licence built on it.
  This is another reason not to rest the whole strategy on licence terms.

### 6.3 Trade mark

- **Why it matters most.** A trade mark is the one right that survives an open
  licence and that large companies respect. It does not stop a fork, but the fork
  cannot be called Krate, cannot use the logo, and cannot offer "Krate Cloud".
  Elastic's trade mark suit against AWS ended in 2022 with AWS agreeing to stop
  using "Elasticsearch" in service and project names.
- **UK cost and process.** £205 online for one class plus £60 per extra class
  from 1 April 2026, so £265 for class 9 (downloadable software) and class 42
  (software as a service, software development). Examination in 2 to 3 weeks, a
  2-month opposition period, and registration about 2 weeks after that if
  unopposed. Lasts 10 years, renewable.
- **Abroad.** EUIPO: €850 for one class, €50 for the second. USPTO: $350 per
  class, and foreign applicants must use a US-licensed attorney. The Madrid
  Protocol can extend a UK mark abroad, but for 5 years the international
  registration depends on the UK base mark surviving.
- **The name is not clear.** Findings from web searches, not a register search:
  - Another "Krate" (github.com/incyashraj/krate, krate.tech) by a solo
    developer: an open-source Rust and WebAssembly runtime plus AI app maker
    that packages an app into a single `.krate` file. Its GitHub repo was
    created on 2026-04-20, four months **before** this repo went public, and it
    is at v0.6.2 with 29 stars. It also ships a product called "Krate Studio"
    (Business Source License 1.1) and has announced a "Krate Cloud" for
    publishing and updates, described by its maker as "not built yet". Same
    word, earlier public use, close to Krate Native in subject matter, and the
    same "Studio" product name as the private `studio` repo here. No trade mark
    symbol, company or filing was found on its pages. Its site also mentions
    krate.com and KrateSoft as other unrelated users of the name.
  - CRATEDB and CRATE.IO are registered in the US in classes 9 and 42 (Crate.io
    Inc). They sound identical to "Krate".
  - Krateo (a Kubernetes platform) and the Rust crates ecosystem use similar
    names.
  - No exact KRATE registration in classes 9 or 42 turned up, but the UK IPO,
    EUIPO and USPTO registers were not searched directly.
- **What follows.** Registration is uncertain until a proper clearance search is
  done. If the name is registrable, file before someone else does. If it is not,
  it is far cheaper to learn that now than after the brand is established. A
  distinctive logo mark may be registrable even if the word alone is contested.
- **Brand hygiene.** The site lives on `krate.js.org`, a subdomain granted by the
  js.org project and not owned by Krate. Owning a domain, the npm scope and the
  GitHub organisation, and publishing a short trade mark policy (the Model
  Trademark Guidelines are a free template), all strengthen the position. The
  Rust Foundation's 2023 draft policy shows that heavy-handed wording upsets a
  community, so keep it short and permissive about honest references.
- **Who owns it.** The applicant should be the person or company that will own
  the business. Changing owner later is possible but is extra paperwork.

### 6.4 Contributor terms

- A **DCO** (sign-off line) only certifies the contributor's right to contribute.
  It does not allow relicensing.
- A **CLA** is a contract. A licence-style CLA (the Apache ICLA model) gives the
  project a broad licence, including the right to sublicense, while the
  contributor keeps ownership. An assignment-style CLA transfers ownership.
  MongoDB relied on its CLA to move to the SSPL.
- For Krate a licence-style CLA is enough for dual licensing and is the least
  off-putting to contributors. Ask the existing contributor to sign one covering
  past contributions too.

### 6.5 Closed parts, hosting and trade secrets

- UK law protects information that is secret, commercially valuable because it is
  secret, and subject to reasonable steps to keep it so (Trade Secrets
  (Enforcement, etc.) Regulations 2018, plus the common law of confidence).
  Anything published or shipped to a browser is not secret.
- This is the model most successful framework companies use: Laravel (free
  framework, paid Forge, Vapor, Cloud, Nova), Vercel (MIT Next.js, paid
  platform), Sidekiq (open core plus paid tiers; *not verified here*).
- A caution from January 2026: Tailwind Labs cut most of its engineering team
  after revenue fell "close to 80%", which its founder attributed to AI tools
  reducing docs traffic that used to lead people to the paid products. A paid
  add-on that depends on documentation visits is fragile. A hosted service, a
  licensed desktop product (Studio) or components behind a licence key (the
  tldraw model since 2025) are harder to bypass.

### 6.6 Speed and community

At 3 stars and 2 forks the present risk is obscurity, not theft. A large company
copies a framework's ideas once they are proven popular, and by then the
defences that matter are the brand, the migration path, the ecosystem and being
several releases ahead. Krate's release cadence is already its strongest asset.
Publishing early also blocks others from patenting the same ideas.

## 7. Recommendation

### Do now (next few weeks)

1. **Keep unpublished inventions unpublished until a filing decision is made.**
   For Studio, UI Pro and any new compiler mechanism not yet on the public repo,
   decide first, push second. Be selective: this only matters for something that
   would sit in Tier A above.
2. **Get a trade mark clearance search and file a UK application** for KRATE in
   classes 9 and 42 if it is clear (£265 in fees). Consider a logo mark as well.
   *Consult a trade mark attorney*: the other "Krate" and the CRATE marks make
   this a real question, and a fixed-fee search and filing is typically a few
   hundred pounds.
3. **Add a CLA and get the existing outside contributor to sign it** for past and
   future contributions. Add contribution terms to `CONTRIBUTING.md`.
4. **Decide who owns Krate.** Either Ishaaq personally or a company. Make the
   `LICENSE` appendix and `NOTICE` name that owner consistently. *An IP solicitor
   can do this alongside the CLA wording.*
5. **Keep the paid products closed** under a commercial licence, and keep their
   repos private.
6. **Tidy the public record:** fix the `@krate/3d` npm `latest` tag pointing at
   an MIT-labelled placeholder, add a one-page trade mark policy, and keep git
   history and npm publish dates intact as evidence of who published what first.

### Do soon (one to six months)

7. **Book one conversation with a UK patent attorney** (many offer a free first
   meeting) with the Tier A list from section 4. Ask three things: is any of it
   worth a US provisional before its deadline; is Google's US 12,411,698 or
   anything else a freedom-to-operate concern; and what a file-before-publish
   routine should look like for future work. My own view is that a US provisional
   is only worth its $2,000 to $6,000 if Krate is about to raise investment or
   one mechanism becomes a headline selling point. Otherwise skip it.
8. **Adopt file-first for genuinely new mechanisms from here on.** A UK
   application before publication keeps UK, European and US rights open for 12
   months.
9. **Choose the licence strategy deliberately and write it down.** My
   recommendation: keep the framework Apache-2.0, and put any hosting platform,
   Studio and UI Pro under commercial or source-available terms. Revisit only if
   a company starts selling hosted Krate.
10. **File foreign trade marks within 6 months of the UK filing** if the UK
    application goes through cleanly. The US first, since that is where the
    likely copycats are.
11. **Consider US copyright registration** of a release ($65) once there is
    meaningful US usage. It is a precondition for some US remedies.

### Not worth it

- **UK or European patents on anything already public.** Not available.
- **Patenting in order to sue Vercel.** The enforcement cost is hundreds of times
  the filing cost, the claims would be narrow, and users of Krate's own code are
  already licensed.
- **Switching the core to AGPL, SSPL or BSL now.** It would cost adoption and
  would not stop a reimplementation.
- **Open Invention Network membership.** Its cross-licence is built around a
  Linux package list; coverage of npm packages or web frameworks is unverified.
- **Registered designs for the logo, or moving to a foundation,** at this size.
  A foundation would also mean giving up control of the trade mark.

### Where professional advice is needed

| Question | Who |
|---|---|
| Is any Tier A mechanism patentable in the US, and is a provisional worth filing? | UK patent attorney (CIPA member) working with a US associate |
| Does any third-party patent, such as Google's US 12,411,698, affect Krate? | Patent attorney (freedom-to-operate opinion) |
| Is KRATE registrable given the other "Krate" and the CRATE marks? Which classes and wording? | Trade mark attorney (CITMA member) |
| CLA wording, copyright ownership, company versus personal ownership, commercial licence terms for UI Pro and Studio | IP solicitor |
| Patent Box and tax treatment of IP | Accountant or tax adviser |

The British Library Business & IP Centre network and CIPA's clinics have
historically offered free initial IP advice sessions (*from general knowledge;
check current availability*). The UK IPO's part-funded IP Audit scheme may still
be running (*unverified*).

## 8. Limits of this research

- Prior-art notes are a first pass from ecosystem knowledge and a handful of
  searches. No patent database search was completed; Google Patents and Justia
  could not be read by the tooling.
- The trade mark findings come from web search and aggregator sites, not the
  official registers.
- Several figures are from law-firm marketing pages or secondary reporting and
  are marked as such. Fee schedules change every year.
- The feature dates are git commit dates on `origin/dev`, not verified push or
  npm publish times.
- Some case-law points (the status of the old UK "signposts", *Thaler*, the US
  Copyright Office AI report, EPO timelines and total costs) are from general
  knowledge or secondary sources and were not checked against the primary text.

## 9. Sources

Patent law and practice

- Patents Act 1977 s.1: https://www.legislation.gov.uk/ukpga/1977/37/section/1
- Patents Act 1977 s.2: https://www.legislation.gov.uk/ukpga/1977/37/section/2
- *Emotional Perception AI v Comptroller-General* [2026] UKSC 3, press summary: https://caselaw.nationalarchives.gov.uk/uksc/2026/3/press-summary
- UK IPO practice notice after the judgment: https://www.gov.uk/government/publications/search-and-examination-of-uk-patent-applications-under-the-patents-act-1977-as-amended
- Commentary on the practice notice: https://www.mondaq.com/uk-ipo-issues-new-guidance-on-computer-implemented-inventions/1817896
- EPO Guidelines G-II 3.6.1: https://www.epo.org/en/legal/guidelines-epc/2026/g_ii_3_6_1.html
- EPO Guidelines G-II 3.6.2: https://www.epo.org/en/legal/guidelines-epc/2026/g_ii_3_6_2.html
- EPO Guidelines G-VII 5.4: https://www.epo.org/en/legal/guidelines-epc/2025/g_vii_5_4.html
- T 1539/09: https://epo.org/en/node/618919
- T 1105/17: https://www.epo.org/de/node/657073
- EPC Art 55: https://www.epo.org/en/legal/epc/2020/a55.html
- MPEP 2153 (US grace period): https://www.uspto.gov/web/offices/pac/mpep/s2153.html
- MPEP 2128 (internet publications): https://www.uspto.gov/web/offices/pac/mpep/s2128.html
- GitHub repo as prior art, proof of date: https://www.jonesday.com/en/insights/2024/01/undated-screenshot-insufficient-to-prove-public-accessibility-of-github-repository
- Grace periods compared: https://link.epo.org/web/law-practice/harmonisation/group_b_plus_comparative_analysis_2023
- UK grace-period study (2015): https://assets.publishing.service.gov.uk/media/5a81b490e5274a2e87dbf125/Patent-Grace-Periods.pdf
- Manual of Patent Practice s.23: https://www.gov.uk/guidance/manual-of-patent-practice-mopp/section-23-restrictions-on-applications-abroad-by-united-kingdom-residents
- USPTO eligibility guidance update: https://www.uspto.gov/subscription-center/2025/uspto-updates-subject-matter-eligibility-guidance-mpep
- PERA status: https://ipwatchdog.com/2026/11/19/pera-where-patent-law-and-healthcare-issues-collide/

Fees and costs

- UK IPO fees from 1 April 2026: https://www.gov.uk/government/publications/intellectual-property-office-new-fees-from-1-april-2026/new-fees-from-1-april-2026-for-designs-trade-marks-and-patents
- UK patent timeline: https://www.gov.uk/government/publications/patent-grant-timeline/patent-grant-timeline
- UK attorney cost ranges: https://www.murgitroyd.com/insights/patents/costs-of-applying-for-maintaining-patent-uk
- EPO fees from 1 April 2026: https://www.fr.com/news-insights/articles/european-patent-officeto-increase-fees-on-april-1-2026/
- USPTO fee schedule: https://www.uspto.gov/learning-and-resources/fees-and-payment/uspto-fee-schedule
- USPTO micro entity: https://www.uspto.gov/patents/laws/micro-entity-status
- USPTO US-counsel rule for foreign patent applicants: https://www.uspto.gov/patents/apply/us-counsel-rule-patent-applications-and-patents
- US attorney cost ranges: https://www.bitlaw.com/guidance/patent/what-does-a-patent-application-cost.html
- WIPO PCT fees: https://www.wipo.int/en/web/pct-system/fees
- UK litigation costs: https://www.twobirds.com/-/media/new-website-content/microsites/patent-hub/country-comparison-tool/uk---q,-a-,a.pdf
- IPEC caps: https://www.lewissilkin.com/insights/2022/07/25/ip-litigation-in-the-uk-ipec-scale-costs-increased-102htjt
- US litigation costs (AIPLA 2025 via IPWatchdog): https://ipwatchdog.com/2026/10/01/the-true-cost-of-patent-infringement-litigation-enforcement-and-defense-in-a-complex-market/
- IPR institution rates: https://ipwatchdog.com/2026/04/08/uspto-stats-show-ipr-institution-rate-plummeted/
- Individual inventor win rates (PwC): https://www.iam-media.com/article/pwcs-annual-litigation-report-shows-just-how-stacked-the-us-patent-system-against-the-small-inventor
- Patent Box: https://www.gov.uk/guidance/corporation-tax-the-patent-box
- UK IP insurance: https://www.gov.uk/guidance/intellectual-property-insurance

Prior art and patents in the field

- Google US 12,411,698 B2: https://patents.google.com/patent/US12411698
- Islands architecture: https://docs.astro.build/en/concepts/islands and https://jasonformat.com/islands-architecture
- Qwik resumability: https://qwik.dev/docs/concepts/resumable/
- Astro Server Islands: https://astro.build/blog/astro-4120/
- Next.js 16 (Cache Components, PPR): https://nextjs.org/blog/next-16
- Edge Side Includes: https://www.w3.org/TR/esi-lang/
- `SOURCE_DATE_EPOCH`: https://reproducible-builds.org/docs/source-date-epoch/
- Chrome guidance on `:has()` state styling: https://developer.chrome.com/docs/modern-web-guidance/guides/css/child-state-based-styling
- Vue `v-bind()` in CSS: https://vuejs.org/api/sfc-css-features.html
- MistCSS: https://github.com/typicode/mistcss
- gltfjsx: https://github.com/pmndrs/gltfjsx
- Tauri capabilities: https://v2.tauri.app/security/capabilities/
- Vercel patent listing (CB Insights): https://www.cbinsights.com/company/vercel
- Cloudflare v Sable: https://blog.cloudflare.com/cloudflare-defeats-patent-troll-sable-at-trial

Licensing, copyright and trade marks

- Apache License 2.0: https://www.apache.org/licenses/LICENSE-2.0
- Apache licence FAQ: https://www.apache.org/foundation/license-faq.html
- Google AGPL policy: https://opensource.google/documentation/reference/using/agpl-policy
- GNU licence FAQ (program output, Bison): https://www.gnu.org/licenses/gpl-faq.html
- Functional Source License: https://fsl.software/
- Sentry on the FSL: https://blog.sentry.io/introducing-the-functional-source-license-freedom-without-free-riding
- OSI on the SSPL: https://opensource.org/?p=19727
- OpenTofu after the HashiCorp change: https://www.techtarget.com/it-infrastructure/news/366610212/OpenTofu-OpenBao-reach-milestones-post-HashiCorp-BSL
- Elastic and AWS trade mark settlement: https://www.theregister.com/2022/02/17/elastic_amazon_trademark/
- Elastic adds AGPL: https://www.businesswire.com/news/home/20240829537786/en/Elastic-Announces-Open-Source-License-for-Elasticsearch-and-Kibana-Source-Code
- Redis adds AGPL: https://www.theregister.com/2025/05/01/redis_returns_to_open_source/
- CockroachDB licence change: https://www.cockroachlabs.com/blog/oss-relicensing-cockroachdb/
- Liquibase FSL: https://www.liquibase.com/blog/liquibase-community-for-the-future-fsl
- Cloudflare vinext: https://blog.cloudflare.com/vinext/ and https://github.com/cloudflare/vinext
- Vercel's response to vinext (secondary): https://awesomeagents.ai/news/vercel-finds-seven-vulnerabilities-cloudflare-vinext-vibe-coded/
- Cloudflare acquires Astro: https://www.cloudflare.com/press/press-releases/2026/cloudflare-acquires-astro-to-accelerate-the-future-of-high-performance-web-development/
- Bun joins Anthropic: https://bun.sh/blog/bun-joins-anthropic
- NuxtLabs joins Vercel: https://vercel.com/blog/nuxtlabs-joins-vercel
- tldraw licence keys: https://tldraw.dev/sdk-features/license-key
- React relicensing (2017): https://engineering.fb.com/2017/09/22/web/relicensing-react-jest-flow-and-immutable-js/
- CLAs and DCOs: https://ospo.docs.cern.ch/recommendations/CLAs-and-DCOs
- *Google v Oracle* summary: https://www.copyright.gov/fair-use/summaries/google-llc-oracle-am-inc-2021.pdf
- *SAS Institute v World Programming* [2013] EWCA Civ 1482: https://caselaw.nationalarchives.gov.uk/ewca/civ/2013/1482
- UK report on copyright and AI (March 2026): https://www.gov.uk/government/publications/report-and-impact-assessment-on-copyright-and-artificial-intelligence/report-on-copyright-and-artificial-intelligence
- US Copyright Office on AI: https://www.copyright.gov/ai/
- UK copyright basics: https://www.gov.uk/copyright
- US copyright registration fees: https://www.copyright.gov/about/fees.html
- UK trade mark application and fees: https://www.gov.uk/government/publications/application-to-register-a-trade-mark
- UK trade mark timeline: https://www.gov.uk/how-to-register-a-trade-mark/after-you-apply
- EUIPO fees: https://www.euipo.europa.eu/en/trade-marks/before-applying/fees-payments
- USPTO trade mark fees: https://www.uspto.gov/trademarks/fees-payment-information/summary-2025-trademark-fee-changes
- The other "Krate": https://www.producthunt.com/products/krate-3 and https://github.com/incyashraj/krate/releases
- CRATEDB US registration: https://markinton.com/trademark/cratedb-88274123
- Krateo: https://github.com/krateoplatformops/krateo
- Model Trademark Guidelines: https://static.fsf.org/nosvn/licensing/2020/ModelTrademarkGuidelinesv1.0.pdf
- Rust trade mark policy feedback: https://blog.rust-lang.org/inside-rust/2023/04/12/trademark-policy-draft-feedback/
- Linux Foundation on trade marks: https://www.linuxfoundation.org/blog/open-source-communities-and-trademarks-a-reprise
- Trade Secrets Regulations 2018: https://legislation.gov.uk/uksi/2018/597/made
- Tailwind Labs layoffs: https://www.devclass.com/ai-ml/2026/01/08/tailwind-labs-lays-off-75-percent-of-its-engineers-thanks-to-brutal-impact-of-ai/4079571
