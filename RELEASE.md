# Releasing Krate

This is the release contract for the compiler and the publishable JS packages.
It covers starting a release, versioning, dist-tags, deprecation, rollback, and
the checks that must pass before anything is published.

## Starting a release

1. Put the version at the top of `CHANGELOG.md` (`## 0.7.0 (2026-01-31)`) and merge
   it. Its text becomes the release page.
2. Start the workflow on the branch, from Actions, Release, Run workflow, or with

   ```sh
   gh workflow run release.yml --ref dev
   ```

The top heading of the changelog is the version: there is no other place to set it.
A release starts only from `dev` or `main`, and stops before it builds anything when
the version has a tag or a package on npm already.

It builds the seven platform packages, waits for CI on the commit, installs and runs
the packages, and publishes them. When npm serves all of them it makes the tag
`v<version>` and the release page, and then installs the version from npm. The tag is
last, so a release that fails before it publishes leaves nothing behind. Pushing a tag
starts nothing. The run's summary says what was released, or what failed and why.

GitHub shows the Run workflow button only when `release.yml` on the default branch
has a `workflow_dispatch` trigger. The command works without it.

## Versioning

Krate uses semantic versioning for the compiler and all publishable packages:

- **major**: a change that breaks a documented API, config key, diagnostic
  contract, or output shape.
- **minor**: new features and opt-in behavior. Existing projects must keep
  building.
- **patch**: fixes, documentation, and internal changes with no intended
  behavior change.

Pre-releases use `x.y.z-alpha.N`, `x.y.z-beta.N`, or `x.y.z-rc.N`. The
dist-tag is the first prerelease identifier (`alpha`, `beta`, or `rc`). The compatibility matrix in
`packages/web/src/data/compat-matrix.json` is the source of truth for what a
release claims; do not publish a release that leaves a roadmap row `planned`.

## Dist-tags

- `alpha`, `beta`, and `rc` are prerelease dist-tags; the release workflow
  derives the tag from the version.
- `latest` is the stable channel.
- `latest` moves only after the full release verification below passes.
- A package is published after the packages it depends on, and `@krate/core` alone at
  the end, when its platform packages are there (`scripts/publish-packages.mjs`).

The workflow derives the tag with `scripts/release-plan.mjs` before it builds
anything. A pre-release identifier must start with a letter (`1.0.0-1` is
rejected: npm cannot use `1` as a tag). A stable version lower than the version
npm serves as `latest` (a patch for an older line) is published as
`latest-<major>.<minor>` so `latest` never moves backwards.

If a release fails before it publishes, fix the cause and start another one: the
version is still free. If it fails part way through publishing, re-run the failed jobs
of that run, because a release is of one commit. On a repeat of that live
release, the tarball smoke test can skip a version already on npm. First
attempts and dry runs still require an unpublished version.
`scripts/publish-packages.mjs` skips every package version already on npm and
publishes the rest. A skipped package is whatever the earlier run uploaded; if
that upload was wrong, publish a new version instead.

## Trusted publishing

The release workflow publishes with npm trusted publishing: the job's GitHub
OIDC token (`permissions: id-token: write`) is exchanged for a short-lived
npm token, so no long-lived token has to be rotated, and every version gets a
provenance statement. On npmjs.com, each package trusts the GitHub Actions
workflow `release.yml` of `kratejs/krate` (`trustedPublisher` in
`scripts/release-packages.mjs`). npm stops accepting direct publishes with a
granular access token in January 2027; until a package trusts the workflow,
`pnpm publish` falls back to the `NPM_TOKEN` secret.

Trusted publishing cannot create a package. When a release adds one, publish
it once by hand before the release, from a machine logged in to npm with an
account that can publish `@krate` packages and has 2FA on (npm 11.15.0 or
later):

```sh
npm login
node scripts/npm-trust.mjs --dry-run      # what it would do
node scripts/npm-trust.mjs <new-package>  # or no names: every package
```

