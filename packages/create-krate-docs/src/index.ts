#!/usr/bin/env node
import { nodeVersionError } from './node-version.js';

const problem = nodeVersionError(process.versions.node);
if (problem) {
  process.stderr.write(`Error: ${problem}\n`);
  process.exit(1);
}

import('./cli.js').catch((err: unknown) => {
  process.stderr.write(`Error: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
