#!/usr/bin/env node
// Runs a capture through the moving-mesh codec: bandwidth before and after, encode time, and proof the decoder agrees.
//   codec-check.mjs capture.zst [zstd level]
import { constants as z, createZstdCompress } from 'node:zlib'
import { Op, records } from './protocol.mjs'
import { replay } from './replay.mjs'
import { Layouts, within } from './packer.mjs'
import { History, STRIDE, decode, encode } from '../web/rigid.js'
const [file, level = 3] = process.argv.slice(2)
const make = () => {
  const c = { bytes: 0, stream: createZstdCompress({ params: { [z.ZSTD_c_compressionLevel]: +level, [z.ZSTD_c_windowLog]: 23 } }) }
  c.stream.on('data', d => { c.bytes += d.length })
  c.add = async parts => { const before = c.bytes; for (const p of parts) c.stream.write(p); await new Promise(r => c.stream.flush(z.ZSTD_e_flush, r)); return c.bytes - before }
  return c
}
const plain = make(), packed = make(), sender = new History(), receiver = new History(), scenes = {}
const layouts = new Layouts()
let name = 'startup', worst = 0, checked = 0, exact = 0
const bytesOf = a => Buffer.from(a.buffer, a.byteOffset, a.byteLength)
for await (const chunk of replay(file)) {
  const s = scenes[name] ??= { frames: 0, before: 0, after: 0, ms: [], raw: 0, total: 0, runs: 0 }
  const out = [], columns = [[], [], [], [], []] // records, controls, matrices, raw vertices: like with like compresses better
  let ms = 0, next, copied = 0
  const moving = layouts.scan(chunk)
  records(chunk, (op, at, n) => {
    if (op === Op.MARK) next = chunk.toString('utf8', at + 4, at + 4 + chunk.readUInt32LE(at))
    if (op === Op.FRAME_STATS) { s.frames++; sender.endFrame(); receiver.endFrame() }
    if (op !== Op.BUF_DATA || !moving.has(chunk.readUInt32LE(at)) || chunk.readUInt32LE(at + 4) % STRIDE) return
    const whole = Math.floor((n - 12) / STRIDE) * STRIDE, words = new Uint32Array(whole / 4), ranges = within(moving.get(chunk.readUInt32LE(at)), chunk.readUInt32LE(at + 4) / STRIDE, whole / STRIDE)
    if (!ranges.length) return
    bytesOf(words).set(chunk.subarray(at + 12, at + 12 + whole))
    const start = performance.now(), result = encode(sender, words, ranges)
    ms += performance.now() - start
    if (!result) return
    const control = Int32Array.from(result.control), matrices = new Int16Array(result.matrices.length * 12)
    result.matrices.forEach((m, i) => matrices.set(m, i * 12))
    const tints = Uint32Array.from(result.tints), raw = new Uint32Array(result.raw.reduce((a, r) => a + r.length, 0))
    let to = 0
    for (const r of result.raw) { raw.set(r, to); to += r.length }
    const back = decode(receiver, control, matrices, tints, raw), got = new Float32Array(back.buffer, back.byteOffset, back.length / 4), want = new Float32Array(words.buffer)
    if (back.length !== whole) throw new Error('decoder lost vertices')
    const gotWords = new Uint32Array(got.buffer, got.byteOffset, got.length)
    const lossy = new Uint8Array(whole / STRIDE)
    for (const [a, b] of ranges) lossy.fill(1, a, b)
    for (let v = 0; v < words.length; v += 9) {
      if (!lossy[v / 9]) { for (let k = 0; k < 9; k++) if (words[v + k] !== gotWords[v + k]) throw new Error('changed data that is not a moving mesh'); exact++; continue }
      if (![0, 1, 2].every(k => Math.abs(want[v + k]) < 1e5 && (want[v + k] === 0 || Math.abs(want[v + k]) > 1e-20))) throw new Error('not a position: ' + want.slice(v, v + 3))
      for (let k = 0; k < 3; k++) if (words[v + k] !== gotWords[v + k]) worst = Math.max(worst, Math.abs(got[v + k] - want[v + k]) / Math.max(.5, Math.abs(want[v]), Math.abs(want[v + 1]), Math.abs(want[v + 2])))
      for (let k = 3; k < 8; k++) if (words[v + k] !== gotWords[v + k]) throw new Error('static attribute differs')
      checked++
    }
    s.total += whole; s.raw += raw.byteLength; s.runs += matrices.length / 12
    out.push(chunk.subarray(copied, at + 12)); copied = at + 12 + whole
    columns[1].push(bytesOf(control)); columns[2].push(bytesOf(matrices)); columns[3].push(bytesOf(tints)); columns[4].push(bytesOf(raw))
  })
  out.push(chunk.subarray(copied))
  s.before += await plain.add([chunk])
  s.after += await packed.add([...out, ...columns.flat()])
  s.ms.push(ms)
  if (next) name = next
}
const at60 = (s, b) => (b * 8 * 60 / s.frames / 1e6).toFixed(1).padStart(6)
console.log('scene         Mbps at 60 fps: before  after | sent raw | matrices/frame | encode ms p50 p95')
for (const [k, s] of Object.entries(scenes)) if (s.frames > 20 && !k.startsWith('settle')) {
  s.ms.sort((a, b) => a - b)
  console.log(k.padEnd(28), at60(s, s.before), at60(s, s.after), '|', `${(100 * s.raw / Math.max(1, s.total)).toFixed(0)}%`.padStart(5), '|', (s.runs / s.frames).toFixed(0).padStart(6), '|', s.ms[s.ms.length >> 1].toFixed(2), s.ms[Math.floor(s.ms.length * .95)].toFixed(2))
}
console.log(`${checked} moving vertices and ${exact} vertex-sized pieces of other data decoded, the latter all bit for bit; worst error ${(worst * 1080 / 1.2).toFixed(3)} px at 1080p`)
