import { createInterface } from 'node:readline/promises';
import type { Readable, Writable } from 'node:stream';

/**
 * Ask a question on the terminal. Resolves to '' when the input ends without an
 * answer (stdin closed, `< /dev/null`, a CI job with no input). A bare
 * `rl.question` never settles in that case, so the process used to exit 0
 * having created nothing. Ctrl+C stops the program: it is not an empty answer.
 */
export async function ask(question: string, input: Readable, output: Writable): Promise<string> {
  const rl = createInterface({ input, output });
  try {
    rl.once('SIGINT', () => {
      output.write('\n');
      process.exit(130);
    });
    const ended = new Promise<string>((resolve) => rl.once('close', () => resolve('')));
    const answer = await Promise.race([rl.question(question), ended]);
    return answer.trim();
  } finally {
    rl.close();
  }
}

/** A yes or no question; an empty answer is no. */
export async function askYesNo(question: string, input: Readable, output: Writable): Promise<boolean> {
  for (;;) {
    const answer = (await ask(`${question} [y/N] `, input, output)).toLowerCase();
    if (['', 'n', 'no'].includes(answer)) return false;
    if (['y', 'yes'].includes(answer)) return true;
    output.write('Enter y or n.\n');
  }
}

/** Whether questions can be asked: a terminal on both ends, and no CI job. */
export function isInteractive(
  input: { isTTY?: boolean },
  output: { isTTY?: boolean },
  env: NodeJS.ProcessEnv = process.env,
): boolean {
  const ci = (env.CI ?? '').toLowerCase();
  return Boolean(input.isTTY && output.isTTY) && (ci === '' || ci === 'false' || ci === '0');
}
