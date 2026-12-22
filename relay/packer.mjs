// Turns the game's chunks into what the browser gets: shaders as WGSL, moving meshes as matrices. The rest passes through.
import { Op, records } from './protocol.mjs'
import { History, STRIDE, encode } from '../web/rigid.js'

const PACKED = 40
const align = n => n + 3 & ~3
const u32 = (...values) => { const b = Buffer.alloc(values.length * 4); values.forEach((v, i) => b.writeUInt32LE(v >>> 0, i * 4)); return b }
const bytesOf = a => Buffer.from(a.buffer, a.byteOffset, a.byteLength)

/** Finds, for each buffer, which vertices a chunk's draws read in the moving-mesh layout. Buffers mix layouts; only the draws tell. */
export class Layouts {
  #strides = new Map()
  /** Map of buffer id to sorted, merged [from, to) vertex ranges. */
  scan(chunk) {
    const found = new Map()
    let stride = 0, buffer = 0, offset = 0
    records(chunk, (op, at, n) => {
      if (op === Op.PIPE_CREATE) {
        const info = JSON.parse(chunk.toString('utf8', at + 8, at + 8 + chunk.readUInt32LE(at + 4))), a = info.attributes.filter(a => a.slot === 0)
        const moving = info.vertexBuffers.length === 1 && info.vertexBuffers[0].stride === STRIDE && a.some(a => a.offset === 0 && a.format === 'RGB32_FLOAT')
        this.#strides.set(chunk.readUInt32LE(at), moving ? STRIDE : 0)
      } else if (op === Op.PASS_BEGIN) stride = buffer = 0
      else if (op === Op.SET_PIPE) stride = this.#strides.get(chunk.readUInt32LE(at))
      else if (op === Op.VERTEX_BUFFER && chunk.readUInt32LE(at) === 0) { buffer = chunk.readUInt32LE(at + 4); offset = chunk.readUInt32LE(at + 8) }
      else if (op === Op.DRAW_INDEXED && stride && buffer && offset % STRIDE === 0) {
        if (!found.has(buffer)) found.set(buffer, [])
        for (let e = at; e < at + n; e += 20) {
          // Quads through the shared index buffer: six indices for every four vertices.
          const from = offset / STRIDE + chunk.readInt32LE(e + 12) + chunk.readUInt32LE(e + 8) / 6 * 4
          if (Number.isInteger(from)) found.get(buffer).push([from, from + Math.floor(chunk.readUInt32LE(e) / 6) * 4])
        }
      }
    })
    for (const [id, ranges] of found) {
      const merged = []
      for (const r of ranges.sort((a, b) => a[0] - b[0])) {
        const last = merged.at(-1)
        // Joined ranges must keep in step, four vertices to a quad.
        if (last && r[0] <= last[1] && (r[0] - last[0]) % 4 === 0) last[1] = Math.max(last[1], r[1])
        else if (!last || r[0] >= last[1]) merged.push([...r])
      }
      found.set(id, merged)
    }
    return found
  }
}

/** The parts of ranges inside a write of count vertices at first, counted from its start. */
export const within = (ranges, first, count) => ranges.map(([a, b]) => { const from = Math.max(a, first + (a < first ? (4 - (first - a) % 4) % 4 : 0)); return [from - first, Math.min(b, first + count) - first] }).filter(([a, b]) => b - a >= 8)

export class Packer {
  #layouts = new Layouts()
  #history = new History()
  constructor(translator) {
    this.translator = translator
    this.encodeMs = 0
  }

  /** Resolves to the parts of the outgoing chunk; frame is true when it closes a frame. */
  async pack(chunk) {
    const out = []
    let copied = 0, frame = false
    const replace = (from, to, parts) => { out.push(chunk.subarray(copied, from), ...parts); copied = to }
    const pipelines = [], moving = this.#layouts.scan(chunk)
    records(chunk, (op, at, n) => {
      const end = at + n
      if (op === Op.FRAME_STATS) { frame = true; this.#history.endFrame() }
      else if (op === Op.PIPE_CREATE) {
        const slot = { parts: null }
        pipelines.push([slot, Buffer.from(chunk.subarray(at, end))])
        replace(at - 8, end, [slot])
      } else if (op === Op.BUF_DATA && moving.has(chunk.readUInt32LE(at)) && chunk.readUInt32LE(at + 4) % STRIDE === 0) {
        const whole = Math.floor((n - 12) / STRIDE) * STRIDE, ranges = within(moving.get(chunk.readUInt32LE(at)), chunk.readUInt32LE(at + 4) / STRIDE, whole / STRIDE)
        if (!ranges.length) return
        const words = new Uint32Array(whole / 4), start = performance.now()
        bytesOf(words).set(chunk.subarray(at + 12, at + 12 + whole))
        const result = encode(this.#history, words, ranges)
        this.encodeMs += performance.now() - start
        if (!result) return
        const control = Int32Array.from(result.control), tints = Uint32Array.from(result.tints), matrices = new Int16Array(result.matrices.length * 12)
        result.matrices.forEach((m, i) => matrices.set(m, i * 12))
        const raw = result.raw.map(bytesOf), rawBytes = raw.reduce((a, r) => a + r.length, 0), tail = chunk.subarray(at + 12 + whole, end)
        const size = 24 + control.byteLength + matrices.byteLength + tints.byteLength + rawBytes + tail.length
        replace(at - 8, end, [u32(PACKED, size, chunk.readUInt32LE(at), chunk.readUInt32LE(at + 4), control.length, tints.length, rawBytes, tail.length),
          bytesOf(control), bytesOf(matrices), bytesOf(tints), ...raw, tail])
      }
    })
    out.push(chunk.subarray(copied))
    await Promise.all(pipelines.map(async ([slot, record]) => { slot.parts = await this.#pipeline(record) }))
    return { parts: out.flatMap(p => p.parts ?? [p]), frame }
  }

  async #pipeline(record) {
    let at = 4
    const next = () => { const n = record.readUInt32LE(at), data = record.subarray(at + 4, at + 4 + n); at += 4 + align(n); return data }
    const info = JSON.parse(next().toString()), count = record.readUInt32LE(at)
    at += 4
    const modules = await Promise.all(Array.from({ length: count }, () => this.translator.translate(next())))
    modules.forEach((m, i) => { info.stages[i].wgsl = m.ok ? m.text : null; if (!m.ok) info.error = m.text })
    const json = Buffer.from(JSON.stringify(info)), padded = Buffer.alloc(align(json.length))
    json.copy(padded)
    return [u32(Op.PIPE_CREATE, 8 + padded.length, record.readUInt32LE(0), json.length), padded]
  }
}
