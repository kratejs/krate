import "../styles/site.css";
import { SiteHeader, SiteFooter, ThemeToggle, ThemePrePaint } from "@krate/base-docs-theme/shell";
import { DocsSearch } from "@krate/base-docs-theme/search";

const site = {
  brand: { text: "krate", href: "/", logoUrl: "/logo.svg" },
  nav: [
    { label: "Why Krate", href: "/why/" },
    { label: "Docs", href: "/docs/" },
    { label: "Plugins", href: "/docs/features/plugins/" },
    { label: "Demos", href: "/demos/" },
    { label: "Playground", href: "/playground/" },
    { label: "Blog", href: "/blog/" },
    { label: "Contributing", href: "/docs/contributing/" },
  ],
  social: [
    { icon: "lucide:github", url: "https://github.com/kratejs/krate", name: "GitHub" },
  ],
  footerBrand: {
    tagline: "A Go-native web framework: TSX in, static HTML and a small runtime out.",
  },
  footerNote: "(c) 2026 kratejs",
  footerLicense: "Apache-2.0 - Built with Krate",
  footerColumns: [
    {
      title: "Docs",
      links: [
        { label: "Getting started", href: "/docs/getting-started/" },
        { label: "Core concepts", href: "/docs/core-concepts/" },
        { label: "Configuration", href: "/docs/configuration/" },
      ],
    },
    {
      title: "Features",
      links: [
        { label: "Routing", href: "/docs/core-concepts/routing/" },
        { label: "Styling", href: "/docs/core-concepts/styling/" },
        { label: "Go components", href: "/docs/features/go-components/" },
        { label: "API routes", href: "/docs/features/api-routes/" },
      ],
    },
    {
      title: "Community",
      links: [
        { label: "Demos", href: "/demos/" },
        { label: "Playground", href: "/playground/" },
        { label: "Blog", href: "/blog/" },
        { label: "Why Krate", href: "/why/" },
        { label: "Showcase", href: "/showcase/" },
        { label: "Compatibility", href: "/docs/guides/compatibility/" },
        { label: "Roadmap", href: "/roadmap/" },
        { label: "Changelog", href: "/changelog/" },
        { label: "GitHub", href: "https://github.com/kratejs/krate", external: true },
        { label: "Contributing", href: "/docs/contributing/" },
      ],
    },
  ],
};

export default function SiteLayout(props: { children: any }) {
  return (
    <div class="site-shell">
      <ThemePrePaint />
      <Head>
        <link rel="icon" href="/logo.svg" type="image/svg+xml" />
        <link rel="manifest" href="/site.webmanifest" />
      </Head>
      <a class="skip-link" href="#main">
        Skip to content
      </a>
      <SiteHeader site={site}>
        <DocsSearch placeholder="Search docs" />
        <ThemeToggle />
      </SiteHeader>
      <main id="main">{props.children}</main>
      <SiteFooter site={site} />
    </div>
  );
}
