import { describe, expect, it } from "vitest";
import { applyDynamicRouteParams } from "./handler-routing.js";

const html = (body: string) => `<html><head></head><body>${body}</body></html>`;
const body = (s: string) => s.slice(s.indexOf("<body>") + 6, s.indexOf("</body>"));

describe("a dynamic route's fallback template", () => {
  it("fills each param for the place it is in", () => {
    const out = applyDynamicRouteParams(
      html(`<b>__KRATE_PARAM_id__</b><i data-krate-cap="{&quot;id&quot;:&quot;__KRATE_PARAMJSON_id__&quot;}"></i><a href="/v/__KRATE_PARAMURL_id__">x</a>`),
      { id: "a\"\\<é\u2028" },
    );
    expect(body(out)).toContain("<b>a&#34;\\&lt;é\u2028</b>");
    const cap = /data-krate-cap="([^"]*)"/.exec(out)![1].replace(/&quot;|&#34;/g, '"').replace(/&lt;/g, "<");
    expect(JSON.parse(cap)).toEqual({ id: "a\"\\<é\u2028" });
    expect(out).toContain('href="/v/a%22%5C%3C%C3%A9%E2%80%A8"');
  });

  it("does not fill what a value says", () => {
    const out = applyDynamicRouteParams(html("__KRATE_PARAM_a__ __KRATE_PARAM_b__ $& __KRATE_PARAMURL_c__"), {
      a: "__KRATE_PARAM_b__",
      b: "$&</script>",
      c: "x/y z",
    });
    expect(body(out)).toBe("__KRATE_PARAM_b__ $&amp;&lt;/script&gt; $& x/y%20z");
  });
});
