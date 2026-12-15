---
title: What Labs means
order: 18
description: Which Krate packages and features are in Labs, what that says about stability, and how to use them safely.
---

# What Labs means

Labs marks parts of Krate that work and are tested, but are outside the core
stability promise. Use them, and expect them to move.

In Labs:

- **Krate Native** (`packages/native`, `@krate/app` and the `krate native`
  commands): desktop apps from a Krate project. See [Krate Native](/docs/native/).
- **`@krate/3d`**: Filament 3D scenes. See [3D with Filament](/docs/features/3d/).
- **`@krate/three`**: three.js scenes with the react-three-fiber API. See
  [3D with three.js](/docs/features/three/).
- **`@krate/konva`**: Konva 2D canvas with the react-konva API. See
  [2D canvas with Konva](/docs/features/konva/).
- **Post-quantum cryptography in `@krate/auth`**: `@krate/auth/pqc` and its
  `/ml-dsa`, `/ml-kem` and `/x-wing` entry points, ML-DSA passkeys and
  ML-KEM or X-Wing sealing. The rest of `@krate/auth` is not in Labs. See
  [Post-quantum cryptography](/docs/features/authentication/#post-quantum-cryptography).

## What it means

- **No stability promise.** The compiler, the router, `@krate/runtime`, the
  config and the other core packages follow the normal release policy. Labs
  APIs, options, generated output and file formats may change in a minor
  release, with a changelog entry but without a deprecation period.
- **Tested, with limits.** Labs code has tests and is built in CI, but it
  covers fewer platforms and combinations than the core. Each page says what
  was tested.
- **Pin versions.** Keep the Labs packages on the same version as the rest of
  Krate (see [Upgrading](/docs/guides/upgrading/)) and read the changelog before
  a minor upgrade.

Bug reports are welcome for all of it.
