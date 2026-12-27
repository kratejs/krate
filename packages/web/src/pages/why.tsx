import { Opening } from "../why/opening";
import { Layers } from "../why/layers";
import { Calculator } from "../why/calculator";
import { CopyButton } from "../why/copy";
import { meta, migrated } from "../why/data";
import { at, fewestEdits, mostEdits, longestFrozen } from "../why/figures";
import "../styles/why.css";

const COMMAND = "npx -p @krate/core krate migrate nextjs .";
const NOTE =
  "Could you compare our most important page on a separate copy with Krate? Please check what has to be edited by hand, how fast the page is on a phone, and that people can still do what they came for, before we decide. https://krate.js.org/docs/guides/migrating-from-nextjs/";

const time = (ms: number) => (ms / 1000).toFixed(2) + " s";
const width = (ms: number) => "width: " + ((ms / longestFrozen) * 78).toFixed(1) + "%";
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const [year, month, day] = meta.date.split("-").map(Number);
const measured = day + " " + MONTHS[month - 1] + " " + year;
const version = meta.krate.replace(/ \(.*\)$/, "");
const later = migrated.filter((s) => at(s.id, "krate").fcpMs > at(s.id, "next").fcpMs);

export default function Why() {
  return (
    <div class="wy">
      <Head>
        <title>Why use Krate?</title>
        <meta name="description" content="Five public Next.js sites were moved to Krate and timed against the originals on a phone. See what changed, what it took, and how to try it on a copy of yours." />
      </Head>

      <Opening />

      <section class="wy-wrap wy-why"><Layers /></section>

      <section class="wy-wrap wy-sites" id="sites">
        <h2>What happened to the five sites</h2>
        <p class="wy-lead">
          These are public projects, and none was written for this test. In grey, the original on Next.js, a popular
          tool for building websites. In orange, the same page on Krate.
        </p>
        <table>
          <thead>
            <tr>
              <th scope="col">Site</th>
              <th scope="col">Phone frozen while loading</th>
              <th scope="col">Something shows</th>
              <th scope="col">Main content</th>
              <th scope="col">Finished</th>
              <th scope="col">Edited by hand</th>
            </tr>
          </thead>
          <tbody>
            {migrated.map((s) => {
              const n = at(s.id, "next");
              const k = at(s.id, "krate");
              return (
                <tr>
                  <th scope="row">{s.kind.replace(/^A /, "").replace(/^./, (c) => c.toUpperCase())}<a href={"https://github.com/" + s.repo + (s.commit ? "/tree/" + s.commit : "")}>{s.name}</a></th>
                  <td class="wy-frozen" data-label="Phone frozen">
                    <div><i style={width(n.blockingMs)}></i><span class="wy-was">{n.blockingMs} ms</span></div>
                    <div><i style={width(k.blockingMs)}></i><b>{k.blockingMs} ms</b></div>
                  </td>
                  <td data-label="Something shows"><span class="wy-was">{time(n.fcpMs)}</span><b class={k.fcpMs > n.fcpMs ? "wy-worse" : ""}>{time(k.fcpMs)}</b></td>
                  <td data-label="Main content"><span class="wy-was">{time(n.lcpMs)}</span><b class={k.lcpMs > n.lcpMs ? "wy-worse" : ""}>{time(k.lcpMs)}</b></td>
                  <td data-label="Finished"><span class="wy-was">{time(n.fullyLoadedMs)}</span><b class={k.fullyLoadedMs > n.fullyLoadedMs ? "wy-worse" : ""}>{time(k.fullyLoadedMs)}</b></td>
                  <td class="wy-edits" data-label="Edited by hand">{s.changes} files</td>
                </tr>
              );
            })}
          </tbody>
        </table>
        <p class="wy-small">
          {later.map((s) => s.kind.replace(/^A /, "The ") + " shows its first content later on Krate than it did before. ").join("")}
          Measured on {measured} with Krate {version}{meta.migratedWith && meta.migratedWith !== version ? ", after migrating with " + meta.migratedWith : ""}.
          Each time is the median of {meta.runs} loads on a simulated mid-range phone and slow mobile connection. "Frozen" adds
          up the part of every long task beyond 50 ms, after something first shows. <a href="/docs/guides/migration-page-load/">Every page we tested, and how</a>
        </p>
      </section>

      <section class="wy-value">
        <div class="wy-wrap">
          <h2>Work out what a faster site could be worth</h2>
          <p class="wy-lead">
            We measured speed, not sales. Deloitte and Vodafone have measured both, so this puts their results on your
            numbers. It is an example and not a forecast.
          </p>
          <Calculator />
        </div>
      </section>

      <section class="wy-wrap wy-try" id="try">
        <div>
          <h2>Try it on a copy first</h2>
          <p>
            Your live site stays as it is. A developer converts a copy, then compares the page that matters most to you:
            where people buy, book or sign up. If it is no better, delete the copy.
          </p>
          <p>
            Expect some work by hand. The five sites needed between {fewestEdits} and {mostEdits} files edited after the
            automatic conversion, and the <a href="/docs/guides/compatibility/">compatibility list</a> says what is not supported yet.
          </p>
          <p>
            Krate is also young. Version 0.6.0 is the current release and 0.7 is still an alpha, so judge it on that copy
            and not on this page.
          </p>
        </div>
        <div class="wy-dev">
          <h3>For your developer</h3>
          <p>Run this in the Next.js project. It prints what would change and what needs a person, and writes nothing.</p>
          <div class="wy-command"><code>{COMMAND}</code><CopyButton text={COMMAND} label="Copy" /></div>
          <p>When you apply it, the originals are backed up and the command to restore them is printed.</p>
          <div class="wy-actions">
            <CopyButton class="btn btn-primary" text={NOTE} label="Copy a note to send them" />
            <a href="/docs/guides/migrating-from-nextjs/">Migration guide</a>
          </div>
        </div>
      </section>
    </div>
  );
}
