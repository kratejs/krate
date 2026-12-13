import "../styles/global.css";

export default function SiteLayout({ children }: { children: any }) {
  return (
    <div className="site-shell">
      <Head>
        <link rel="icon" href="/favicon.svg" />
      </Head>

      <header className="site-navbar">
        <Link className="site-navbar-brand" href="/">
          <span className="site-logo">k</span>
          <span>__PROJECT_DISPLAY_NAME__</span>
        </Link>
        <nav className="site-nav">
          <Link href="/">Home</Link>
          <Link href="/about">About</Link>
        </nav>
      </header>

      <main>{children}</main>

      <footer className="site-footer">
        <div className="site-footer-inner">
          <span>(c) {new Date().getFullYear()} __PROJECT_DISPLAY_NAME__</span>
          <span>Built with Krate</span>
        </div>
      </footer>
    </div>
  );
}
