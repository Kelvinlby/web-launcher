// The page that shows the game: gets the stream, draws it, sends input back, and finds its way back when the
// connection breaks. The game itself does not notice any of that.
import { Input } from './input.js'
import { Renderer } from './renderer.js'

const $ = id => document.getElementById(id)
const canvas = $('screen')
/** Why the daemon ended a stream. */
const TAKEN_OVER = 1, GAME_OVER = 2

const stats = { scene: '', frames: 0, drawn: 0, cpu: 0, turned: 0, bytes: 0 }
/** The current connection; everything in it is made anew for the next one. */
let link = null
const input = new Input(canvas, message => { if (link?.live) link.send(message) })
window.wl = { stats, input, get renderer() { return link?.renderer } }

function notice(title, detail = '', { here = false, launcher = false } = {}) {
  document.body.classList.add('waiting')
  $('title').textContent = title
  $('detail').textContent = detail
  $('here').hidden = !here
  $('launcher').hidden = !launcher
}

class Link {
  /** `after` is the viewer this page was before, when it comes back by itself; it then leaves a newer page alone. */
  constructor(after) { this.after = after }
  frames = 0; synced = 0; live = false; ended = 0; since = Infinity; heard = Infinity
  queue = []; shown = [0, 0]
  #closed = false; #stop = new AbortController()

  async open() {
    // A refused WebSocket does not say why, so ask first. Without the launcher around it there is no login to ask about.
    const login = await fetch('/api/auth/state')
    if (login.ok && (await login.json()).step !== 'done') { location.assign('/login?next=/play'); return new Promise(() => {}) }
    this.renderer = await Renderer.create(canvas)
    this.renderer.device.lost.then(() => this.close())
    this.renderer.onMark = name => { stats.scene = name }
    // While playing, it comes after a stall in which the game was made to let go of every key.
    this.renderer.onSync = round => { this.synced = round; if (this.live) input.resend() }
    this.renderer.onEnd = why => { this.ended = why }
    // Ties this page's input to its stream: input from any other page is ignored.
    const viewer = this.viewer = crypto.getRandomValues(new Uint32Array(1))[0]
    this.up = new WebSocket(`${location.protocol.replace('http', 'ws')}//${location.host}/up?viewer=${viewer}`)
    this.up.binaryType = 'arraybuffer'
    await new Promise((done, failed) => { this.up.onopen = done; this.up.onclose = () => { failed(new Error('no connection')); this.close() } })
    const response = await fetch(`/stream?viewer=${viewer}${this.after === undefined ? '' : `&after=${this.after}`}`, { signal: this.#stop.signal })
    if (!response.ok) throw new Error(await response.text())
    await this.#read(response.body.getReader())
  }

  /** Each message: how many frames were drawn, which paces the game, the last round of catching up, then any input. */
  send(input) {
    if (this.up.readyState !== 1) return
    const message = new Uint8Array(8 + (input?.length ?? 0)), head = new DataView(message.buffer)
    head.setUint32(0, this.frames, true)
    head.setUint32(4, this.synced, true)
    if (input) message.set(input, 8)
    this.up.send(message)
  }

  async #read(reader) {
    let parts = [], have = 0
    /** The next n bytes of the stream, in one piece. */
    const take = async n => {
      while (have < n) {
        const { done, value } = await reader.read()
        if (done) return null
        this.heard = performance.now()
        parts.push(value)
        have += value.length
      }
      const out = new Uint8Array(n)
      for (let at = 0; at < n;) {
        const part = parts[0], use = Math.min(part.length, n - at)
        out.set(part.subarray(0, use), at)
        at += use
        use === part.length ? parts.shift() : parts[0] = part.subarray(use)
      }
      have -= n
      return out
    }
    for (let head; !this.#closed && (head = await take(4));) {
      const chunk = await take(new DataView(head.buffer).getUint32(0, true))
      if (!chunk) break
      this.queue.push(chunk)
      drawUnanimated()
    }
    this.draw() // the last chunk can say why this is the end
    if (this.problem) throw this.problem
  }

  /** How far the mouse went that the last frame does not show yet, in degrees. */
  #ahead(camera) {
    if (!camera?.grabbed || !input.locked) return [0, 0]
    const yaw = (input.moved.x - camera.movedX) * camera.degreesX, pitch = (input.moved.y - camera.movedY) * camera.degreesY
    return [yaw, Math.max(-90, Math.min(90, camera.pitch + pitch)) - camera.pitch]
  }

  draw() {
    try { this.#draw() } catch (e) {
      this.problem = e
      this.close()
    }
  }

