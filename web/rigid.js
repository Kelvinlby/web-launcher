// Vertex codec for meshes that only move. Entities, items and block entities are rebuilt on the CPU every frame, but
// their shapes stay the same: a stretch of vertices is last frame's stretch under one affine transform. Such a stretch
// is sent as a reference and a matrix of twelve 16-bit numbers. Stretches that match nothing are sent as they are.
//
// The daemon encodes (daemon/src/rigid.rs) and the page decodes; encode here only serves the old relay.
// Vertices are 36 bytes: position f32x3, colour, uv f32x2, overlay, light, normal snorm8x4. The decoder repeats the same
// double arithmetic on the same reference (what the decoder produced last frame), so errors cannot add up.
// Both sides must get the same bits, so what they share may only use + - * / and floor: not Math.round, cbrt or hypot.
export const STRIDE = 36
const WORDS = STRIDE / 4, MIN_RUN = 8, KEY = 4
// The matrix acts around the stretch's first vertex, so its steps stay small on screen however far away the mesh is.
const STEP = 1 / 16384, NORMAL_ERROR = 3
/** A quarter pixel at 1080p, whatever the distance. */
const allowed = (x, y, z) => Math.max(1 / 8192, Math.max(Math.abs(x), Math.abs(y), Math.abs(z)) / 4096)

const hash = (u, at) => {
  let h = 0x811c9dc5
  for (let v = 0; v < KEY; v++) {
    h = Math.imul(h ^ u[at + v * WORDS + 4], 0x01000193)
    h = Math.imul(h ^ u[at + v * WORDS + 5], 0x01000193)
  }
  return h ^ h >>> 15
}
const sameUv = (a, i, b, j) => a[i + 4] === b[j + 4] && a[i + 5] === b[j + 5]
/** Colour, overlay and light: either all as in the reference, or one new set for the whole stretch (a mob walked into shade). */
const sameTint = (a, i, b, j) => a[i + 3] === b[j + 3] && a[i + 6] === b[j + 6] && a[i + 7] === b[j + 7]
/** Marks a stretch with its own colour, overlay and light. */
export const TINTED = 1 << 30

/** The affine map, in STEPs, taking four reference vertices to the current ones; false when they are too flat to define one. */
function solve(rf, r, cf, c, picks, m) {
  const [p0, p1, p2, p3] = picks
  const at = (f, base, v, k) => f[base + v * WORDS + k]
  const ax = at(rf, r, p1, 0) - at(rf, r, p0, 0), ay = at(rf, r, p1, 1) - at(rf, r, p0, 1), az = at(rf, r, p1, 2) - at(rf, r, p0, 2)
  const bx = at(rf, r, p2, 0) - at(rf, r, p0, 0), by = at(rf, r, p2, 1) - at(rf, r, p0, 1), bz = at(rf, r, p2, 2) - at(rf, r, p0, 2)
  const cx = at(rf, r, p3, 0) - at(rf, r, p0, 0), cy = at(rf, r, p3, 1) - at(rf, r, p0, 1), cz = at(rf, r, p3, 2) - at(rf, r, p0, 2)
  const nx = by * cz - bz * cy, ny = bz * cx - bx * cz, nz = bx * cy - by * cx
  const det = ax * nx + ay * ny + az * nz
  const scale = Math.hypot(ax, ay, az) * Math.hypot(bx, by, bz) * Math.hypot(cx, cy, cz)
  if (!(Math.abs(det) > scale * 0.01) || scale === 0) return false
  const inv = [nx, ny, nz, cy * az - cz * ay, cz * ax - cx * az, cx * ay - cy * ax, ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx].map(v => v / det)
  for (let k = 0; k < 3; k++) {
    const o = at(cf, c, p0, k), d1 = at(cf, c, p1, k) - o, d2 = at(cf, c, p2, k) - o, d3 = at(cf, c, p3, k) - o
    m[k * 4] = (d1 * inv[0] + d2 * inv[3] + d3 * inv[6]) / STEP
    m[k * 4 + 1] = (d1 * inv[1] + d2 * inv[4] + d3 * inv[7]) / STEP
    m[k * 4 + 2] = (d1 * inv[2] + d2 * inv[5] + d3 * inv[8]) / STEP
    m[k * 4 + 3] = (o - at(rf, r, p0, k)) / STEP
    for (let i = k * 4; i < k * 4 + 4; i++) {
      m[i] = Math.round(m[i])
      if (!(Math.abs(m[i]) < 32768)) return false
    }
  }
  return true
}

