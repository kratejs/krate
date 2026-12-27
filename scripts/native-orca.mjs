// Orca 46 logs each speech string separately from the event and generator
// traces. Retain only fixture phrases and their common spoken roles.
import { openSync, readSync, closeSync, statSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';

const vocabulary = /\b(?:Enter a note before saving\.?|About these shortcuts|Keyboard help|Note text|Save note|Edit note|Done|push button|button|dialog|link|text area|multi line|invalid entry|required|blank|alert|n)\b\.?/gi;
export function phrases(log) {
  return [...log.matchAll(/^\d\d:\d\d:\d\d\.\d+ - SPEECH OUTPUT: '([^'\r\n]*)'/gm)]
    .map(([, text]) => text.match(vocabulary) ?? [])
    .filter(words => words.length);
}

// Start a fresh interval before each key, never matching stale output
// from the window title or a previous visit to the same control.
export function mark() {
  return statSync(process.env.KRATE_ORCA_LOG).size;
}

function since(offset) {
  const file = openSync(process.env.KRATE_ORCA_LOG, 'r');
  try {
    const chunk = Buffer.alloc(mark() - offset);
    const count = readSync(file, chunk, 0, chunk.length, offset);
    return phrases(chunk.toString('utf8', 0, count));
  } finally {
    closeSync(file);
  }
}

export async function observeSpeech(run, offset) {
  const step = run.steps.at(-1);
  const { focus, invalid, saved } = step.state;
  const targets = { help: 'Keyboard help', done: 'Done', 'help-link': 'About these shortcuts', save: 'Save note' };
  let expected = targets[focus];
  if (invalid === 'true') expected = 'Enter a note before saving';
  if (saved === 'n') expected = 'n';
  if (!expected) return;

  run.orca ??= {
    version: process.env.KRATE_ORCA_VERSION,
    evidence: 'Filtered speech text in isolated X11. No audio or human review. A single n may be key echo.',
    gaps: [],
  };
  const speech = step.speech = { expected, matched: false };
  const limit = performance.now() + 60_000;
  do {
    speech.phrases = since(offset);
    if (speech.phrases.flat().some(word => word.replace(/\.$/, '').toLowerCase() === expected.toLowerCase())) {
      speech.matched = true;
      return;
    }
    await delay(100);
  } while (performance.now() < limit);
  run.orca.gaps.push({ key: step.key, focus, expected });
  if (!speech.phrases.length && focus === 'help' && step.key === 'Tab') {
    throw new Error('No recognizable Orca speech on initial Keyboard help focus');
  }
  console.error(`Orca missing "${expected}" after ${step.key} on ${focus}`);
}
