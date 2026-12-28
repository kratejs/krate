// Batch esbuild normalizer for the Rust conformance test, the oracle half of
// packages/compiler/internal/conformance normalize(). Options mirror Go's.
//
// stdin:  {"items": [{"src": "...", "jsx": bool, "minifySyntax": bool}, ...]}
// stdout: {"esbuild": "<version>", "results": [{"code": "..."} | {"error": "..."}, ...]}
//
// esbuild is loaded from $KRATE_ESBUILD when set, else from
// packages/runtime/node_modules/esbuild in this checkout.
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const here = path.dirname(fileURLToPath(import.meta.url))
const repo = path.resolve(here, '../../..')
const modPath = process.env.KRATE_ESBUILD || path.join(repo, 'packages/runtime/node_modules/esbuild')
const esbuild = createRequire(import.meta.url)(modPath)

const chunks = []
for await (const c of process.stdin) chunks.push(c)
const input = JSON.parse(Buffer.concat(chunks).toString('utf8'))

const results = input.items.map(({ src, jsx, minifySyntax }) => {
  try {
    const res = esbuild.transformSync(src, {
      loader: jsx ? 'jsx' : 'js',
      jsx: 'transform',
      jsxFactory: 'h',
      jsxFragment: 'F',
      minifyWhitespace: true,
      minifySyntax: !!minifySyntax,
      minifyIdentifiers: false,
      target: 'esnext',
      legalComments: 'none',
      charset: 'utf8',
      logLevel: 'silent',
      sourcefile: 'input.js',
    })
    return { code: res.code.trim() }
  } catch (err) {
    const text = err && err.errors && err.errors.length ? err.errors[0].text : String(err && err.message)
    return { error: text }
  }
})

process.stdout.write(JSON.stringify({ esbuild: esbuild.version, results }))
