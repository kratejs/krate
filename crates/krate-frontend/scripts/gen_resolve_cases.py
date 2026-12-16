import json, os, sys

root = sys.argv[1]  # crates/krate-frontend/tests/fixtures/resolve
cases = []
def add(**kw):
    cases.append(kw)

IDX = "project/src/index.tsx"
specs_bundler = [
    "./util", "./util.ts", "./jsfile.js", "./x.mjs", "./c.cjs", "./jsx-src.jsx", "./both.js", "./both",
    "./Button", "./Button/", "./comp", "./comp/Card", "./emptydir", "./md", "./mdx", "./page", "./page.md",
    "./notes", "./style.css", "./style", "./data", "./data.json", "./image.png", "./raw.txt", "./raw.txt?raw",
    "./nope", "../package.json", "./sym-link", "./comp-link", "./comp-link/Card", "./dualext", ".", "./", "..",
    "@/util", "@/comp", "@/Button", "@/jsfile.js", "@/lib", "@", "@/", "~lib", "~libdir", "~lib/a",
    "@multi/a", "@multi/index", "@deep/x/Card", "@none/x", "starred", "plain", "plain/lib/extra",
    "baseonly/thing", "baseonly/dir", "baseonly/missing",
    "modfield", "browserfield", "browsermap", "browsermap/lib/fs", "browsermap/lib/fs.js", "browsermap/lib/off",
    "browsernull", "noentry", "nojson-ts", "badjson", "mainnum", "mainmissing", "withdir",
    "exp-string", "exp-string/other", "exp-cond", "exp-reqonly", "exp-reqonly/s",
    "exp-sub", "exp-sub/feature", "exp-sub/utils/a", "exp-sub/utils/deep/b", "exp-sub/utils/theme.css",
    "exp-sub/utils/a.css", "exp-sub/utils/x/y", "exp-sub/internal/secret", "exp-sub/array", "exp-sub/arrnull",
    "exp-sub/package.json", "exp-sub/nested", "exp-sub/blocked", "exp-sub/ext/e", "exp-sub/ext/e.ts",
    "exp-sub/dir/one", "exp-sub/star-one", "exp-sub/num", "exp-sub/dup", "exp-sub/missing", "exp-sub/nothing",
    "@scope/pkg", "@scope/pkg/sub", "@scope/pkg/other", "@scope/plain", "@scope/plain/lib/other", "@scope",
    "@scope/", "outer", "inner", "selfref", "linked", "linked/util", "storepkg",
    "react", "react-dom", "react-dom/client", "react/jsx-runtime", "@radix-ui/react-slot",
    "@krate/runtime", "@krate/runtime/server", "@krate/components", "@krate/components/sub",
    "@krate/components/code.css", "krate/components", "krate/components/sub", "@krate/three",
    "@krate/three/engine", "@krate/linkedkrate", "krate/content", "krate/missing",
    "#util", "#lib/a", "#lib/index", "#dep", "#dep/extra", "#cond", "#null", "#arr", "#req", "#missing", "#nope",
    "fs", "node:fs", "test", "  plain  ", "", "/abs/path", "https://x.test/a.js", "cloudflare:sockets",
]
for dev in (False, True):
    for s in specs_bundler:
        add(fn="bundler", importer=IDX, spec=s, dev=dev)
for s in ["plain", "browserfield", "browsermap", "exp-sub", "exp-sub/nested", "exp-sub/feature", "exp-sub/blocked",
          "react", "@krate/runtime/server", "@/util", "./util", "linked", "storepkg", "exp-cond", "modfield"]:
    for dev in (False, True):
        add(fn="bundlerNode", importer=IDX, spec=s, dev=dev)
for s in ["@/util", "./util", "~lib", "@multi/a", "plain", "react", "#cond", "baseonly/thing", "starred",
          "@krate/runtime/server", "exp-sub"]:
    add(fn="importResolver", importer=IDX, spec=s)
    add(fn="resolveImport", importer=IDX, spec=s)
    add(fn="resolveAlias", importer=IDX, spec=s)

conds = ["client", "clientDev", "server", "serverDev"]
nm_specs = ["exp-sub", "exp-sub/feature", "exp-sub/nested", "exp-sub/blocked", "browserfield", "browsermap",
            "browsermap/lib/fs", "exp-cond", "exp-reqonly", "exp-reqonly/s", "@krate/runtime/server",
            "plain", "linked", "storepkg", "selfref/a", "inner", "@scope/pkg/sub", "missing-pkg"]
for c in conds:
    for s in nm_specs:
        add(fn="nodeModule", dir="project/src", spec=s, conds=c)
