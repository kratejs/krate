# Send a desktop test result

A single check is useful. Include failed or blocked attempts. Use one comment
per build and machine on the matching GitHub issue. Update that comment when
retrying the same check. Use a separate bug report for a reproducible defect
and link it from the result.

[Windows x64](https://github.com/kratejs/krate/issues/172) ·
[Intel Mac](https://github.com/kratejs/krate/issues/173) ·
[Apple silicon Mac](https://github.com/kratejs/krate/issues/174) ·
[Linux x64 X11](https://github.com/kratejs/krate/issues/175) ·
[Windows GPUI](https://github.com/kratejs/krate/issues/183)

## By hand

Copy these lines into the comment. Omit unknown values. Distinguish simulated
zoom from physical display scale and a hosted runner from physical hardware.

- Human, agent or CI · physical, virtual or hosted · OS build and architecture
- Tested commit, package version and SHA-256 · harness revision if different
- CPU, WebView or GPUI · GPU, display scale and refresh rate
- Check and minimal steps · expected and observed behavior
- Passed, failed, blocked, measured or stopped · sample count and units
- Optional public evidence link or related issue

## From an agent or CI

Use Node 22 and the scripts from the dev branch. The reporter reads one local
JSON file, prints Markdown and makes no network requests. It never runs the
test. Use the full SHA of the build tested, even when running a newer harness.

For the [Intel runner](scripts/intel-mac/README.md), use the completed report.
It extracts the step outcomes, shell digest, elapsed time and display timing.
The display callback gap measures the host display, not app frame latency.
Smoke runs and translated runs remain diagnostics.

```sh
node scripts/native-report.mjs agent intel /path/to/report.json > result.md
```

For another check, create a JSON file like this illustrative example.
Replace the placeholder SHA and use only measured values.

```json
{
  "platform": "linux-x64-x11",
  "os": "24.04",
  "sha": "<40 lowercase hexadecimal digits>",
  "backend": "cpu",
  "suite": "performance",
  "result": "measured",
  "metrics": { "samples": 300, "frame_p95_ms": 27.2 }
}
```

```sh
node scripts/native-report.mjs agent json result.json > result.md
```

- Use `agent`, `ci` or `human` for the source. Supported platforms are
  `windows-x64`, `macos-x64`, `macos-arm64` and `linux-x64-x11`.
- Choose `cpu`, `webview` or Windows x64 `gpui`. Suites include `smoke`,
  `input`, `visual`, `performance`, `accessibility`, `install`, `update` and
  `reliability`. Use a lowercase result from the list above.
- Optional fields include a numeric dotted OS version, `shell_sha256` (64 lowercase
  hex digits) and nonnegative numeric metrics. Use `scale`, `display_hz`,
  `display_gap_p95_ms`, `frame_p95_ms`, `input_p95_ms`, `startup_ms`, `rss_mib`,
  `working_set_mib`, `samples`, `elapsed_s` or `different_pixels`.

Check the command succeeded. Read the draft and append the setup, reproduction
steps and reason for any failure or block. Keep raw reports, logs, screenshots,
hostnames, personal paths, tokens and signing material private. Report
[security issues privately](https://github.com/kratejs/krate/security/advisories/new).

With permission to publish, paste the reviewed draft into the issue it names.
Agents with an authorized GitHub CLI can use the command below, replacing 175
with the issue number in the draft. Otherwise return the draft to the tester.

```sh
gh issue comment 175 --repo kratejs/krate --body-file result.md
```

Automated checks cannot establish human accessibility, signing approval or
physical qualification. Leave those items open for the responsible tester.
