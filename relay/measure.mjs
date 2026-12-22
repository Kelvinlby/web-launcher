#!/usr/bin/env node
// Stands in for the browser and reports what each benchmark scene costs: bytes by kind, compressed bandwidth, render-thread CPU.
//   measure.mjs [socket] [report.json]     CAPTURE=file.zst also keeps the session, as length-prefixed chunks, for replay
import { createServer } from 'node:net'
import { createWriteStream, rmSync, writeFileSync } from 'node:fs'
import { constants as z, createZstdCompress } from 'node:zlib'
import { Op, chunks, opName, records } from './protocol.mjs'

const [socketPath = 'run/relay.sock', report = 'run/report.json'] = process.argv.slice(2)

/** One zstd stream for the whole session: a large window finds last frame's data again, which is the delta coding. */
class Compressor {
  constructor(level, windowLog) {
    this.name = `zstd${level}/w${windowLog}`
    this.bytes = 0
    this.ns = 0n
    this.stream = createZstdCompress({ params: { [z.ZSTD_c_compressionLevel]: level, [z.ZSTD_c_windowLog]: windowLog } })
    this.stream.on('data', d => { this.bytes += d.length })
  }
  async add(chunk) {
    const before = this.bytes, start = process.hrtime.bigint()
    this.stream.write(chunk)
    await new Promise(done => this.stream.flush(z.ZSTD_e_flush, done))
    this.ns += process.hrtime.bigint() - start
    return this.bytes - before
  }
}

const compressors = [new Compressor(1, 23), new Compressor(3, 25)]
const capture = process.env.CAPTURE && createZstdCompress({ params: { [z.ZSTD_c_compressionLevel]: 1, [z.ZSTD_c_windowLog]: 24 } })
const captured = capture && new Promise(done => capture.pipe(createWriteStream(process.env.CAPTURE)).on('finish', done))
const keep = async chunk => {
  const length = Buffer.alloc(4)
  length.writeUInt32LE(chunk.length)
  capture.write(length)
  if (!capture.write(chunk)) await new Promise(done => capture.once('drain', done))
}
const scenes = new Map()
let scene
const enter = name => {
  if (!scenes.has(name)) scenes.set(name, { frames: 0, raw: 0, kinds: {}, draws: 0, cpu: [], wall: [], blocked: 0, sent: compressors.map(() => 0), perFrame: [] })
  scene = scenes.get(name)
}
enter('startup')
const USAGE = { 32: 'vertex', 64: 'index', 128: 'uniform', 256: 'texel' }

async function serve(socket) {
  for await (const chunk of chunks(socket)) {
    if (capture) await keep(chunk)
    let next
    const here = scene
    records(chunk, (op, at, length) => {
      const kind = op === Op.BUF_DATA ? `data:${USAGE[chunk.readUInt32LE(at + 8)] ?? 'other'}` : op === Op.TEX_DATA ? 'data:texture' : opName[op]
      here.kinds[kind] = (here.kinds[kind] ?? 0) + length + 8
      if (op === Op.DRAW_INDEXED) here.draws += length / 20
      else if (op === Op.DRAW) here.draws += length / 16
      else if (op === Op.MARK) next = chunk.toString('utf8', at + 4, at + 4 + chunk.readUInt32LE(at))
      else if (op === Op.FRAME_STATS) {
        here.frames++
        here.cpu.push(chunk.readUInt32LE(at))
        here.wall.push(chunk.readUInt32LE(at + 4))
        here.blocked += chunk.readUInt32LE(at + 8)
      }
    })
    here.raw += chunk.length
    const sizes = []
    for (const c of compressors) sizes.push(await c.add(chunk))
    sizes.forEach((s, i) => { here.sent[i] += s })
    here.perFrame.push(sizes[0])
    if (next) { print(here); enter(next) }
  }
}

const q = (list, p) => list.length ? [...list].sort((a, b) => a - b)[Math.min(list.length - 1, Math.floor(list.length * p))] : 0
function print(s) {
  const name = [...scenes].find(([, v]) => v === s)[0], seconds = s.wall.reduce((a, b) => a + b, 0) / 1e6
  if (!s.frames) return
  const mbps = bytes => (bytes * 8 / seconds / 1e6).toFixed(1)
  const at60 = bytes => (bytes * 8 * 60 / s.frames / 1e6).toFixed(1)
  s.summary = { seconds, fps: s.frames / seconds, drawsPerFrame: s.draws / s.frames, rawPerFrame: s.raw / s.frames,
    mbps: Object.fromEntries(compressors.map((c, i) => [c.name, +mbps(s.sent[i])])), mbpsAt60: Object.fromEntries(compressors.map((c, i) => [c.name, +at60(s.sent[i])])),
    cpuMs: { p50: q(s.cpu, .5) / 1e3, p95: q(s.cpu, .95) / 1e3 }, frameKB: { p50: q(s.perFrame, .5) / 1e3, p95: q(s.perFrame, .95) / 1e3 } }
  const top = Object.entries(s.kinds).sort((a, b) => b[1] - a[1]).slice(0, 6).map(([k, v]) => `${k} ${(v / s.frames / 1e3).toFixed(1)}K`).join(', ')
  console.log(`${name.padEnd(17)} ${s.frames}f ${s.summary.fps.toFixed(0)}fps cpu ${s.summary.cpuMs.p50.toFixed(1)}/${s.summary.cpuMs.p95.toFixed(1)}ms draws ${s.summary.drawsPerFrame.toFixed(0)}`
    + ` raw ${(s.raw / s.frames / 1e3).toFixed(0)}K/f | Mbps ${compressors.map((c, i) => `${c.name} ${mbps(s.sent[i])}`).join(' ')} | ${top}`)
}

rmSync(socketPath, { force: true })
const server = createServer(async socket => {
  try { await serve(socket) } catch (e) { console.error(e) }
  print(scene)
  console.log('compress ms/frame:', compressors.map(c => `${c.name} ${(Number(c.ns) / 1e6 / [...scenes.values()].reduce((a, s) => a + s.frames, 1)).toFixed(2)}`).join(' '))
  writeFileSync(report, JSON.stringify(Object.fromEntries([...scenes].map(([k, v]) => [k, { ...v.summary, kinds: v.kinds, frames: v.frames }])), null, 1))
  if (capture) { capture.end(); await captured }
  process.exit(0)
}).listen(socketPath)
