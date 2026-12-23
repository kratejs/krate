export const MIN_NODE_MAJOR = 20;

export function nodeVersionError(version: string, min: number = MIN_NODE_MAJOR): string | null {
  const major = Number.parseInt(version.replace(/^v/, ''), 10);
  if (Number.isNaN(major) || major >= min) return null;
  return `Node.js ${min} or later is required, and this is Node.js ${version.replace(/^v/, '')}. Install a newer version from https://nodejs.org (or run \`nvm install --lts\`) and try again.`;
}
