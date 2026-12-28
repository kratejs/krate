// Orca 46 logs each speech string separately from event and generator
// traces. Retain only fixture phrases and their common spoken roles.
import { openSync, readSync, closeSync, statSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';

const vocabulary = /\b(?:Krate Keyboard Note|Enter a note before saving|About these shortcuts|Keyboard help|Note text|Save note|Saved note|Edit note|Done|push button|button|dialog|link|text area|multi line|invalid entry|required|blank|alert|Workspace panes|page tab|selected|Draft schedule|Monday|Tuesday|Outline|Review|Day|Draft|row|column|cell|Table|Note|notes|n)\b\.?/gi;
const targets = {
  'note-tab': 'Note', 'table-tab': 'Table', help: 'Keyboard help', done: 'Done',
  'help-link': 'About these shortcuts', editor: 'Note text', save: 'Save note', edit: 'Edit note',
  mon: 'Monday', 'mon-draft': 'Outline', 'tue-draft': 'Review', tue: 'Tuesday',
};

export function inspectSpeech(log, expected, savedValue) {
  const lines = [...log.matchAll(/^\d\d:\d\d:\d\d\.\d+ - SPEECH OUTPUT: '([^'\r\n]*)'/gm)];
  const phrases = lines.map(([, text]) => text.match(vocabulary) ?? []).filter(words => words.length);
  // Compare the entire original utterance, before filtering. "Save note",
  // the Note tab, and an unrelated utterance containing "note" must fail.
  const matched = savedValue
    ? lines.some(([, text]) => text.trim().replace(/\.$/, '') === expected)
    : phrases.flat().some(word => word.replace(/\.$/, '') === expected);
  return { matched, phrases, utterances: lines.length };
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
    return chunk.toString('utf8', 0, count);
  } finally {
    closeSync(file);
  }
}

export async function observeSpeech(run, offset) {
  const step = run.steps.at(-1);
  const { focus, invalid, saved } = step.state;
  if (!step.key || (focus === 'editor' && !['Tab', 'Enter'].includes(step.key))) return;
  const savedValue = saved !== run.steps.at(-2).state.saved;
  let expected = savedValue ? saved : targets[focus];
  if (invalid === 'true') expected = 'Enter a note before saving';
  if (!expected) throw new Error(`No Orca target for ${focus}`);

  const limit = performance.now() + (run.orca ? 4000 : 8000);
  run.orca ??= {
    version: process.env.KRATE_ORCA_VERSION,
    evidence: 'Filtered speech text in isolated X11. No audio or human review. A single n may be key echo.',
    gaps: [],
  };
  do {
    const result = inspectSpeech(since(offset), expected, savedValue);
    step.speech = { expected, savedValue, ...result };
    if (result.matched) return;
    await delay(100);
  } while (performance.now() < limit);
  run.orca.gaps.push({ key: step.key, focus, expected });
  console.error(`Orca missing "${expected}" after ${step.key} on ${focus}`);
}