const byte = v => v << 24 >> 24
const round = v => Math.floor(v + 0.5)
/** The cube root by Newton's method. */
function cubeRoot(d) {
  if (d === 0) return 1
  const step = y => (y + y + d / (y * y)) / 3
  let y = step(16384) // the answer for a mesh that keeps its size; from here on, steps only go down
  for (;;) {
    const next = step(y)
    if (next >= y) return y
    y = next
  }
}
/** One vertex of the reference moved by m, exactly as the decoder does it. */
function move(rf, ru, first, r, m, len, tint, of, ou, o) {
  const cx = rf[first], cy = rf[first + 1], cz = rf[first + 2], x = (rf[r] - cx) * STEP, y = (rf[r + 1] - cy) * STEP, z = (rf[r + 2] - cz) * STEP, n = ru[r + 8]
  of[o] = m[0] * x + m[1] * y + m[2] * z + m[3] * STEP + cx
  of[o + 1] = m[4] * x + m[5] * y + m[6] * z + m[7] * STEP + cy
  of[o + 2] = m[8] * x + m[9] * y + m[10] * z + m[11] * STEP + cz
  const a = byte(n), b = byte(n >> 8), c = byte(n >> 16)
  const nx = round((m[0] * a + m[1] * b + m[2] * c) / len), ny = round((m[4] * a + m[5] * b + m[6] * c) / len), nz = round((m[8] * a + m[9] * b + m[10] * c) / len)
  const clamp = v => Math.max(-127, Math.min(127, v))
  ou[o + 4] = ru[r + 4]; ou[o + 5] = ru[r + 5]
  if (tint) { ou[o + 3] = tint[0]; ou[o + 6] = tint[1]; ou[o + 7] = tint[2] } else { ou[o + 3] = ru[r + 3]; ou[o + 6] = ru[r + 6]; ou[o + 7] = ru[r + 7] }
  ou[o + 8] = clamp(nx) & 255 | (clamp(ny) & 255) << 8 | (clamp(nz) & 255) << 16 | n & 0xff000000
}
const scaleOf = m => cubeRoot(Math.abs(m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8])))

/** Keeps the previous and current frame's vertices, as decoded. Used by both ends. */
export class History {
  constructor(vertices = 1 << 20) {
    this.now = this.#side(vertices)
    this.last = this.#side(vertices)
  }
  #side(n) {
    const buffer = new ArrayBuffer(n * STRIDE)
    return { f: new Float32Array(buffer), u: new Uint32Array(buffer), n: 0, index: new Map() }
  }
  endFrame() {
    [this.now, this.last] = [this.last, this.now]
    this.now.n = 0
    this.now.index.clear()
  }
}

/**
 * Encodes vertices (a Uint32Array view). Only the ranges, [from, to) in vertices and in order, hold vertices of this
 * layout: they may come out moved by less than anyone can see. Everything else in the buffer is kept bit for bit.
 * Returns { control, matrices, tints, raw } or null when it does not pay.
 * control: pairs (run, reference), reference -1 for raw vertices; matrices: Int16 x 12 per reference.
 */
