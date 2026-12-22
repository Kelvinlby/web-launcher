#!/usr/bin/env node
// Translates every shader in a capture and reports the failures.   check-shaders.mjs capture.zst [out dir]
import { mkdirSync, writeFileSync } from 'node:fs'
import { Op, records } from './protocol.mjs'
import { replay } from './replay.mjs'
import { Translator } from './translate.mjs'
const [file, dir] = process.argv.slice(2), translator = new Translator(), jobs = []
if (dir) mkdirSync(dir, { recursive: true })
let marks = 0
for await (const chunk of replay(file)) {
  records(chunk, (op, at) => {
    if (op === Op.MARK) marks++
    if (op !== Op.PIPE_CREATE) return
    let p = at + 4
    const bytes = () => { const n = chunk.readUInt32LE(p), data = chunk.subarray(p + 4, p + 4 + n); p += 4 + (n + 3 & ~3); return data }
    const info = JSON.parse(bytes().toString()), count = chunk.readUInt32LE(p)
    p += 4
    for (let i = 0; i < count; i++) {
      const name = `${info.name.split('/').pop()}.${info.stages[i].type.toLowerCase()}`, spirv = Buffer.from(bytes())
      jobs.push(translator.translate(spirv).then(r => ({ name, ...r, spirv })))
    }
  })
  if (marks >= 2) break // pipelines are all made before the first scene
}
const results = await Promise.all(jobs), failed = results.filter(r => !r.ok), reasons = {}
translator.close()
for (const r of failed) (reasons[r.text.slice(0, 300)] ??= []).push(r.name)
if (dir) for (const r of results) { writeFileSync(`${dir}/${r.name}.${r.ok ? 'wgsl' : 'err'}`, r.text); writeFileSync(`${dir}/${r.name}.spv`, r.spirv) }
console.log(`${results.length - failed.length} of ${results.length} shaders translated`)
for (const [why, names] of Object.entries(reasons)) console.log(names.length, names.slice(0, 5).join(', '), '\n   ', why)
