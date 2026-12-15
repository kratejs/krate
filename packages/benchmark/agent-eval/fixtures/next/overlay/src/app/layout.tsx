import type { Metadata } from "next";
import Link from "next/link";
import "./globals.css";

export const metadata: Metadata = {
  title: "Acme Site",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <body>
        <div className="site-shell">
          <header className="site-navbar">
            <Link className="site-navbar-brand" href="/">
              <span className="site-logo">k</span>
              <span>Acme Site</span>
            </Link>
            <nav className="site-nav">
              <Link href="/">Home</Link>
              <Link href="/about">About</Link>
            </nav>
          </header>

          <main>{children}</main>

          <footer className="site-footer">
            <div className="site-footer-inner">
              <span>(c) 2026 Acme Site</span>
              <span>Built with Next.js</span>
            </div>
          </footer>
        </div>
      </body>
    </html>
  );
}
