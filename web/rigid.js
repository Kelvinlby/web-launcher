// Decoder for meshes that only move. Entities, items and block entities are rebuilt on the CPU every frame, but their
// shapes stay the same: a run of vertices is last frame's run under one affine transform. Such a run arrives as a
// reference and a matrix of twelve 16-bit numbers. Runs that match nothing arrive as they are.
//
// The encoder is daemon/src/rigid.rs. Vertices are 36 bytes: position f32x3, colour, uv f32x2, overlay, light, normal
// snorm8x4. Both sides repeat the same double arithmetic on the same reference (what this decoder produced last frame),
// so errors cannot add up. For that they must get the same bits, so they may only use + - * / and floor: not Math.round,
// cbrt or hypot.
export const STRIDE = 36
const WORDS = STRIDE / 4
// The matrix acts around the run's first vertex, so its steps stay small on screen however far away the mesh is.
const STEP = 1 / 16384
/** Marks a run with its own colour, overlay and light. */
const TINTED = 1 << 30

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
/** One vertex of the reference moved by m, exactly as the encoder does it. */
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

/** Keeps the previous and current frame's vertices. */
export class History {
  constructor(vertices = 1 << 20) {
    this.now = this.#side(vertices)
    this.last = this.#side(vertices)
  }
  #side(n) {
    const buffer = new ArrayBuffer(n * STRIDE)
    return { f: new Float32Array(buffer), u: new Uint32Array(buffer), n: 0 }
  }
  endFrame() {
    [this.now, this.last] = [this.last, this.now]
    this.now.n = 0
  }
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
