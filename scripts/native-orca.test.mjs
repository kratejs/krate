import assert from 'node:assert/strict';
import test from 'node:test';
import { inspectSpeech } from './native-orca.mjs';

const say = text => `12:34:56.000123 - SPEECH OUTPUT: '${text}' {}\n`;

test('save requires an entire speech string matching the new value', () => {
  for (const text of ['Save note', 'Edit note.', 'Note', 'Note text', 'unrelated note', 'notes', 'n']) {
    assert.equal(inspectSpeech(say(text), 'note', true).matched, false, text);
  }
  assert.equal(inspectSpeech(say('note'), 'note', true).matched, true);
  assert.equal(inspectSpeech(say('note'), 'notes', true).matched, false);
  assert.equal(inspectSpeech(say('notes.'), 'notes', true).matched, true);
});

test('grid output ignores generator traces and retains only fixture words', () => {
  const log = "12:34:56.000123 - SPEECH: Speak 'Review'\n" + say('unrelated Monday. row 1');
  assert.deepEqual(inspectSpeech(log, 'Review', false), {
    matched: false, phrases: [['Monday.', 'row']], utterances: 1,
  });
  assert.equal(inspectSpeech(log, 'Monday', false).matched, true);
});
