// Reads a capture made by measure.mjs.
import { createReadStream } from 'node:fs'
import { constants as z, createZstdDecompress } from 'node:zlib'
import { chunks } from './protocol.mjs'
export const replay = file => chunks(createReadStream(file).pipe(createZstdDecompress({ params: { [z.ZSTD_d_windowLogMax]: 27 } })))
