export const metadata = { title: "404: This page could not be found." };

const css = `
.krate-404 { font-family: system-ui, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; height: 100vh; text-align: center; display: flex; flex-direction: column; align-items: center; justify-content: center; color: #000; background: #fff; }
.krate-404 h1 { display: inline-block; margin: 0 20px 0 0; padding: 0 23px 0 0; font-size: 24px; font-weight: 500; vertical-align: top; line-height: 49px; border-right: 1px solid rgba(0, 0, 0, 0.3); }
.krate-404 h2 { display: inline-block; margin: 0; font-size: 14px; font-weight: 400; line-height: 49px; }
@media (prefers-color-scheme: dark) {
  .krate-404 { color: #fff; background: #000; }
  .krate-404 h1 { border-right-color: rgba(255, 255, 255, 0.3); }
}
`;

export default function NotFound() {
  return (
    <div className="krate-404">
      <style>{css}</style>
      <div>
        <h1>404</h1>
        <h2>This page could not be found.</h2>
      </div>
    </div>
  );
}
