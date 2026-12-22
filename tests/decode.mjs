#!/usr/bin/env node
// Proves that the page rebuilds what the daemon encoded:   decode.mjs capture.zst packed.zst
// where packed.zst comes from `weblauncher measure --from capture.zst --out packed.zst --check`.
// - The page's decoder must give the encoder's vertices bit for bit (CHECK records carry a hash of them).
// - Only vertices drawn as moving meshes, and as nothing else, may differ from the capture, by less than half a pixel.
// - Everything else must be the capture's own bytes.
import { History, STRIDE, decode } from '../web/rigid.js'
import { Op, chunks, records } from './stream.mjs'

const [captureFile, packedFile] = process.argv.slice(2)
const fail = why => { throw new Error(why) }
const pipelines = new Map(), history = new History()
let frames = 0, writes = 0, checked = 0, changed = 0, worst = 0, normals = 0

/** The normal's fourth byte is not kept, so no shader may take it. */
function checkNormals(info) {
  if (info.error || info.vertexBuffers.length !== 1 || info.vertexBuffers[0].stride !== STRIDE) return
  const normal = info.attributes.find(a => a.offset === 32)
  if (!normal) return
  const type = info.stages.find(s => s.type === 'VERTEX').wgsl.split('@vertex')[1].match(new RegExp(`@location\\(${normal.location}\\) \\w+: (vec\\d)`))?.[1]
  if (type && type !== 'vec3') fail(`${info.name} reads normals as ${type}`)
  normals++
}

// What the index buffers hold. The daemon trusts its reading of them to tell which vertices are meshes, so this one is separate.
const indexBuffers = new Map()
function fillIndices(id, offset, data) {
  let b = indexBuffers.get(id)
  if (!b || b.bytes.length < offset + data.length) {
    const bytes = Buffer.alloc(offset + data.length)
    b?.bytes.copy(bytes)
    b = { bytes }
    indexBuffers.set(id, b)
  }
  data.copy(b.bytes, offset)
  b.spans = new Map()
}
/** The lowest and highest index a draw uses. */
function span({ id, size }, first, count) {
  const b = indexBuffers.get(id) ?? fail('indices never sent'), key = first * 2 ** 26 + count
  let s = b.spans.get(key)
  if (!s) {
    let low = Infinity, high = -1
    for (let k = first; k < first + count; k++) { const v = size === 2 ? b.bytes.readUInt16LE(k * 2) : b.bytes.readUInt32LE(k * 4); if (v < low) low = v; if (v > high) high = v }
    b.spans.set(key, s = [low, high])
  }
  return s
}

/** For each buffer, the bytes that this chunk's draws read as moving meshes, and, for the whole frame, as anything else. */
let other = new Map(), sorted = 0
function readers(chunk) {
  const moving = new Map(), vertexBuffers = new Map()
  let pipe, indices
  const add = (map, id, range) => map.has(id) ? map.get(id).push(range) : map.set(id, [range])
  for (const { op, at, n } of records(chunk)) {
    const u = k => chunk.readUInt32LE(at + k * 4)
    if (op === Op.PIPE_CREATE) pipelines.set(u(0), JSON.parse(chunk.toString('utf8', at + 8, at + 8 + u(1))))
    else if (op === Op.PASS_BEGIN) { pipe = indices = null; vertexBuffers.clear() }
    else if (op === Op.SET_PIPE) pipe = pipelines.get(u(0))
    else if (op === Op.BUF_DATA && u(2) === 64) fillIndices(u(0), u(1), chunk.subarray(at + 12, at + n))
    else if (op === Op.BUF_DESTROY) indexBuffers.delete(u(0))
    else if (op === Op.INDEX_BUFFER) indices = { id: u(0), size: u(1) }
    else if (op === Op.VERTEX_BUFFER) vertexBuffers.set(u(0), [u(1), u(2)])
    else if (op === Op.DRAW || op === Op.DRAW_INDEXED) for (const { slot, stride, stepRate } of pipe.vertexBuffers) {
      const bound = vertexBuffers.get(slot)
      if (!bound) continue
      const mesh = stride === STRIDE && pipe.attributes.some(a => a.slot === slot && a.offset === 0 && a.format === 'RGB32_FLOAT')
      for (let e = 0; e < n / 4; e += op === Op.DRAW ? 4 : 5) {
        if (!u(e) || !u(e + 1)) continue
        let from, to
        if (stepRate) { from = u(e + (op === Op.DRAW ? 3 : 4)); to = from + u(e + 1) }
        else if (op === Op.DRAW) { from = u(e + 2); to = from + u(e) }
        else {
          const [low, high] = span(indices, u(e + 2), u(e)), base = chunk.readInt32LE(at + e * 4 + 12)
          from = base + low; to = base + high + 1
          if (mesh && u(e + 2)) sorted++
        }
        add(mesh ? moving : other, bound[0], [bound[1] + from * stride, bound[1] + to * stride])
      }
    }
  }
  return moving
}
/** What this frame changed: anything else that read it, in whichever chunk, is an error. */
let changes = []
function endFrame() {
  const joined = new Map()
  for (const [id, from, to] of changes) {
    if (!joined.has(id)) joined.set(id, join(other.get(id)))
    if (before(joined.get(id), to)?.[1] > from) fail(`frame ${frames}: changed bytes that something else reads`)
  }
  changes = []
  other = new Map()
}
/** Sorted and joined, for binary search. */
function join(ranges = []) {
  const out = []
  for (const [a, b] of ranges.sort((x, y) => x[0] - y[0])) out.length && a <= out.at(-1)[1] ? out.at(-1)[1] = Math.max(out.at(-1)[1], b) : out.push([a, b])
  return out
}
/** The last range starting before `at`. */
function before(ranges, at) {
  let low = 0, high = ranges.length
  while (low < high) { const mid = low + high >> 1; ranges[mid][0] < at ? low = mid + 1 : high = mid }
  return ranges[low - 1]
}