npm asks for two-factor authentication on the first call: the script gives
that call the terminal, so open the URL it prints (or enter a code), and npm
lets the following calls through for a few minutes. `--otp <code>` passes an
authenticator code instead. `npm trust` does not accept an access token that
bypasses 2FA; if your npm login is one, `npm logout` and `npm login` again.

For a package that is not on npm, the script publishes a deprecated placeholder
(`0.0.0-bootstrap.0`, no code), then runs `npm trust github` for every
package that does not trust the workflow yet. Packages already set up are
skipped, so it can be re-run. npm makes a package's first version `latest`, so
the placeholder stays `latest` until the first stable release moves it.

The workflow's `Version` job runs
`node scripts/publish-packages.mjs --check-registered <version>`, which fails before any
build when a package is not on npm yet and prints the command above, or when one has the
version already, and
`publish-packages.mjs` itself refuses to publish anything while a package in
its list is missing, so a release never stops half published.
`check-release` fails when the workflow loses `id-token: write` or the check,
or a package's `repository.url` stops naming `kratejs/krate` (provenance is
rejected otherwise).

Scaffolded projects (`create-krate-app`, `create-krate-docs`) pin every `@krate/*`
dependency to the scaffolder's own version: `^x.y.z` for a stable release, the
exact version for a prerelease. The templates carry a `__KRATE_VERSION__`
placeholder that `scripts/check-version.mjs` requires.

`node scripts/set-version.mjs <version>` updates every publishable manifest,
the platform optional dependencies, and the runtime peer range. Run
`node scripts/check-version.mjs` after it; both CI and the release
workflow run it.

## Native module tags

An app with Go host code requires `github.com/kratejs/krate/packages/native` in its
`go.mod`, at the version of its compiler (`v<version>`). Go resolves a module in a
subdirectory by the tag `packages/native/v<version>`; without it `go get` cannot
find the version. Apps without Go code need no module and no Go.

The release workflow creates the tag. Its "Tag the release" step, after publishing, runs

```sh
node scripts/go-module-tag.mjs packages/native "v<version>" --expect "$GITHUB_SHA"
```

which tags the commit `v<version>` points to as `packages/native/v<version>` and
pushes it. Every release gets one, prereleases included. The step is safe to
re-run:

- a tag already on that commit is left alone and the step passes;
- a tag on any other commit fails the step with both commits in the message. The
  script never force-pushes, moves or deletes a tag: find out which commit is the
  release, and if the tag is wrong, a maintainer deletes it on purpose and re-runs
  the job.

The last job, "Install it from npm", runs
`go list -m github.com/kratejs/krate/packages/native@v<version>` with
`GOPROXY=direct` and fails unless it resolves to the release commit.

