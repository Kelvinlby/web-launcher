#!/usr/bin/env node
// Draws two packed streams of the same session side by side in a browser and compares the pictures.
//   compare.mjs a.zst b.zst [port]     then open the address it prints; ?every=N compares every Nth frame (default 10)
// Packed streams come from `weblauncher measure --from capture.zst --out a.zst`.
import { createReadStream, readFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { fileURLToPath } from 'node:url'

const [a, b, port = 8790] = process.argv.slice(2), root = fileURLToPath(new URL('..', import.meta.url))
const files = { '/': ['tests/compare.html', 'text/html'], '/renderer.js': ['web/renderer.js', 'text/javascript'], '/rigid.js': ['web/rigid.js', 'text/javascript'] }
createServer((req, res) => {
  const path = new URL(req.url, 'http://localhost').pathname
  if (path === '/a' || path === '/b') {
    res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-encoding': 'zstd', 'cache-control': 'no-store' })
    return createReadStream(path === '/a' ? a : b).pipe(res)
  }
  const file = files[path]
  file ? res.writeHead(200, { 'content-type': file[1], 'cache-control': 'no-store' }).end(readFileSync(root + file[0])) : res.writeHead(404).end()
}).listen(port, '127.0.0.1', () => console.log(`http://localhost:${port}`))