  #draw() {
    if (this.#closed || !this.renderer) return
    const start = performance.now(), { renderer } = this
    if (this.queue.length) {
      while (this.queue.length) {
        const chunk = this.queue.shift(), camera = renderer.look(chunk)
        if (camera) {
          if (!this.live) this.#begin(camera)
          input.grabbed = camera.grabbed
          document.body.classList.toggle('grabbed', camera.grabbed && input.locked)
        }
        renderer.turn(this.shown = this.#ahead(renderer.camera))
        renderer.execute(chunk)
        if (camera) { this.frames++; stats.frames++ }
      }
      this.send()
    } else {
      const now = this.#ahead(renderer.camera)
      if (now[0] === this.shown[0] && now[1] === this.shown[1]) return
      renderer.turn(this.shown = now)
      renderer.redraw()
      stats.turned++
    }
    stats.drawn++
    stats.cpu += performance.now() - start
  }

  /** The first frame: from here on the picture is whole. */
  #begin(camera) {
    this.live = true
    this.since = performance.now()
    input.moved = { x: camera.movedX, y: camera.movedY } // the game has counted other pages' movement too
    document.body.classList.remove('waiting')
  }

  /** Some connections die without a word. Silence alone is no proof: a game may be loading. */
  async check() {
    if (this.#closed || this.checking || performance.now() - this.heard < 5000) return
    this.checking = true
    try { await fetch('/stats', { signal: AbortSignal.timeout(5000) }) } catch { this.close() }
    this.checking = false
  }

  close() {
    if (this.#closed) return
    this.#closed = true
    this.live = false
    input.grabbed = false
    document.body.classList.remove('grabbed')
    this.#stop.abort()
    this.up?.close()
    this.renderer?.device.destroy()
  }
}

let animated = 0
const loop = () => { requestAnimationFrame(loop); animated = performance.now(); link?.draw() }
requestAnimationFrame(loop)
/** Hidden or covered pages get no animation frames, but the game waits for every frame to be drawn. */
const drawUnanimated = () => { if (link?.queue.length && performance.now() - animated > 100) link.draw() }
setInterval(drawUnanimated, 100)
setInterval(() => link?.check(), 1000)

async function connect() {
  if (!await navigator.gpu?.requestAdapter()) return notice('This browser cannot show the game', 'It has no WebGPU, or its hardware acceleration is off. A current Chrome or Edge on a computer works.', { launcher: true })
  for (let failures = 0, after; ; ) {
    const current = link = new Link(after)
    // Most of the time this is over before anyone could read it.
    const slow = setTimeout(() => { if (!current.live) notice('Waiting for the game…', 'If it is not running, start it in the launcher.', { launcher: true }) }, 4000)
    let problem = ''
    try { await current.open() } catch (e) { problem = (current.problem ?? e).message }
    clearTimeout(slow)
    const { ended } = current
    current.close()
    after = current.viewer ?? after
    if (ended === TAKEN_OVER) return notice('The game is open somewhere else', 'Another tab or browser took over. The game itself keeps running.', { here: true, launcher: true })
    if (performance.now() - current.since > 10_000) failures = 0 // one that breaks at once would only break again
    if (ended === GAME_OVER) notice('The game has stopped', 'This page picks up again when it starts.', { launcher: true })
    else notice('Connection lost', `Trying again… ${problem === 'no connection' ? '' : problem}`, { launcher: true })
    await new Promise(done => setTimeout(done, Math.min(5000, 250 * 2 ** failures++)))
  }
}
$('here').onclick = () => { notice('Connecting…'); connect() }
$('fullscreen').onclick = () => document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()
$('numbers').onclick = () => { $('info').hidden = !$('info').hidden; $('numbers').setAttribute('aria-pressed', !$('info').hidden) }

let last = performance.now(), before = { ...stats }
setInterval(async () => {
  if (!$('info').hidden) stats.bytes = await fetch('/stats').then(r => r.json()).then(s => s.bytes, () => stats.bytes) // compressed, as only the daemon knows
  const seconds = (performance.now() - last) / 1000, rate = (key, by = seconds) => ((stats[key] - before[key]) / Math.max(1e-3, by)).toFixed(1)
  if (!$('info').hidden) $('info').textContent = [stats.scene, `game ${rate('frames')} fps, screen ${rate('drawn')} fps`, `${rate('bytes', seconds * 125000)} Mbps`,
    `page ${rate('cpu', stats.drawn - before.drawn || 1)} ms/frame`, ...[...link?.renderer?.problems ?? []].slice(0, 6).map(([m, n]) => `${n}x ${m.slice(0, 90)}`)].filter(Boolean).join('\n')
  last = performance.now()
  before = { ...stats }
}, 1000)

notice('Connecting…')
connect()