export function encode(history, words, ranges) {
  const count = words.length / WORDS, { now, last } = history
  if (now.n + count > now.f.length / WORDS) return null
  const cu = words, cf = new Float32Array(words.buffer, words.byteOffset, words.length), base = now.n * WORDS
  const control = [], matrices = [], tints = [], raw = []
  let i = 0, rawStart = 0, expect = -1
  const m = new Float64Array(12)
  const flushRaw = end => {
    if (end === rawStart) return
    control.push(end - rawStart, -1)
    raw.push(words.subarray(rawStart * WORDS, end * WORDS))
    now.u.set(raw.at(-1), base + rawStart * WORDS)
  }
  for (const [from, limit] of ranges) {
  i = Math.max(i, from)
  while (i + MIN_RUN <= limit) {
    let best = 0, source = -1
    const candidates = expect >= 0 ? [expect] : []
    const found = last.index.get(hash(cu, i * WORDS))
    if (found) for (const f of found) if (f !== expect && candidates.length < 6) candidates.push(f)
    let bestMatrix, bestTint
    for (const r of candidates) {
      // Pick four vertices that span space, from the first ones that still match.
      let shared = 0
      while (shared < 24 && i + shared < limit && r + shared < last.n && sameUv(cu, (i + shared) * WORDS, last.u, (r + shared) * WORDS)) shared++
      if (shared < MIN_RUN) continue
      let solved = false
      for (const picks of [[0, 1, 3, 4], [0, 1, 3, 5], [0, 1, 3, 6], [0, 1, 3, 7], [0, 1, 3, 9], [0, 1, 3, 11]]) {
        if (picks[3] < shared && solve(last.f, r * WORDS, cf, i * WORDS, picks, m)) { solved = true; break }
      }
      if (!solved) continue
      const len = scaleOf(m)
      const head = i * WORDS, tint = sameTint(cu, head, last.u, r * WORDS) ? null : [cu[head + 3], cu[head + 6], cu[head + 7]]
      let n = 0
      while (i + n < limit && r + n < last.n && now.n + n < now.f.length / WORDS) {
        const c = (i + n) * WORDS, o = base + c, s = (r + n) * WORDS
        if (!sameUv(cu, c, last.u, s) || !(tint ? sameTint(cu, c, cu, head) : sameTint(cu, c, last.u, s))) break
        move(last.f, last.u, r * WORDS, s, m, len, tint, now.f, now.u, o)
        const slack = allowed(cf[c], cf[c + 1], cf[c + 2])
        if (!(Math.abs(now.f[o] - cf[c]) < slack && Math.abs(now.f[o + 1] - cf[c + 1]) < slack && Math.abs(now.f[o + 2] - cf[c + 2]) < slack)) break
        const a = now.u[o + 8], b = cu[c + 8]
        if (Math.abs(byte(a) - byte(b)) > NORMAL_ERROR || Math.abs(byte(a >> 8) - byte(b >> 8)) > NORMAL_ERROR || Math.abs(byte(a >> 16) - byte(b >> 16)) > NORMAL_ERROR) break
        n++
      }
      n &= ~3 // whole quads
      if (n > best) { best = n; source = r; bestMatrix = m.slice(); bestTint = tint }
      if (r === expect && n >= 24) break
    }
    if (best < MIN_RUN) {
      i += 4
      if (expect >= 0) expect += 4
      continue
    }
    flushRaw(i)
    const len = scaleOf(bestMatrix)
    for (let n = 0; n < best; n++) move(last.f, last.u, source * WORDS, (source + n) * WORDS, bestMatrix, len, bestTint, now.f, now.u, base + (i + n) * WORDS)
    control.push(bestTint ? best | TINTED : best, source)
    if (bestTint) tints.push(...bestTint)
    matrices.push(bestMatrix)
    i += best
    rawStart = i
    expect = source + best
  }
  }
  flushRaw(count)
  // Index this frame's quads for the next one.
  for (const [from, limit] of ranges) for (let v = from; v + KEY <= limit; v += 4) {
    const h = hash(now.u, base + v * WORDS), list = now.index.get(h)
    if (!list) now.index.set(h, [now.n + v])
    else if (list.length < 6) list.push(now.n + v)
  }
  now.n += count
  return { control, matrices, tints, raw }
}

/** Rebuilds the vertices into the history and returns them as bytes. */
export function decode(history, control, matrices, tints, raw) {
  const { now, last } = history, start = now.n
  let at = now.n, matrix = 0, rawAt = 0, tintAt = 0
  for (let c = 0; c < control.length; c += 2) {
    const run = control[c] & ~TINTED, from = control[c + 1]
    if (from < 0) {
      now.u.set(raw.subarray(rawAt, rawAt + run * WORDS), at * WORDS)
      rawAt += run * WORDS
    } else {
      const m = matrices.subarray(matrix, matrix += 12), len = scaleOf(m), tint = control[c] & TINTED ? tints.subarray(tintAt, tintAt += 3) : null
      for (let n = 0; n < run; n++) move(last.f, last.u, from * WORDS, (from + n) * WORDS, m, len, tint, now.f, now.u, (at + n) * WORDS)
    }
    at += run
  }
  now.n = at
  return new Uint8Array(now.u.buffer, start * STRIDE, (at - start) * STRIDE)
}
