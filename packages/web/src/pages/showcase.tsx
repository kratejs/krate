const PROJECTS = [
  {
    name: "Live demos",
    url: "/demos/",
    detail: "Try a task board, validate a form or draw on a canvas. Each demo includes editable source.",
  },
  {
    name: "Playground",
    url: "/playground/",
    detail: "The Krate compiler running in your browser as WebAssembly. Edit a project and see the HTML, JS and CSS it builds.",
  },
  {
    name: "Krate docs",
    url: "https://kratejs.com/docs/",
    detail: "Search guides and API references across a versioned site built with the docs plugin and Pagefind.",
  },
  {
    name: "Krate examples",
    url: "https://github.com/kratejs/krate/tree/main/examples",
    detail: "See how to stream a page, handle API requests and run background work in the example project.",
  },
];

export default function Showcase() {
  return (
    <article class="section showcase">
      <Head>
        <title>Showcase - Krate</title>
        <meta name="description" content="Projects built with Krate." />
      </Head>
      <h1 class="section-title">Showcase</h1>
      <p class="section-lede">Explore projects built with Krate, from a documentation site to a compiler that runs in your browser.</p>
      <h2 class="sr-only">Projects</h2>
      <div class="features">
        {PROJECTS.map((p) => (
          <a class="feature-card" href={p.url}>
            <h3>{p.name} <span aria-hidden="true">→</span></h3>
            <p>{p.detail}</p>
          </a>
        ))}
      </div>
    </article>
  );
}
