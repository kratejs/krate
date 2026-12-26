import { createEffect } from '@krate/runtime';
import { quit } from '@krate/app/app';
import { readText, writeText } from '@krate/app/fs';
import { main, onViewMessage } from '@krate/app/window';
import { plot } from 'local-plot';
import { saveReport } from '../export';
import { chart } from '../chart';
import { tryFile } from '../access';
import { ungranted } from '../input';

async function run() {
  await new Promise(requestAnimationFrame);
  const win = main();
  const summary = new URL(location.href).searchParams.get('summary');
  const report = document.getElementById('report')!;
  report.textContent = [plot(), chart(), summary].join(' / ');
  await writeText('note.txt', 'original');
  const before = (await win.state()).title;
  const outside = await tryFile(ungranted);
  const reply = new Promise(resolve => onViewMessage(resolve));
  await win.addView({ id: 'log', path: '/log', side: 'bottom', permissions: ['window'] });
  const log = await reply;
  const after = (await win.state()).title;
  const note = await readText('note.txt');
  const saved = await saveReport(report.textContent!);
  const displayed = report.textContent;
  const reopened = await readText(saved);
  await writeText('result.json', JSON.stringify({ outside, log, before, after, note, saved, displayed, reopened }));
}

export default function Home() {
  createEffect(() => {
    if (!location.search) {
      location.replace('/boot.html');
      return;
    }
    run().catch(e => writeText('result.json', JSON.stringify({ error: String(e) }))).finally(() => quit());
  });
  return <main><h1>Report</h1><p id="report"></p></main>;
}