# nested node_modules, pnpm store neighbours and self references
add(fn="nodeModule", dir="project/node_modules/outer", spec="inner", conds="client")
add(fn="nodeModule", dir="project/node_modules/outer/lib", spec="inner", conds="client")
add(fn="nodeModule", dir="project/node_modules/storepkg", spec="storedep", conds="client")
add(fn="nodeModule", dir="project/node_modules/selfref/sub", spec="selfref", conds="client")
add(fn="nodeModule", dir="project/node_modules/selfref/sub", spec="selfref/a", conds="client")
add(fn="nodeModule", dir="project/node_modules/selfref/sub", spec="selfref/missing", conds="client")
add(fn="nodeModule", dir="project/node_modules/selfnoexp/sub", spec="selfnoexp", conds="client")
add(fn="nodeModule", dir="project/node_modules/@krate/three/src", spec="@krate/three/engine", conds="client")
add(fn="nodeModule", dir="linked-src/src", spec="linked/util", conds="client")
add(fn="nodeModule", dir="project/src", spec="@krate/linkedkrate", conds="client")
for c in conds:
    for s in ["#util", "#lib/a", "#lib/x", "#dep", "#dep/extra", "#cond", "#null", "#arr", "#req", "#missing", "#nope", "#"]:
        add(fn="packageImport", dir="project/src", spec=s, conds=c)
add(fn="packageImport", dir="project/node_modules/plain/lib", spec="#util", conds="client")

for c in ["project/src/util", "project/src/util.ts", "project/src/Button", "project/src/comp", "project/src/md",
          "project/src/emptydir", "project/src/nope", "project/src/sym-link", "project/src/./lib/../util",
          "project/node_modules/withdir/lib", "project/src/data"]:
    add(fn="file", path=c)
for d in ["project/node_modules/plain", "project/node_modules/exp-sub", "project/node_modules/browserfield",
          "project/node_modules/browsermap", "project/node_modules/noentry", "project/node_modules/mainmissing",
          "project/node_modules/badjson", "project/node_modules/mainnum", "project/node_modules/exp-cond",
          "project/node_modules/nothing-here"]:
    add(fn="packageDir", path=d)
    add(fn="readPkgJSON", path=d)
for p in ["project/node_modules/plain/lib/main.js", "project/node_modules/@scope/pkg/index.js",
          "project/node_modules/@scope", "project/src/util.ts", "project/node_modules/outer/node_modules/inner/in.js",
          "project/node_modules/plain"]:
    add(fn="packageDirOf", path=p)
for p in ["project/node_modules/plain/lib/main.js", "project/node_modules/tssrc/index.ts",
          "project/node_modules/tssrc/types.d.ts", "project/node_modules/tssrc/x.mts", "project/node_modules/tssrc/x.cts",
          "project/node_modules/tssrc/x.TSX", "project/node_modules/@krate/components/index.tsx",
          "project/node_modules/@krate/three/src/engine/index.ts", "project/node_modules/@krate/three/src/Canvas.tsx",
          "project/node_modules/vendored/dist/a.ts", "project/node_modules/vendored/src/a.ts",
          "project/node_modules/vendored/lib/x.js", "project/node_modules/vendored/lib/x.jsx",
          "project/node_modules/badvendor/src/a.js", "project/node_modules/plain", "project/node_modules/@krate/x",
          "project/node_modules/@scope", "project/src/util.ts", "project/node_modules/nojson-ts/index.ts"]:
    add(fn="isCompiledDependency", path=p)
for s in ["crypto", "fs/promises", "node:fs", "node:test", "path", "test", "react", "node:", "fs/extra",
          "crypto-js", "", "zlib", "sys", "node:sqlite", "util/types"]:
    add(fn="isNodeBuiltin", spec=s)
for raw in ['', '"./krate.config.ts"', '{"plugin":"x"}', '{"vendor":["src/engine/","./lib/x.js"]}',
            '{"vendor":"src/engine/"}', '{"vendor":["../outside/"]}', '{"vendor":["/abs/"]}', '{"vendor":[""]}',
            '{"vendor":null}', '{"vendor":[null]}', '{"vendor":[1]}', '{"Vendor":["a/"]}', '{"vendor":["a/b/../c"]}',
            '{"vendor":["  ./x  "]}', '{"vendor":[".."]}', 'null', '[]']:
    add(fn="vendorPrefixes", raw=raw)
for raw, rel in [('{"vendor":["src/engine/"]}', "src/engine/a.js"), ('{"vendor":["src/engine/"]}', "src/enginex"),
                 ('{"vendor":["lib/x.js"]}', "lib/x.js"), ('{"vendor":["lib/x.js"]}', "lib/x.js/y"),
                 ('{"vendor":["lib/x.js"]}', "lib/x.jsx"), ('{"vendor":"bad"}', "bad")]:
    add(fn="isVendorPath", raw=raw, rel=rel)

json.dump(cases, open(os.path.join(root, "cases.json"), "w"), indent=1)
print(len(cases))
