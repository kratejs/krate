import { Race } from "../why/race";
import { Calculator } from "../why/calculator";
import { meta, migrated, cities, server, connection, seconds, kilobytes, times } from "../why/data";
import { at, finishedSooner, paintedSooner, lighterBy, calmerBy, fewestEdits, mostEdits, longest, KINDS, WEIGHTS, heaviest, sum, BOUNCE, krateBuild, nextBuild, goApi, nextApi, SOURCES } from "../why/figures";
import "../styles/why.css";

const Ref = (props: { n: number }) => <a class="wy-ref" href="#sources" aria-label={"Source " + props.n}>{props.n}</a>;

export default function Why() {
  return (
    <>
      <Head>
        <title>Why use Krate?</title>
        <meta name="description" content="Faster pages keep more visitors and sell more. Five real Next.js sites were migrated to Krate and timed against the originals; every figure links to its source." />
      </Head>

      <section class="hero wy-hero">
        <p class="wy-kicker">Why use Krate?</p>
        <h1 class="hero-title">Faster pages. More customers.</h1>
        <p class="hero-subtitle">
          People leave websites that keep them waiting, and they buy from the ones that do not. Krate is a way
          of building websites that sends each visitor less to wait for. We took {migrated.length} real sites built with
          Next.js, the most widely used tool of its kind, moved them to Krate, and timed both versions on the same
          phone connection. This page shows what changed and what it is worth.
        </p>
        <dl class="stats wy-stats">
          <div class="stat"><dd class="stat-value">{finishedSooner.toFixed(1)}x</dd><dt class="stat-label">sooner to a finished page, and {paintedSooner.toFixed(1)}x sooner to the main content, typical of the {migrated.length} sites</dt></div>
          <div class="stat"><dd class="stat-value">{Math.round(lighterBy * 100)}%</dd><dt class="stat-label">less for a phone to download</dt></div>
          <div class="stat"><dd class="stat-value">{Math.round(calmerBy * 100)}%</dd><dt class="stat-label">less time with the phone frozen while the page loads</dt></div>
        </dl>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">Watch one visitor arrive.</h2>
        <p class="section-lede">
          Pick where your visitor is. Both versions of the same site load from one server in {server.name}, at
          the speeds we measured, in real time. The further away the visitor, the longer every request takes
          to get there and back.
        </p>
        <Race />
        <p class="wy-fine">
          Measured in Chromium on a throttled phone connection ({(connection.downKbps / 1000).toFixed(1)} Mbps, a
          processor slowed {connection.cpuSlowdown}x)<Ref n={7} />, with the delay to each city taken from published
          measurements<Ref n={8} />. Median of {meta.runs} loads{meta.loadAverage ? ", taken on a machine that was busy with other work; the two versions took turns, so that fell on both alike" : ""}. A content delivery network would shorten the trip
          for both versions. The globe is a three.js scene written in JSX with <a href="/docs/features/three/">@krate/three</a>; its code loads only when you scroll here.
        </p>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">What the wait costs.</h2>
        <p class="section-lede">
          These are other companies' results, not ours. They are the reason page speed belongs in a
          business plan and not only in an engineering backlog.
        </p>
        <div class="wy-cost">
          <figure class="wy-bounce">
            <figcaption>How much likelier a mobile visitor is to leave, compared with a page that loads in 1 second<Ref n={1} /></figcaption>
            <table>
              <thead><tr><th scope="col">Page loads in</th><th scope="col">Bar</th><th scope="col">Likelier to leave</th></tr></thead>
              <tbody>
                {BOUNCE.map((b) => (
                  <tr>
                    <th scope="row">{b.load}</th>
                    <td><span class="wy-bounce-bar" style={"width: " + ((b.rise / 123) * 100).toFixed(1) + "%"}></span></td>
                    <td class="wy-num">+{b.rise}%</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <p class="wy-bounce-note">And past 3 seconds, 53% of mobile visits are abandoned<Ref n={2} />.</p>
          </figure>
          <ul class="wy-ledger">
            <li>
              <span class="wy-ledger-figure">+8.4%</span>
              <span class="wy-ledger-text"><strong>More orders for retailers.</strong> Across 37 brands and 30 million visits, a mobile site just 0.1 seconds faster went with 8.4% more retail orders and 9.2% higher order value<Ref n={3} />.</span>
            </li>
            <li>
              <span class="wy-ledger-figure">+8%</span>
              <span class="wy-ledger-text"><strong>More sales for Vodafone.</strong> Half its visitors got a page whose main content appeared 31% sooner. That half bought 8% more<Ref n={4} />.</span>
            </li>
            <li>
              <span class="wy-ledger-figure">+53%</span>
              <span class="wy-ledger-text"><strong>More revenue per visitor for Rakuten 24.</strong> A one-month test of a faster page against the old one, with nothing else changed<Ref n={5} />.</span>
            </li>
            <li>
              <span class="wy-ledger-figure">Search</span>
              <span class="wy-ledger-text"><strong>Google rewards it.</strong> Google says fast, stable pages align with what its ranking systems seek to reward, and counts a page as good when its main content shows within 2.5 seconds<Ref n={6} />.</span>
            </li>
          </ul>
        </div>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">Put your own numbers in.</h2>
        <p class="section-lede">
          Choose one of the published results above and see what the same lift would mean for a business
          your size. Use any currency.
        </p>
        <Calculator />
      </section>

      <section class="section wy-section">
        <h2 class="section-title">The proof: {migrated.length} real sites, moved.</h2>
        <p class="section-lede">
          None of these were written for this test. They are public Next.js projects, pinned to an exact
          version, converted with Krate's migration tool. Each row is the same page, served both ways, on a
          typical phone connection.
        </p>
        <div class="table-wrap" role="region" aria-label="Measured sites" tabindex={0}>
          <table class="compare wy-sites">
            <thead>
              <tr>
                <th scope="col">Site</th>
                <th scope="col">Main content, Krate</th>
                <th scope="col">Main content, Next.js</th>
                <th scope="col">Finished loading, Krate</th>
                <th scope="col">Finished loading, Next.js</th>
                <th scope="col">Files edited by hand</th>
              </tr>
            </thead>
            <tbody>
              {migrated.map((s) => {
                const n = at(s.id, "next");
                const k = at(s.id, "krate");
                return (
                  <tr>
                    <th scope="row">
                      {s.kind}
                      <a class="wy-site-repo" href={"https://github.com/" + s.repo + (s.commit ? "/tree/" + s.commit : "")}>{s.name}</a>
                    </th>
                    <td class="wy-num">{seconds(k.lcpMs)}</td>
                    <td class="wy-num">{seconds(n.lcpMs)}</td>
                    <td class="wy-num">
                      {seconds(k.fullyLoadedMs)}
                      <span class="wy-cell-bar wy-cell-bar-krate" style={"width: " + ((k.fullyLoadedMs / longest) * 100).toFixed(1) + "%"}></span>
                    </td>
                    <td class="wy-num">
                      {seconds(n.fullyLoadedMs)}
                      <span class="wy-cell-bar" style={"width: " + ((n.fullyLoadedMs / longest) * 100).toFixed(1) + "%"}></span>
                    </td>
                    <td class="wy-num">{s.changes}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        <p class="wy-fine">
          Measured {meta.date} with Krate {meta.krate}{meta.migratedWith && meta.migratedWith !== meta.krate ? " (the sites were migrated with " + meta.migratedWith + " and rebuilt)" : ""}, on a typical phone connection. <a href="/docs/guides/migration-page-load/">Method and full results</a><Ref n={10} />, including each page's download size.
          Migrating is not always free: some sites needed hand edits, and the <a href="/docs/guides/compatibility/">compatibility list</a> says what is not supported yet.
        </p>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">Why it is faster.</h2>
        <p class="section-lede">
          A page built the usual way arrives twice: once as a page, then again as a program that rebuilds
          that page on the visitor's phone. Krate finishes the page before it leaves the server and sends
          code only for the parts that move. A site written for Krate from the start gains the most; a
          migrated site gains part of it without a rewrite.
        </p>
        <div class="wy-weights">
          {WEIGHTS.map((w) => (
            <figure class="wy-weight" key={w.title}>
              <figcaption>{w.title}</figcaption>
              {(["next", "krate"] as const).map((t) => (
                <div class={"wy-weight-row wy-weight-" + t}>
                  <span class="wy-weight-name">{t === "next" ? "Next.js" : "Krate"}</span>
                  <span class="wy-weight-bar" style={"width: " + ((sum(w[t]) / heaviest) * 100).toFixed(1) + "%"}>
                    {KINDS.map((k) => (
                      <i class={"wy-seg wy-seg-" + k.key} style={"flex-grow: " + Math.max(0, Math.round(w[t][k.key]))}></i>
                    ))}
                  </span>
                  <span class="wy-weight-total wy-num">{kilobytes(sum(w[t]))}</span>
                </div>
              ))}
            </figure>
          ))}
          <ul class="wy-legend">
            {KINDS.map((k) => (
              <li><i class={"wy-seg wy-seg-" + k.key}></i>{k.label}</li>
            ))}
          </ul>
        </div>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">It also costs less to run.</h2>
        <p class="section-lede">Speed for visitors is one saving. The same design saves on servers and on your team's time.</p>
        <div class="wy-also">
          <div>
            <p class="wy-also-figure">{times(goApi.rps, nextApi.rps)}</p>
            <h3>More traffic per server</h3>
            <p>A simple JSON route answered {Math.round(goApi.rps).toLocaleString("en-US")} requests a second through one Krate server (a Go route behind <code>krate serve</code>) and {Math.round(nextApi.rps).toLocaleString("en-US")} through one <code>next start</code> process, on the same machine<Ref n={9} />. The route does almost no work, so this measures the server and not your app.</p>
          </div>
          <div>
            <p class="wy-also-figure">{times(nextBuild.medianMs, krateBuild.medianMs)}</p>
            <h3>Less waiting for your team</h3>
            <p>Preparing the same page for release took {(krateBuild.medianMs / 1000).toFixed(1)} seconds with Krate and {(nextBuild.medianMs / 1000).toFixed(1)} with Next.js<Ref n={9} />. That wait repeats every time a developer ships a change.</p>
          </div>
          <div>
            <p class="wy-also-figure">1</p>
            <h3>One program to host</h3>
            <p>A Krate site is finished pages plus one small program. There is no separate runtime to install, patch and keep alive, so there is less to pay for and less to go wrong.</p>
          </div>
        </div>
      </section>

      <section class="section wy-section">
        <h2 class="section-title">Fair questions.</h2>
        <div class="wy-faq">
          <details>
            <summary>Is this a fair test?</summary>
            <p>Both versions of each site ran on the same machine, served the same pages, and were loaded by the same browser on the same throttled connection. The harness is public, so your team can point it at your own site<Ref n={10} />. The measurements cover {cities.length} visitor cities and one phone connection; your visitors will differ.{meta.loadAverage ? " The test machine was busy with other work during this run, which makes every time a little longer for both versions." : ""}</p>
          </details>
          <details>
            <summary>Do we have to rebuild our site from scratch?</summary>
            <p>No. Krate reads the same component code your developers already write, and <code>krate migrate nextjs</code> converts an existing Next.js project. All {migrated.length} sites here build and run after migration; each needed between {fewestEdits} and {mostEdits} files edited by hand, mostly to match the original exactly. The <a href="/docs/guides/migrating-from-nextjs/">migration guide</a> lists what the tool does and what it leaves to a developer.</p>
          </details>
          <details>
            <summary>Is Krate ready for a production site?</summary>
            <p>Krate is newer than the tools it is compared with, and this page was measured with a release candidate, {meta.krate}. Its <a href="/docs/guides/compatibility/">compatibility list</a> states what is supported and tested, and the <a href="/roadmap/">roadmap</a> states what is not there yet. Ask your engineering lead to try the migration on a copy of your site before deciding.</p>
          </details>
          <details>
            <summary>What if our site is already fast?</summary>
            <p>Then the gain is smaller, and the table above shows that plainly: sites differ. Run the harness on your own pages first. If the numbers do not move, you have lost an afternoon.</p>
          </details>
        </div>
      </section>

      <section class="section wy-section" id="sources">
        <h2 class="section-title">Sources.</h2>
        <ol class="wy-sources">
          {SOURCES.map((s) => (
            <li><a href={s.url}>{s.who}</a>. {s.what}</li>
          ))}
        </ol>
      </section>

      <section class="cta-band wy-cta">
        <div class="cta-copy">
          <h2>Send this to whoever runs your website.</h2>
          <p>They can check every number here, and try the migration on a copy of your site in an afternoon.</p>
          <div class="hero-actions">
            <a class="btn btn-primary" href="/docs/guides/migrating-from-nextjs/">Migration guide</a>
            <a class="btn btn-secondary" href="/docs/guides/migration-page-load/">How we measured</a>
            <a class="btn btn-secondary" href="/docs/getting-started/">Start a new site</a>
          </div>
        </div>
      </section>
    </>
  );
}
