import { describe, expect, it } from "vitest";
import { HEAD_CLOSE, HEAD_OPEN, mergeHead, setStartTagAttrs, splitDocTags, takeHead } from "./head-tags.js";

const DOC = '<!DOCTYPE html><html lang="en"><head><title>Base</title></head><body class="base"><div id="root">x</div></body></html>';

describe("document attributes from <Head>", () => {
  it("splits <html> and <body> out of a head fragment, later elements winning", () => {
    const { rest, html, body } = splitDocTags('<meta name="a" content="b"><html lang="fr" class="a"></html><html class="b"></html><body data-x="1"></body>');
    expect(rest).toBe('<meta name="a" content="b">');
    expect(Object.fromEntries(html)).toEqual({ lang: "fr", class: "b" });
    expect(Object.fromEntries(body)).toEqual({ "data-x": "1" });
  });

  it("sets attributes on the document elements and escapes values", () => {
    const out = mergeHead(DOC, "", '<html class="dark" data-q="a&quot;b"></html><body class="font-sans"></body>');
    expect(out).toContain('<html class="dark" data-q="a&quot;b" lang="en">');
    expect(out).toContain('<body class="font-sans">');
    expect(out).not.toContain("</html></html>");
  });

  it("keeps the other attributes of a start tag", () => {
    expect(setStartTagAttrs('<body a="1" b="2">', "body", new Map([["b", "3"]]))).toBe('<body a="1" b="3">');
  });

  it("flows from a request-time <Head> through takeHead", () => {
    const split = takeHead("<main>" + HEAD_OPEN + '<html class="dark"></html><title>T</title>' + HEAD_CLOSE + "</main>");
    expect(mergeHead(DOC, split.title, split.head)).toContain('<html class="dark" lang="en">');
  });
});

describe("media-qualified meta tags", () => {
  const light = '<meta name="theme-color" content="#fff" media="(prefers-color-scheme: light)">';
  const dark = '<meta name="theme-color" content="#000" media="(prefers-color-scheme: dark)">';
  const doc = `<!DOCTYPE html><html><head>${light}</head><body></body></html>`;

  it("keeps the light and dark theme-color apart", () => {
    const out = mergeHead(doc, "", dark);
    expect(out).toContain("#fff");
    expect(out).toContain("#000");
  });

  it("still replaces a tag with the same name and media", () => {
    const out = mergeHead(doc, "", light.replace("#fff", "#111"));
    expect(out).toContain("#111");
    expect(out).not.toContain("#fff");
  });
});

describe("merging again", () => {
  it("gives each head, title and fragment its own result, and the rest of the document as it is", () => {
    const doc = (body: string) => `<html><head><title>Base</title></head><body>${body}</body></html>`;
    const link = '<link rel="stylesheet" href="/a.css">';
    for (const body of ["one", "two"]) {
      expect(mergeHead(doc(body), "", link)).toBe(`<html><head><title>Base</title>${link}</head><body>${body}</body></html>`);
      expect(mergeHead(doc(body), "T", link)).toBe(`<html><head><title>T</title>${link}</head><body>${body}</body></html>`);
      expect(mergeHead(doc(body), "T", "")).toBe(`<html><head><title>T</title></head><body>${body}</body></html>`);
    }
  });

  it("finds the end of a head with letters whose lower case is longer", () => {
    const doc = "<html><head><title>\u0130\u0130\u0130</title></HEAD><body>x</body></html>";
    expect(mergeHead(doc, "", '<meta name="a" content="b">')).toBe(doc.replace("</HEAD>", '<meta name="a" content="b"></HEAD>'));
  });
});

describe("font preloads", () => {
  it("keeps the page's own link to a font the build preloads", () => {
    const font = (name: string, type = ' type="font/woff2"') => `<link rel="preload" as="font"${type} href="/${name}.woff2" crossorigin>`;
    const doc = DOC.replace("</head>", font("a") + font("b") + "</head>");
    const out = mergeHead(doc, "", font("a", ""));
    expect(out.match(/\/a\.woff2/g)).toHaveLength(1);
    expect(out).toContain(font("a", ""));
    expect(out).toContain(font("b"));
  });
});