To backfill a release that has no tag (0.5.0 has none; 0.5.1's was pushed by hand),
from a clone with the release tags fetched:

```sh
git fetch origin --tags
node scripts/go-module-tag.mjs packages/native v0.5.0 --dry-run   # check, print the commit
node scripts/go-module-tag.mjs packages/native v0.5.0             # tag and push
GOPROXY=direct go list -m github.com/kratejs/krate/packages/native@v0.5.0
```

By hand, the same is `git tag packages/native/v0.5.0 'v0.5.0^{commit}'` and
`git push origin refs/tags/packages/native/v0.5.0` (never `--force`).

## Deprecation policy

- Announce a deprecation in the docs and release notes at least one minor
  release before removal.
- Keep the old behavior working for at least one minor release, with a warning
  or diagnostic when available.
- Never remove a config key, runtime export, or supported pattern in a patch.
- A diagnostic code is stable. If behavior changes, keep the code and update its
  explanation rather than reusing the code for a different problem.

## Migration backup and rollback

The Next.js migrator (`krate migrate nextjs`) is an early migration command and
implements this policy. It remains conservative: it reports manual work rather
than rewriting patterns it cannot prove safe. The policy is:

- Take a user-visible backup (or require a clean git worktree) before writing.
- Write changes atomically and support `--dry-run`.
- Leave every original file recoverable until the migration completes.
- A failed migration restores the backup; a successful migration can be undone
  with `krate migrate rollback <backup-dir>` or git.

For a release, rollback is:

1. Restore the previous published dist-tag (npm `dist-tag add`) or pin the
   previous package version.
2. Reinstall the previous compiler binary or use the previous platform package.
3. Rebuild from the same source. Builds are deterministic, so a clean rebuild
   with the prior compiler reproduces the prior output.
4. If source changes were made, restore the project from git or the user's
   backup. Krate does not write backups during a normal build.

## Release verification

The release workflow does not re-run the test suites. Its `CI on this commit` job
requires a passed `Rust CI` run (a push to `dev` or a manual dispatch) of the exact
commit. A merge passes at once when its pull request passed with the same files. It waits while that run is in progress, starts one when the commit has none and
is still the head of the branch, and stops the release as soon as a job of it fails. A job whose
machine GitHub lost runs again: no test of it failed. Fix
it, or re-run the failed jobs when the cause was outside the repository, then start the
release again.

The release itself only runs what depends on the version: the seven platform packages
(in parallel, while CI may still run), `check:version`, `check:release`, the docs site
build, the install smoke test of the tarballs it publishes, a site served on Debian and
Alpine without Node, and a desktop app. Once npm has the version, it installs it from
there and serves the site again (`scripts/release-verify.mjs`).

The macOS packages build in a run of their own, `release-macos.yml`, which the release
starts and queues again when GitHub had no Mac for it. That run ends as cancelled or
passed; only the `Build macOS` job of the release counts.

### Platform packages

`scripts/build-platform-packages.mjs [package...]` builds a package: `krate` with the
cargo profile `release`, and the four shells of Krate Native (`krate-shell`, `-ts`,
`-db` and `-lean`) and `krate-shell-native`, the shell with the native renderer,
with the profile `shell`. It stops when a program needs more than
a user has (`scripts/platform-links.mjs`): the Visual C++ runtime on Windows, a glibc
later than 2.35, or on musl a loader of glibc. `linux-arm64` with musl has no package.
macOS programs are signed ad hoc and not notarized, which npm installs do not need.

### Dry run

A dry run does everything but publish: no package, tag or release page is made. It works
on any branch, takes the version `0.0.0-dry.<run number>`, does not wait for CI, and
shows the release page it would have made in its summary.

```sh
gh workflow run release.yml --ref <branch> -f dry_run=true
```

### By hand

Run from a clean checkout with Node, pnpm, Rust, Go, and Playwright browsers installed:

```sh
pnpm install --no-frozen-lockfile
pnpm sync:docs
pnpm check:docs
pnpm check:matrix
pnpm check:roadmap
pnpm check:version
pnpm typecheck
pnpm test:js
cargo test --workspace
KRATE_BROWSER=chromium cargo test -p krate-build --test it -- hydration::
cargo build --release -p krate-cli
node scripts/rust-site-smoke.mjs target/release/krate-rs
pnpm --filter @krate/web build
```

Repeat the browser tests for Firefox and WebKit, and run the Preact matrix
(10.20.0, 10.24.0, 10.29.8) plus the Node 20/22/24/26 jobs. Check the
generated `dist` for a scaffolded app and the docs site before promotion.

## Release notes

The release page is the version's part of `CHANGELOG.md`, and
`scripts/release-notes.mjs` adds the install command, the download size of each platform
against the release before, the packages and the commits. Start each entry of the
changelog with a few bold words that name what it is about.

Each release states:

- compatibility matrix changes (newly stable rows, new limits, diagnostic
  codes),
- deprecations and their removal target,
- known divergences that remain (see
  `packages/compiler/internal/build/testdata/reactbrowser/divergences.json`),
- rollback instructions (the dist-tag and version to restore).
