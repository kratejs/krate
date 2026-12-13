import type { Metadata } from "next";
import Link from "next/link";

export const metadata: Metadata = {
  title: "About - Acme Site",
};

export default function About() {
  return (
    <section className="hero">
      <h1 className="hero-title">About</h1>
      <p className="hero-subtitle">
        This is a static page, defined as <code>src/app/about/page.tsx</code> and reachable at{" "}
        <code>/about</code>.
      </p>
      <div className="hero-actions">
        <Link className="btn btn-primary" href="/">Back home</Link>
      </div>
    </section>
  );
}
