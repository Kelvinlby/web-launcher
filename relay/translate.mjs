// SPIR-V to WGSL through the shaders/ tool, one long-lived process.
import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'

export class Translator {
  #waiting = []
  #process = spawn(fileURLToPath(new URL('../shaders/target/release/wl-shaders', import.meta.url)), { stdio: ['pipe', 'pipe', 'inherit'] })
  constructor() {
    this.#read()
  }
  async #read() {
    let buffer = Buffer.alloc(0)
    for await (const data of this.#process.stdout) {
      buffer = Buffer.concat([buffer, data])
      while (buffer.length >= 8 && buffer.length >= 8 + buffer.readUInt32LE(4)) {
        const end = 8 + buffer.readUInt32LE(4)
        this.#waiting.shift()({ ok: buffer.readUInt32LE(0) === 1, text: buffer.toString('utf8', 8, end) })
        buffer = buffer.subarray(end)
      }
    }
  }
  /** Resolves to { ok, text }: the WGSL, or why there is none. */
  translate(spirv) {
    const length = Buffer.alloc(4)
    length.writeUInt32LE(spirv.length)
    this.#process.stdin.write(length)
    this.#process.stdin.write(spirv)
    return new Promise(done => this.#waiting.push(done))
  }
  close() {
    this.#process.stdin.end()
  }
}
