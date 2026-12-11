import { createEffect } from '@krate/runtime';
import { getView } from '@krate/app/window';
import { reportSize } from '../lib/report-size';

// Tells the log view which entry was picked: a view-to-view message. The
// shell fills in who sent it.
export default function Sidebar() {
  // Tell the main page this view loaded, and at what size; again whenever the
  // layout resizes it.
  createEffect(reportSize);
  return (
    <main>
      <h2>Sidebar</h2>
      <ul>
        {['Inbox', 'Drafts', 'Sent'].map((name) => (
          <li key={name}>
            <button onClick={() => getView('log').post({ line: 'picked ' + name })}>{name}</button>
          </li>
        ))}
      </ul>
    </main>
  );
}
