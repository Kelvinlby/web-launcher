// Stream records written by mod/src/main/java/weblauncher/render: {u32 op, u32 payloadBytes, payload}, little-endian,
// inside length-prefixed chunks that never split a record.
export const Op = {
  BUF_CREATE: 1, BUF_DATA: 2, BUF_DESTROY: 4, TEX_CREATE: 5, TEX_DATA: 6, TEX_DESTROY: 7, VIEW_CREATE: 8, VIEW_DESTROY: 9,
  SAMPLER_CREATE: 10, SAMPLER_DESTROY: 11, PIPE_CREATE: 12, PIPE_DESTROY: 13, PASS_BEGIN: 14, PASS_END: 15, SET_PIPE: 16,
  SET_BUFFER: 17, SET_TEXTURE: 18, PUSH: 19, SCISSOR: 20, SCISSOR_OFF: 21, VERTEX_BUFFER: 22, INDEX_BUFFER: 23,
  DRAW_INDEXED: 24, DRAW: 25, CLEAR_COLOR: 26, CLEAR_DEPTH: 27, CLEAR_REGION: 28, TEX_COPY: 29, PRESENT: 30, FRAME_STATS: 31, MARK: 32, CAMERA: 33,
}
export const opName = Object.fromEntries(Object.entries(Op).map(([k, v]) => [v, k]))

/** Yields whole chunks from a socket. */
export async function* chunks(socket) {
  let parts = [], have = 0, want = -1
  const take = n => {
    const all = parts.length === 1 ? parts[0] : Buffer.concat(parts, have)
    parts = have > n ? [all.subarray(n)] : []
    have -= n
    return all.subarray(0, n)
  }
  for await (const data of socket) {
    parts.push(data)
    have += data.length
    while (true) {
      if (want < 0) {
        if (have < 4) break
        want = take(4).readUInt32LE(0)
      }
      if (have < want) break
      const chunk = take(want)
      want = -1
      yield chunk
    }
  }
}

/** Calls each(op, payloadOffset, payloadLength) for every record. */
export function records(chunk, each) {
  for (let at = 0; at < chunk.length;) {
    const op = chunk.readUInt32LE(at), length = chunk.readUInt32LE(at + 4)
    each(op, at + 8, length)
    at += 8 + length
  }
}
