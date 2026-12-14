# Krate JS follow-up checks

The [incremental results](Incremental.md) and [earlier hardening report](Hardening.md) record local evidence. Review the matching regression before reopening a historical concern.

- For any wider collection optimization, first reproduce a real miss with an indirect reader. Require cached and clean output to agree across a body edit, metadata, reorder, route deletion and recovery after validation fails.
- Keep broad invalidation when the compiler cannot establish the dependency precisely. Check client code, imported helpers, layouts, aliases and dynamic property reads before expanding eligibility.
- The startup checks cover local watched inputs and settings. Retest listener startup and port reuse under load before assigning latency targets.
- Confirm dynamic SSR image delivery and test changes to server-rendered module graphs with the deployed runtime.
- Longer memory and disk retention checks, other platforms and installed builds remain deferred. Record the runtime, compiler SHA and fixture size separately for each run.
