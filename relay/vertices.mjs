#!/usr/bin/env node
// Which pipelines the per-frame vertex bytes belong to, per scene.   vertices.mjs capture.zst
import { Op, records } from './protocol.mjs'
import { replay } from './replay.mjs'
const pipes = new Map(), scenes = {}
let scene = 'startup', pending = [], pipe
for await (const chunk of replay(process.argv[2])) records(chunk, (op, at, n) => {
  const s = scenes[scene] ??= { frames: 0, by: {} }
  if (op === Op.PIPE_CREATE) pipes.set(chunk.readUInt32LE(at), JSON.parse(chunk.toString('utf8', at + 8, at + 8 + chunk.readUInt32LE(at + 4))))
  else if (op === Op.SET_PIPE) pipe = pipes.get(chunk.readUInt32LE(at))
  else if (op === Op.BUF_DATA && chunk.readUInt32LE(at + 8) === 32) pending.push([chunk.readUInt32LE(at), n - 12])
  else if (op === Op.VERTEX_BUFFER) {
    const slot = chunk.readUInt32LE(at), id = chunk.readUInt32LE(at + 4)
    pending = pending.filter(([b, bytes]) => {
      if (b !== id) return true
      const stride = pipe.vertexBuffers.find(v => v.slot === slot)?.stride, key = `${pipe.name.replace('minecraft:pipeline/', '')}#${slot}/${stride}`
      s.by[key] = (s.by[key] ?? 0) + bytes
      return false
    })
  } else if (op === Op.FRAME_STATS) s.frames++
  else if (op === Op.MARK) scene = chunk.toString('utf8', at + 4, at + 4 + chunk.readUInt32LE(at))
})
for (const [name, s] of Object.entries(scenes)) if (s.frames > 20 && !name.startsWith('settle')) console.log(name.padEnd(10), Object.entries(s.by).sort((a, b) => b[1] - a[1]).slice(0, 7).map(([k, v]) => `${k} ${(v / s.frames / 1e3).toFixed(1)}K`).join(' | '))
