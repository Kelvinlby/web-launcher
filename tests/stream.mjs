// Reads recorded streams: captures, and what `weblauncher measure --out` keeps.
import { createReadStream } from 'node:fs'
import { constants as z, createZstdDecompress } from 'node:zlib'

export const Op = { BUF_DATA: 2, BUF_DESTROY: 4, PIPE_CREATE: 12, PASS_BEGIN: 14, SET_PIPE: 16, VERTEX_BUFFER: 22, INDEX_BUFFER: 23, DRAW_INDEXED: 24, DRAW: 25, FRAME_STATS: 31, MARK: 32, PACKED: 40, CHECK: 41 }

/** Yields the file's length-prefixed chunks. */
export async function* chunks(file, windowLog = 27) {
  let parts = [], have = 0, want = -1
  const take = n => {
    const all = parts.length === 1 ? parts[0] : Buffer.concat(parts, have)
    parts = have > n ? [all.subarray(n)] : []
    have -= n
    return all.subarray(0, n)
  }
  for await (const data of createReadStream(file).pipe(createZstdDecompress({ params: { [z.ZSTD_d_windowLogMax]: windowLog } }))) {
    parts.push(data)
    have += data.length
    while (have >= (want < 0 ? 4 : want)) {
      if (want < 0) want = take(4).readUInt32LE(0)
      else { yield take(want); want = -1 }
    }
  }
  if (have || want >= 0) throw new Error(`${file} ends inside a chunk`)
}

/** Yields { op, at, n }: the payload is n bytes at `at`. */
export function* records(chunk) {
  for (let at = 0; at < chunk.length;) {
    const op = chunk.readUInt32LE(at), n = chunk.readUInt32LE(at + 4)
    yield { op, at: at + 8, n }
    at += 8 + n
  }
}
