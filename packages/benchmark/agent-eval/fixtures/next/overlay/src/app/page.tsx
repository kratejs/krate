import Link from "next/link";
import Counter from "@/components/Counter";

export default function Home() {
  return (
    <>
      <section className="hero">
        <div className="hero-badge">Static - Server - Client</div>
        <h1 className="hero-title">You just built an app.</h1>
        <p className="hero-subtitle">
          This page is rendered ahead of time. The counter below is interactive.
        </p>
        <div className="hero-actions">
          <Link className="btn btn-primary" href="/about">Learn more</Link>
        </div>
      </section>

      <section className="demo">
        <div className="demo-card">
          <h2>Try the counter</h2>
          <Counter />
        </div>
      </section>
    </>
  );
}