function compare(original, a, packed, p, moving) {
  const u = k => packed.readUInt32LE(p.at + k * 4), id = u(0), offset = u(1), rawBytes = u(4), tail = u(5)
  if (id !== original.readUInt32LE(a.at) || offset !== original.readUInt32LE(a.at + 4)) fail('PACKED for another write')
  let q = p.at + 24
  const take = (Type, bytes) => { const v = new Type(packed.buffer.slice(packed.byteOffset + q, packed.byteOffset + q + bytes)); q += bytes; return v }
  const control = take(Int32Array, u(2) * 4), matrices = take(Int16Array, p.n - 24 - u(2) * 4 - u(3) * 4 - rawBytes - tail), tints = take(Uint32Array, u(3) * 4), raw = take(Uint32Array, rawBytes)
  const bytes = decode(history, control, matrices, tints, raw)
  if (bytes.length + tail !== a.n - 12) fail('wrong size')
  if (!packed.subarray(q, q + tail).equals(original.subarray(a.at + a.n - tail, a.at + a.n))) fail('tail differs')
  const got = new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.length / 4), gotF = new Float32Array(bytes.buffer, bytes.byteOffset, bytes.length / 4)
  const want = new Uint32Array(original.buffer.slice(original.byteOffset + a.at + 12, original.byteOffset + a.at + 12 + bytes.length)), wantF = new Float32Array(want.buffer)
  const mesh = join(moving.get(id))
  let hash = 0x811c9dc5
  for (let v = 0; v < want.length; v += 9) {
    let differs = false
    for (let k = 0; k < 9; k++) {
      hash = Math.imul(hash ^ got[v + k], 0x01000193)
      if (got[v + k] === want[v + k]) continue
      differs = true
      if (k >= 3 && k < 8) fail('colour, texture or light differs')
    }
    checked++
    if (!differs) continue
    changed++
    const from = offset + v * 4, to = from + STRIDE, inside = before(mesh, from + 1)
    if (!inside || inside[1] < to) fail('changed bytes that are not a moving mesh')
    const last = changes.at(-1)
    last?.[0] === id && last[2] === from ? last[2] = to : changes.push([id, from, to])
    const far = Math.max(.5, Math.abs(wantF[v]), Math.abs(wantF[v + 1]), Math.abs(wantF[v + 2]))
    for (let k = 0; k < 3; k++) worst = Math.max(worst, Math.abs(gotF[v + k] - wantF[v + k]) / far)
    for (let s = 0; s < 24; s += 8) if (Math.abs((got[v + 8] << 24 - s >> 24) - (want[v + 8] << 24 - s >> 24)) > 3) fail('normal differs')
  }
  writes++
  return hash >>> 0
}

const packedChunks = chunks(packedFile, 23)
for await (const original of chunks(captureFile)) {
  const { value: packed } = await packedChunks.next()
  if (!packed) fail('packed stream ends early')
  const moving = readers(original), theirs = records(packed)
  for (const a of records(original)) {
    const { value: b } = theirs.next()
    if (b.op === Op.PACKED) {
      if (a.op !== Op.BUF_DATA) fail('PACKED instead of ' + a.op)
      const hash = compare(original, a, packed, b, moving), { value: check } = theirs.next()
      if (check.op !== Op.CHECK) fail('no CHECK record; pack with --check')
      if (packed.readUInt32LE(check.at) !== hash) fail(`frame ${frames}: the page decodes other bits than the daemon encoded`)
    } else if (a.op !== b.op) fail(`record ${b.op} instead of ${a.op}`)
    else if (a.op !== Op.PIPE_CREATE && !original.subarray(a.at, a.at + a.n).equals(packed.subarray(b.at, b.at + b.n))) fail(`record ${a.op} changed`)
    if (b.op === Op.PIPE_CREATE) checkNormals(JSON.parse(packed.toString('utf8', b.at + 8, b.at + 8 + packed.readUInt32LE(b.at + 4))))
    if (a.op === Op.FRAME_STATS) { endFrame(); frames++; history.endFrame() }
  }
  if (!theirs.next().done) fail('extra records')
}
if (!(await packedChunks.next()).done) fail('extra chunks')
if (!writes || worst > .5 * 1.2 / 1080) fail(`${writes} writes, worst error ${worst}`)
console.log(`${frames} frames, ${writes} encoded writes: every bit as the encoder has it. ${changed} of ${checked} vertices moved, all of them only moving meshes, by ${(worst * 1080 / 1.2).toFixed(3)} px at most at 1080p; ${normals} shaders and ${sorted} sorted draws among them`)
