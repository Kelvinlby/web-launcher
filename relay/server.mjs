#!/usr/bin/env node
// Phase 0 relay: serves the page, streams frames to one browser and passes its input back to the game.
//   server.mjs                      waits for the game on run/relay.sock; the game waits for the browser
//   server.mjs --replay file.zst    plays a capture at its recorded speed
// The stream is one endless zstd HTTP response, which browsers decompress natively. Listens on this machine only.
import { createServer } from 'node:http'
import { createHash } from 'node:crypto'
import { createServer as createSocketServer } from 'node:net'
import { readFileSync, rmSync } from 'node:fs'
import { join, normalize } from 'node:path'
import { fileURLToPath } from 'node:url'
import { constants as z, createZstdCompress } from 'node:zlib'
import { Op, chunks, records } from './protocol.mjs'
import { Packer } from './packer.mjs'
import { replay } from './replay.mjs'
import { Translator } from './translate.mjs'

const root = fileURLToPath(new URL('..', import.meta.url))
const replayFile = process.argv[2] === '--replay' ? process.argv[3] : null
const port = +(process.env.PORT ?? 8770), delay = +(process.env.DELAY ?? 0) // DELAY: one-way network delay to imitate, in ms
const types = { html: 'text/html', js: 'text/javascript', css: 'text/css' }
const sleep = ms => new Promise(r => setTimeout(r, ms))
let game, gameArrived
const nextGame = () => new Promise(r => { gameArrived = r })
let waiting = nextGame(), acknowledged = 0, wake = () => {}
const stats = { frames: 0, bytes: 0, encodeMs: 0, compressMs: 0 }

if (!replayFile) {
  const path = process.env.SOCKET ?? join(root, 'run/relay.sock')
  rmSync(path, { force: true })
  createSocketServer(socket => { game = socket; socket.on('error', () => {}); gameArrived(socket) }).listen(path)
}

async function stream(res) {
  res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-encoding': 'zstd', 'cache-control': 'no-store' })
  const zstd = createZstdCompress({ params: { [z.ZSTD_c_compressionLevel]: 3, [z.ZSTD_c_windowLog]: 23 } }) // 23 is the most browsers accept
  let open = true, sent = 0, due = 0, speed = +(process.env.SPEED ?? 1)
  res.on('close', () => { open = false; wake() })
  zstd.on('data', d => { stats.bytes += d.length; delay ? setTimeout(() => res.write(d), delay) : res.write(d) })
  const translator = new Translator(), packer = new Packer(translator)
  acknowledged = 0
  for await (const chunk of replayFile ? replay(replayFile) : chunks(game ?? await waiting)) {
    if (!open) break
    const { parts, frame } = await packer.pack(chunk)
    const length = Buffer.alloc(4), start = performance.now()
    length.writeUInt32LE(parts.reduce((a, p) => a + p.length, 0))
    zstd.write(length)
    for (const p of parts) zstd.write(p)
    await new Promise(done => zstd.flush(z.ZSTD_e_flush, done))
    stats.compressMs += performance.now() - start
    stats.encodeMs = packer.encodeMs
    if (!frame) continue
    stats.frames++
    sent++
    // At most a few frames under way: a slow link lowers the frame rate instead of building up delay.
    while (open && sent - acknowledged > 3 + Math.ceil(delay * 2 / 16)) await new Promise(r => { wake = r; setTimeout(r, 1000) })
    if (replayFile) {
      let wall = 0
      records(chunk, (op, at) => { if (op === Op.FRAME_STATS) wall = chunk.readUInt32LE(at + 4) / 1000 })
      due = Math.max(due + Math.min(wall, 100) / speed, performance.now() - 50)
      if (due > performance.now()) await sleep(due - performance.now())
    }
  }
  translator.close()
  if (open) zstd.end(() => setTimeout(() => res.end(), delay + 50))
  if (!replayFile) { game?.destroy(); game = null; waiting = nextGame() }
}

/** What the page sends: {u32 frames drawn, input for the game}. */
function received(message) {
  if (message.length < 4) return
  acknowledged = message.readUInt32LE(0)
  wake()
  if (message.length > 4 && game) game.write(message.subarray(4))
}

/** The receiving half of a WebSocket (RFC 6455), which is all the page needs. */
function webSocket(req, socket) {
  // Another site open in the same browser must not be able to steer the game.
  if (!req.headers.origin || new URL(req.headers.origin).host !== req.headers.host || req.url !== '/up') return socket.destroy()
  const accept = createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64')
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`)
  socket.setNoDelay(true)
  let buffer = Buffer.alloc(0)
  socket.on('error', () => {}).on('data', data => {
    buffer = Buffer.concat([buffer, data])
    while (buffer.length >= 6) {
      let length = buffer[1] & 127, at = 2
      if (length === 126) { if (buffer.length < 8) return; length = buffer.readUInt16BE(2); at = 4 } else if (length === 127) return socket.destroy()
      if (buffer.length < at + 4 + length) return
      const mask = buffer.subarray(at, at + 4), message = Buffer.from(buffer.subarray(at + 4, at + 4 + length)), opcode = buffer[0] & 15
      for (let i = 0; i < length; i++) message[i] ^= mask[i & 3]
      buffer = buffer.subarray(at + 4 + length)
      if (opcode === 8) return socket.end()
      if (opcode === 2) delay ? setTimeout(received, delay, message) : received(message)
    }
  })
}

const post = req => new Promise(done => { const parts = []; req.on('data', d => parts.push(d)).on('end', () => done(Buffer.concat(parts))) })
createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost')
  // Another site open in the same browser must not be able to steer the game.
  if (req.method === 'POST' && req.headers.origin && new URL(req.headers.origin).host !== req.headers.host) return res.writeHead(403).end()
  if (url.pathname === '/stream') return stream(res).catch(e => { console.error(e); res.destroy() })
  if (url.pathname === '/stats') return res.end(JSON.stringify(stats))
  if (url.pathname === '/report' && req.method === 'POST') { console.log('[page]', (await post(req)).toString()); return res.writeHead(204).end() }
  const file = normalize(url.pathname === '/' ? '/index.html' : url.pathname)
  try {
    const body = readFileSync(join(root, 'web', file))
    res.writeHead(200, { 'content-type': types[file.split('.').pop()] ?? 'application/octet-stream', 'cache-control': 'no-store' }).end(body)
  } catch { res.writeHead(404).end() }
}).on('upgrade', webSocket).listen(port, '127.0.0.1', () => console.log(`http://localhost:${port}`))
