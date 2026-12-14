# Krate JS reliability review

Start with the [branch handoff](../../HANDOFF.md). Measurements below describe the local snapshots when they were tested. They predate the branch commits. Counts overlap.

| Scope | Report | Evidence |
|---|---|---|
| Incremental compilation and dev startup | [Latest results](Incremental.md) | [Measurements](Incremental-evidence.json) |
| Runtime, compiler and native shell | [Standalone hardening](Hardening.md) | [Checks](Hardening-evidence.json) |
| JSX planning and native view constraints | [Phase 2](Phase-2.md) | [Checks](Phase-2-evidence.json) |

The [initial baseline](Compiler-baseline.md) predates these changes. See [remaining checks](Krate-backlog.md) for follow-up work.

The [collection control](../../scripts/collection-control.mjs) checks reuse and compares incremental results against clean builds. The [standalone control](../../scripts/standalone-control.mjs) compares two local CLI binaries.
