// Draws the game's render commands with WebGPU. The game renders as OpenGL does, with row 0 at the bottom; the vertex
// shaders flip Y (see daemon/src/shaders/), so textures hold the same rows here, front faces wind the other way, and only the final
// copy to the canvas turns the picture over.
import { History, decode } from './rigid.js'

const OP = { BUF_CREATE: 1, BUF_DATA: 2, BUF_DESTROY: 4, TEX_CREATE: 5, TEX_DATA: 6, TEX_DESTROY: 7, VIEW_CREATE: 8, VIEW_DESTROY: 9,
  SAMPLER_CREATE: 10, SAMPLER_DESTROY: 11, PIPE_CREATE: 12, PIPE_DESTROY: 13, PASS_BEGIN: 14, PASS_END: 15, SET_PIPE: 16, SET_BUFFER: 17,
  SET_TEXTURE: 18, PUSH: 19, SCISSOR: 20, SCISSOR_OFF: 21, VERTEX_BUFFER: 22, INDEX_BUFFER: 23, DRAW_INDEXED: 24, DRAW: 25, CLEAR_COLOR: 26,
  CLEAR_DEPTH: 27, CLEAR_REGION: 28, TEX_COPY: 29, PRESENT: 30, FRAME_STATS: 31, MARK: 32, CAMERA: 33, PACKED: 40, SYNC: 42, END: 43 }
const SAMPLER_OFFSET = 32, PUSH_BINDING = 31, PUSH_ROOM = 256, PUSH_PAGE = 1 << 20, TEXEL_WIDTH = 1024, TEXEL_USAGE = 256, UNIFORM_USAGE = 128, CUBE = 16

const COLOR = { RGBA8_UNORM: ['rgba8unorm', 4], R8_UNORM: ['r8unorm', 1], RG8_UNORM: ['rg8unorm', 2], RGBA16_FLOAT: ['rgba16float', 8], R16_FLOAT: ['r16float', 2],
  RG16_FLOAT: ['rg16float', 4], R32_FLOAT: ['r32float', 4], RGBA32_FLOAT: ['rgba32float', 16], RGB10A2_UNORM: ['rgb10a2unorm', 4], D32_FLOAT: ['depth32float', 4] }
const TEXEL = { R8_SINT: ['r8sint', 1, 'sint'], R8_UINT: ['r8uint', 1, 'uint'], R32_SINT: ['r32sint', 4, 'sint'], R32_UINT: ['r32uint', 4, 'uint'], R32_FLOAT: ['r32float', 4, 'unfilterable-float'], RGBA32_FLOAT: ['rgba32float', 16, 'unfilterable-float'] }
/** WebGPU's name for a vertex format, by the game's: RG16_SNORM is snorm16x2. */
function vertexFormat(name) {
  if (name === 'RGB10A2_UNORM') return 'unorm10-10-10-2'
  const [, parts, bits, type] = /^(R|RG|RGB|RGBA)(8|16|32)_(UNORM|SNORM|UINT|SINT|FLOAT)$/.exec(name) ?? []
  if (!parts) throw new Error('vertex format ' + name)
  // Small numbers do not come in threes here; the fourth is read along and not used.
  const count = parts.length === 3 && bits !== '32' ? 4 : parts.length
  return type.toLowerCase() + bits + (count > 1 ? 'x' + count : '')
}
const TOPOLOGY = { LINES: 'triangle-list', QUADS: 'triangle-list', TRIANGLES: 'triangle-list', TRIANGLE_FAN: 'triangle-list', TRIANGLE_STRIP: 'triangle-strip', DEBUG_LINES: 'line-list', DEBUG_LINE_STRIP: 'line-strip', POINTS: 'point-list' }
const COMPARE = { ALWAYS_PASS: 'always', LESS_THAN: 'less', LESS_THAN_OR_EQUAL: 'less-equal', EQUAL: 'equal', NOT_EQUAL: 'not-equal', GREATER_THAN_OR_EQUAL: 'greater-equal', GREATER_THAN: 'greater', NEVER_PASS: 'never' }
const factor = f => ({ CONSTANT_ALPHA: 'constant', CONSTANT_COLOR: 'constant', ONE_MINUS_CONSTANT_ALPHA: 'one-minus-constant', ONE_MINUS_CONSTANT_COLOR: 'one-minus-constant', DST_ALPHA: 'dst-alpha', DST_COLOR: 'dst', ONE: 'one', ONE_MINUS_DST_ALPHA: 'one-minus-dst-alpha',
  ONE_MINUS_DST_COLOR: 'one-minus-dst', ONE_MINUS_SRC_ALPHA: 'one-minus-src-alpha', ONE_MINUS_SRC_COLOR: 'one-minus-src', SRC_ALPHA: 'src-alpha', SRC_ALPHA_SATURATE: 'src-alpha-saturated', SRC_COLOR: 'src', ZERO: 'zero' })[f]
const equation = e => ({ srcFactor: e.op === 'MIN' || e.op === 'MAX' ? 'one' : factor(e.src), dstFactor: e.op === 'MIN' || e.op === 'MAX' ? 'one' : factor(e.dst), operation: { ADD: 'add', SUBTRACT: 'subtract', REVERSE_SUBTRACT: 'reverse-subtract', MIN: 'min', MAX: 'max' }[e.op] })

/** What only sets things up: redrawing the last frame must not do it again. */
const SETUP = new Set([OP.BUF_CREATE, OP.BUF_DATA, OP.BUF_DESTROY, OP.TEX_CREATE, OP.TEX_DATA, OP.TEX_DESTROY, OP.VIEW_CREATE, OP.VIEW_DESTROY, OP.SAMPLER_CREATE, OP.SAMPLER_DESTROY, OP.PIPE_CREATE, OP.PIPE_DESTROY, OP.PACKED, OP.FRAME_STATS, OP.MARK])

/** Column-major rotations about X and Y, as 4x4 matrices. */
const rotateX = a => [1, 0, 0, 0, 0, Math.cos(a), Math.sin(a), 0, 0, -Math.sin(a), Math.cos(a), 0, 0, 0, 0, 1]
const rotateY = a => [Math.cos(a), 0, -Math.sin(a), 0, 0, 1, 0, 0, Math.sin(a), 0, Math.cos(a), 0, 0, 0, 0, 1]
const multiply = (a, b) => Array.from({ length: 16 }, (_, i) => a[i & 3] * b[i & ~3] + a[(i & 3) + 4] * b[(i & ~3) + 1] + a[(i & 3) + 8] * b[(i & ~3) + 2] + a[(i & 3) + 12] * b[(i & ~3) + 3])

const text = new TextDecoder()

export class Renderer {
  buffers = new Map(); textures = new Map(); views = new Map(); samplers = new Map(); pipelines = new Map()
  history = new History()
  problems = new Map() // message -> count: what this renderer could not do
  counts = { frames: 0, draws: 0, submits: 0 }
  #bindGroups = new Map(); #clears = new Map(); #fans = new Map(); #encoder = null; #usedTextures = new Set(); #usedBuffers = new Map(); #dead = []; #frame = null; #replaying = false; #turned = null
  camera = null

  static async create(canvas) {
    const adapter = await navigator.gpu?.requestAdapter({ powerPreference: 'high-performance' })
    if (!adapter) throw new Error('This browser has no WebGPU')
    const device = await adapter.requestDevice({ requiredLimits: { maxBufferSize: adapter.limits.maxBufferSize, maxStorageBufferBindingSize: adapter.limits.maxStorageBufferBindingSize } })
    return new Renderer(canvas, device, adapter)
  }

  constructor(canvas, device, adapter) {
    this.canvas = canvas
    this.device = device
    this.adapterInfo = adapter.info
    device.addEventListener('uncapturederror', e => this.problem(e.error.message))
    device.lost.then(info => this.problem('device lost: ' + info.message))
    this.context = canvas.getContext('webgpu')
    this.format = navigator.gpu.getPreferredCanvasFormat()
    this.context.configure({ device, format: this.format, alphaMode: 'opaque' })
    const module = device.createShaderModule({ code: `
      @group(0) @binding(0) var image: texture_2d<f32>;
      @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f { return vec4f(f32(i & 1) * 4 - 1, f32(i >> 1) * 4 - 1, 0, 1); }
      @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
        let size = vec2i(textureDimensions(image));
        return vec4f(textureLoad(image, vec2i(i32(p.x), size.y - 1 - i32(p.y)), 0).rgb, 1);
      }` })
    this.presentPipeline = device.createRenderPipeline({ layout: 'auto', vertex: { module }, fragment: { module, targets: [{ format: this.format }] } })
    this.nearest = device.createSampler()
  }

  problem(message) {
    this.problems.set(message, (this.problems.get(message) ?? 0) + 1)
  }

  get encoder() {
    return this.#encoder ??= this.device.createCommandEncoder()
  }

  /** Sends what is recorded so far. Uploads take effect before it is run, so it must happen before overwriting anything in use. */
  submit() {
    if (this.#pass) return this.problem('a resource changed inside a pass while in use')
    this.#pushes.forEach(page => page.used && this.device.queue.writeBuffer(page.gpu, 0, page.bytes, 0, page.used))
    if (this.#encoder) this.device.queue.submit([this.#encoder.finish()])
    this.#encoder = null
    this.#pushes.forEach(page => { page.used = 0 })
    this.#usedTextures.clear()
    this.#usedBuffers.clear()
    this.counts.submits++
  }

  #pushes = []
  /** Push constants live in uniform buffers here: every change gets a place of its own until the next submit. */
  #push(data) {
    let page = this.#pushes.find(page => page.used < PUSH_PAGE)
    if (!page) this.#pushes.push(page = { id: this.#pushes.length, used: 0, bytes: new Uint8Array(PUSH_PAGE), gpu: this.device.createBuffer({ size: PUSH_PAGE, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST }) })
    const offset = page.used
    page.bytes.set(data.subarray(0, PUSH_ROOM), offset)
    page.used += PUSH_ROOM
    return { page, offset }
  }

  /** Runs one chunk; true when it showed a frame. A pass never spans chunks. */
  execute(bytes) {
    // The last frame is over now, so what it was the last to use can go.
    for (const [map, id] of this.#dead) {
      map.get(id)?.gpu?.destroy()
      map.delete(id)
    }
    this.#dead.length = 0
    const presented = this.#run(bytes)
    this.submit()
    this.#frame = presented ? bytes : null // what came since may have ended things that the last frame used
    return presented
  }

  /** Draws the last frame again, with the view turned as it is now. */
  redraw() {
    if (!this.#frame) return
    this.#replaying = true
    try {
      this.#run(this.#frame)
      this.submit()
    } finally { this.#replaying = false }
  }

  /** Finds how a chunk's frame was looked at, before it is drawn; null when the chunk ends no frame. */
  look(bytes) {
    const d = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    for (let at = 0; at < bytes.length; at += 8 + d.getUint32(at + 4, true)) {
      if (d.getUint32(at, true) !== OP.CAMERA) continue
      const f = k => d.getFloat32(at + 8 + k * 4, true)
      return this.camera = { grabbed: d.getUint32(at + 8, true) === 1, projection: d.getUint32(at + 12, true), degreesX: f(2), degreesY: f(3), yaw: f(4), pitch: f(5),
        movedX: d.getFloat64(at + 32, true), movedY: d.getFloat64(at + 40, true), view: Array.from({ length: 9 }, (_, k) => f(10 + k)) }
    }
    return null
  }

  /** Turns the world, not the hand or the interface, by some degrees from where the game had it. */
  turn([yaw, pitch]) {
    if (!yaw && !pitch) { this.#turned = null; return }
    const r = Math.PI / 180, from = this.camera.pitch * r
    this.#turned = multiply(multiply(rotateX(from + pitch * r), rotateY(yaw * r)), rotateX(-from))
  }

  /** The world's projection with the turn applied after the game's own view rotation. */
  #turnedProjection(buffer) {
    this.lookBuffer ??= { id: 'look', gpu: this.device.createBuffer({ size: 256, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST }) }
    this.device.queue.writeBuffer(this.lookBuffer.gpu, 0, new Float32Array(multiply(new Float32Array(buffer.copy.buffer, 0, 16), this.#turned)))
    return this.lookBuffer
  }

  #run(bytes) {
    const d = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength), u = p => d.getUint32(p, true), i = p => d.getInt32(p, true), f = p => d.getFloat32(p, true)
    let presented = false
    for (let at = 0; at < bytes.length;) {
      const op = u(at), n = u(at + 4), p = at + 8
      at = p + n
      if (this.#replaying && SETUP.has(op)) continue
      switch (op) {
        case OP.CAMERA: break
        case OP.BUF_CREATE: {
          const size = u(p + 4) + 256 // room to round uniform bindings up
          this.buffers.set(u(p), { id: u(p), size, gpu: this.device.createBuffer({ size, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.INDEX | GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST }) })
          break
        }
        case OP.BUF_DATA: this.write(u(p), u(p + 4), bytes.subarray(p + 12, p + n), u(p + 8)); break
        case OP.PACKED: {
          const [id, offset, controls, tints, raw, tail] = [0, 4, 8, 12, 16, 20].map(o => u(p + o))
          const matrices = n - 24 - controls * 4 - tints * 4 - raw - tail
          let q = p + 24
          const take = (Type, size) => { const a = new Type(bytes.slice(q, q + size).buffer); q += size; return a }
          const c = take(Int32Array, controls * 4), m = take(Int16Array, matrices), t = take(Uint32Array, tints * 4), r = take(Uint32Array, raw)
          const vertices = decode(this.history, c, m, t, r)
          this.write(id, offset, vertices, 32)
          if (tail) this.write(id, offset + vertices.length, bytes.subarray(q, q + tail), 32)
          break
        }
        case OP.BUF_DESTROY: this.#retire(this.buffers, u(p)); break
        case OP.TEX_CREATE: this.createTexture(u(p), u(p + 4), u(p + 8), u(p + 12), u(p + 16), u(p + 20), bytes, p + 24, u); break
        case OP.TEX_DATA: {
          const id = u(p), t = this.textures.get(id), width = u(p + 20), height = u(p + 24)
          if (!t.known) break
          if (this.#usedTextures.has(id)) this.submit()
          this.device.queue.writeTexture({ texture: t.gpu, mipLevel: u(p + 4), origin: [u(p + 12), u(p + 16), u(p + 8)] }, bytes, { offset: p + 28, bytesPerRow: width * t.texel, rowsPerImage: height }, [width, height, 1])
          break
        }
        case OP.TEX_DESTROY: this.#retire(this.textures, u(p)); break
        case OP.VIEW_CREATE: {
          const t = this.textures.get(u(p + 4)), baseMipLevel = u(p + 8), mipLevelCount = u(p + 12)
          this.views.set(u(p), { id: u(p), texture: t, mip: baseMipLevel, sampled: t.gpu.createView({ baseMipLevel, mipLevelCount, dimension: t.cube ? 'cube' : '2d' }), target: t.cube ? null : t.gpu.createView({ baseMipLevel, mipLevelCount: 1 }) })
          break
        }
        case OP.VIEW_DESTROY: this.#retire(this.views, u(p)); break
        case OP.SAMPLER_CREATE: {
          const wrap = v => v === 0 ? 'repeat' : 'clamp-to-edge', filter = v => v === 0 ? 'nearest' : 'linear', lod = f(p + 24)
          const linear = u(p + 12) === 1 && u(p + 16) === 1 && lod > 0.25
          this.samplers.set(u(p), this.device.createSampler({ addressModeU: wrap(u(p + 4)), addressModeV: wrap(u(p + 8)), minFilter: filter(u(p + 12)), magFilter: filter(u(p + 16)), mipmapFilter: lod > 0.25 ? 'linear' : 'nearest', lodMaxClamp: Math.min(32, Math.max(0.25, lod)), maxAnisotropy: linear ? Math.max(1, u(p + 20)) : 1 }))
          break
        }
        case OP.SAMPLER_DESTROY: this.#retire(this.samplers, u(p)); break
        case OP.PIPE_CREATE: this.createPipeline(u(p), JSON.parse(text.decode(bytes.subarray(p + 8, p + 8 + u(p + 4))))); break
        case OP.PIPE_DESTROY: this.#retire(this.pipelines, u(p)); break
        case OP.PASS_BEGIN: at = this.pass(bytes, p, at, u, i, f); break
        case OP.CLEAR_COLOR: this.clear(u(p), [f(p + 4), f(p + 8), f(p + 12), f(p + 16)]); break
        case OP.CLEAR_DEPTH: this.clear(u(p), f(p + 4)); break
        case OP.CLEAR_REGION: this.clearRegion(this.textures.get(u(p)), this.textures.get(u(p + 4)), u(p + 24), [u(p + 8), u(p + 12), u(p + 16), u(p + 20)], [f(p + 32), f(p + 36), f(p + 40), f(p + 44)], f(p + 28)); break
        case OP.TEX_COPY: {
          const a = this.textures.get(u(p)), b = this.textures.get(u(p + 4)), mipLevel = u(p + 8)
          this.#usedTextures.add(a.id).add(b.id)
          this.encoder.copyTextureToTexture({ texture: a.gpu, mipLevel, origin: [u(p + 20), u(p + 24)] }, { texture: b.gpu, mipLevel, origin: [u(p + 12), u(p + 16)] }, [u(p + 28), u(p + 32)])
          break
        }
        case OP.PRESENT: this.present(this.views.get(u(p))); presented = true; break
        case OP.FRAME_STATS: this.history.endFrame(); this.counts.frames++; break
        case OP.SYNC: this.onSync?.(u(p)); break
        case OP.END: this.onEnd?.(u(p)); break
        case OP.MARK: this.onMark?.(text.decode(bytes.subarray(p + 4, p + 4 + u(p)))); break
        default: this.problem('unknown record ' + op)
      }
    }
    return presented
  }

  #retire(map, id) {
    this.#dead.push([map, id])
  }

  /** A buffer's bytes go in ahead of every draw recorded since the last submit, so overwriting bytes one of them reads needs a submit first. */
  write(id, offset, data, usage) {
    const buffer = this.buffers.get(id), used = this.#usedBuffers.get(id)
    if (used?.some(([from, to]) => offset < to && offset + data.length > from)) {
      this.submit()
    }
    this.device.queue.writeBuffer(buffer.gpu, offset, data)
    if (used) used.push([offset, offset + data.length])
    else this.#usedBuffers.set(id, [[offset, offset + data.length]])
    if (usage & TEXEL_USAGE || usage & UNIFORM_USAGE && buffer.size <= 512) {
      buffer.copy ??= new Uint8Array(buffer.size)
      buffer.copy.set(data, offset)
      buffer.version = (buffer.version ?? 0) + 1
    }
  }

  createTexture(id, usage, width, height, layers, mips, bytes, p, u) {
    const name = text.decode(bytes.subarray(p + 4, p + 4 + u(p))), known = COLOR[name], [format, texel] = known ?? COLOR.RGBA8_UNORM
    if (!known) this.problem('texture format ' + name) // stays empty
    this.textures.set(id, { id, format, texel, known, width, height, mips, depth: name.startsWith('D'), cube: (usage & CUBE) !== 0,
      gpu: this.device.createTexture({ size: [width, height, layers], mipLevelCount: mips, format, usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC | GPUTextureUsage.RENDER_ATTACHMENT }) })
  }

  createPipeline(id, info) {
    const pipeline = { id, info, variants: new Map() }
    this.pipelines.set(id, pipeline)
    if (info.error) return
    const stage = type => info.stages.find(s => s.type === type).wgsl
    pipeline.vertex = this.device.createShaderModule({ code: stage('VERTEX'), label: info.name })
    pipeline.fragment = this.device.createShaderModule({ code: stage('FRAGMENT'), label: info.name })
    pipeline.cube = info.uniforms.map((_, b) => new RegExp(`@binding\\(${b}\\)\\s*var \\w+: texture_cube`).test(stage('FRAGMENT') + stage('VERTEX')))
  }

  /** The pipeline for these attachments. depthMask has a bit for each binding that samples a depth texture, which cannot be filtered. */
  variant(pipeline, targets, depth, depthMask, stripFormat) {
    const key = `${targets.join()}|${depth}|${depthMask}|${stripFormat}`
    let v = pipeline.variants.get(key)
    if (v !== undefined) return v
    try { v = this.#makeVariant(pipeline, targets, depth, depthMask, stripFormat) } catch (e) {
      v = null
      this.problem(`${pipeline.info.name}: ${e.message}`)
    }
    pipeline.variants.set(key, v)
    return v
  }

  #makeVariant(pipeline, targets, depth, depthMask, stripFormat) {
    const { info } = pipeline
    const visibility = GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, entries = []
    info.uniforms.forEach((uniform, binding) => {
      if (uniform.type === 'UNIFORM_BUFFER') entries.push({ binding, visibility, buffer: { type: 'uniform', hasDynamicOffset: true } })
      else if (uniform.type === 'TEXEL_BUFFER') entries.push({ binding, visibility, texture: { sampleType: TEXEL[uniform.format]?.[2] ?? 'sint' } })
      else {
        const unfiltered = depthMask >> binding & 1
        entries.push({ binding, visibility, texture: { sampleType: unfiltered ? 'unfilterable-float' : 'float', viewDimension: pipeline.cube[binding] ? 'cube' : '2d' } },
          { binding: binding + SAMPLER_OFFSET, visibility, sampler: { type: unfiltered ? 'non-filtering' : 'filtering' } })
      }
    })
    if (info.push) entries.push({ binding: PUSH_BINDING, visibility, buffer: { type: 'uniform', hasDynamicOffset: true } })
    const layout = this.device.createBindGroupLayout({ entries })
    const state = info.depth, topology = TOPOLOGY[info.topology]
    return { layout, pipeline: this.device.createRenderPipeline({
      label: info.name, layout: this.device.createPipelineLayout({ bindGroupLayouts: [layout] }),
      vertex: { module: pipeline.vertex, buffers: Array.from({ length: Math.max(0, ...info.vertexBuffers.map(b => b.slot + 1)) }, (_, slot) => {
        const b = info.vertexBuffers.find(b => b.slot === slot)
        return b ? { arrayStride: b.stride, stepMode: b.stepRate ? 'instance' : 'vertex', attributes: info.attributes.filter(a => a.slot === slot).map(a => ({ shaderLocation: a.location, offset: a.offset, format: vertexFormat(a.format) })) } : null
      }) },
      fragment: { module: pipeline.fragment, targets: targets.map((format, k) => {
        const t = info.targets[k]
        return format ? { format, writeMask: t ? t.mask & 15 : 0, blend: t?.blend ? { color: equation(t.blend.color), alpha: equation(t.blend.alpha) } : undefined } : null
      }) },
      primitive: { topology, frontFace: 'cw', cullMode: info.cull && topology.startsWith('triangle') ? 'back' : 'none', stripIndexFormat: topology.endsWith('strip') ? stripFormat : undefined },
      depthStencil: depth ? { format: depth, depthCompare: state ? COMPARE[state.compare] : 'always', depthWriteEnabled: state?.write ?? false, depthBias: topology.startsWith('triangle') ? state?.bias ?? 0 : 0, depthBiasSlopeScale: topology.startsWith('triangle') ? state?.biasSlope ?? 0 : 0 } : undefined,
    }) }
  }

  #pass = null

  /** Runs records from PASS_BEGIN's payload at p to PASS_END; returns where the next record starts. */
  pass(bytes, p, at, u, i, f) {
    p += 4 + (u(p) + 3 & ~3)
    const area = [u(p), u(p + 4), u(p + 8), u(p + 12)], count = u(p + 16)
    p += 20
    const colors = []
    for (let k = 0; k < count; k++, p += 24) colors.push(u(p) ? { view: this.views.get(u(p)), clear: u(p + 4) ? [f(p + 8), f(p + 12), f(p + 16), f(p + 20)] : null } : null)
    const depth = u(p) ? { view: this.views.get(u(p)), clear: u(p + 4) ? f(p + 8) : null } : null
    const any = colors.find(c => c)?.view ?? depth.view, width = Math.max(1, any.texture.width >> any.mip), height = Math.max(1, any.texture.height >> any.mip)
    const whole = area[0] === 0 && area[1] === 0 && area[2] >= width && area[3] >= height
    if (!whole && (colors.some(c => c?.clear) || depth?.clear != null)) {
      colors.forEach((c, k) => c?.clear && this.clearRegion(c.view.texture, k === 0 && depth?.clear != null ? depth.view.texture : null, c.view.mip, area, c.clear, depth?.clear ?? 0))
    }
    const gpu = this.#pass = this.encoder.beginRenderPass({
      colorAttachments: colors.map(c => c && { view: c.view.target, loadOp: whole && c.clear ? 'clear' : 'load', clearValue: c.clear ?? undefined, storeOp: 'store' }),
      depthStencilAttachment: depth ? { view: depth.view.target, depthLoadOp: whole && depth.clear != null ? 'clear' : 'load', depthClearValue: depth.clear ?? 0, depthStoreOp: 'store' } : undefined })
    for (const c of colors) if (c) this.#usedTextures.add(c.view.texture.id)
    if (depth) this.#usedTextures.add(depth.view.texture.id)
    const targets = colors.map(c => c && c.view.texture.format), depthFormat = depth?.view.texture.format ?? null
    const scissor = (x, y, w, h) => {
      const x0 = Math.min(width, Math.max(0, x)), y0 = Math.min(height, Math.max(0, y))
      gpu.setScissorRect(x0, y0, Math.max(0, Math.min(width, x + w) - x0), Math.max(0, Math.min(height, y + h) - y0))
    }
    scissor(...area)
    let pipeline = null, bound = [], dirty = false, usable = false, push = null, indexBuffer = null, indexBytes = 4, current = null
    /** Sets what the next draw needs; false when it cannot be drawn. One bad draw must not cost the rest of the picture. */
    const prepare = () => {
      if (!pipeline?.vertex) return false
      if (!dirty) return usable
      dirty = usable = false
      let mask = 0
      bound.forEach((b, k) => { if (b?.view?.texture.depth) mask |= 1 << k })
      const variant = this.variant(pipeline, targets, depthFormat, mask, indexBytes === 2 ? 'uint16' : 'uint32')
      if (!variant) return false
      if (current !== variant) gpu.setPipeline((current = variant).pipeline)
      if (pipeline.info.push && !push) return false
      const group = this.bindGroup(pipeline, variant, bound, push), offsets = bound.filter(b => b?.buffer && !b.texel).map(b => b.offset)
      if (!group) return false
      gpu.setBindGroup(0, group, pipeline.info.push ? [...offsets, push.offset] : offsets)
      return usable = true
    }
    for (let done = false; !done;) {
      const op = u(at), n = u(at + 4), q = at + 8
      at = q + n
      if (this.#replaying && SETUP.has(op)) continue
      switch (op) {
        case OP.PASS_END: done = true; break
        case OP.SET_PIPE: pipeline = this.pipelines.get(u(q)); bound = new Array(pipeline.info.uniforms.length).fill(null); dirty = true; break
        case OP.SET_BUFFER: {
          const k = u(q), texel = pipeline.info.uniforms[k].type === 'TEXEL_BUFFER', b = { buffer: this.buffers.get(u(q + 4)), offset: u(q + 8), length: u(q + 12), texel }
          bound[k] = b
          dirty = true
          if (this.#turned && b.buffer.id === this.camera.projection && b.buffer.copy && pipeline.info.uniforms[k].name === 'Projection') b.buffer = this.#turnedProjection(b.buffer)
          if (!texel) {
            const used = this.#usedBuffers.get(b.buffer.id)
            used ? used.push([b.offset, b.offset + b.length]) : this.#usedBuffers.set(b.buffer.id, [[b.offset, b.offset + b.length]])
          }
          break
        }
        case OP.SET_TEXTURE: {
          const view = this.views.get(u(q + 4))
          bound[u(q)] = { view, sampler: this.samplers.get(u(q + 8)), samplerId: u(q + 8) }
          this.#usedTextures.add(view.texture.id)
          dirty = true
          break
        }
        case OP.PUSH: push = this.#push(bytes.subarray(q, q + n)); dirty = true; break
        case OP.SCISSOR: scissor(i(q), i(q + 4), i(q + 8), i(q + 12)); break
        case OP.SCISSOR_OFF: scissor(...area); break
        case OP.VERTEX_BUFFER: gpu.setVertexBuffer(u(q), this.buffers.get(u(q + 4)).gpu, u(q + 8), u(q + 12)); break
        case OP.INDEX_BUFFER: {
          const bytesPer = u(q + 4)
          if (bytesPer !== indexBytes) dirty = true
          indexBuffer = this.buffers.get(u(q)).gpu
          indexBytes = bytesPer
          gpu.setIndexBuffer(indexBuffer, bytesPer === 2 ? 'uint16' : 'uint32')
          break
        }
        case OP.DRAW_INDEXED:
          if (!prepare()) break
          for (let e = q; e < at; e += 20) if (u(e)) gpu.drawIndexed(u(e), u(e + 4), u(e + 8), i(e + 12), u(e + 16))
          this.counts.draws += n / 20
          break
        case OP.DRAW:
          if (!prepare()) break
          for (let e = q; e < at; e += 16) {
            if (pipeline.info.topology === 'TRIANGLE_FAN') {
              gpu.setIndexBuffer(this.fan(u(e)), 'uint16')
              gpu.drawIndexed((u(e) - 2) * 3, u(e + 4), 0, u(e + 8), u(e + 12))
              if (indexBuffer) gpu.setIndexBuffer(indexBuffer, indexBytes === 2 ? 'uint16' : 'uint32')
            } else gpu.draw(u(e), u(e + 4), u(e + 8), u(e + 12))
          }
          this.counts.draws += n / 16
          break
        case OP.BUF_DATA: this.write(u(q), u(q + 4), bytes.subarray(q + 12, q + n), u(q + 8)); break
default: this.#run(bytes.subarray(q - 8, at)) // things made or filled between draws
      }
    }
    gpu.end()
    this.#pass = null
    return at
  }

  bindGroup(pipeline, variant, bound, push) {
    let key = `${pipeline.id}/${variant.id ??= this.counts.variants = (this.counts.variants ?? 0) + 1}`
    for (const b of bound) key += !b ? '/-' : b.texel ? `/x${b.buffer.id}.${b.buffer.version}.${b.offset}` : b.buffer ? `/${b.buffer.id}.${b.length}` : `/${b.view.id}.${b.samplerId}`
    if (pipeline.info.push) key += `/p${push.page.id}`
    let group = this.#bindGroups.get(key)
    if (group) return group
    const entries = []
    for (let k = 0; k < bound.length; k++) {
      const b = bound[k]
      if (!b) { this.problem(`${pipeline.info.name}: ${pipeline.info.uniforms[k].name} not set`); return null }
      if (b.texel) entries.push({ binding: k, resource: this.texelTexture(b, TEXEL[pipeline.info.uniforms[k].format]).createView() })
      else if (b.buffer) entries.push({ binding: k, resource: { buffer: b.buffer.gpu, size: b.length + 15 & ~15 } })
      else entries.push({ binding: k, resource: b.view.sampled }, { binding: k + SAMPLER_OFFSET, resource: b.view.texture.depth ? this.nearest : b.sampler })
    }
    if (pipeline.info.push) entries.push({ binding: PUSH_BINDING, resource: { buffer: push.page.gpu, size: pipeline.info.push + 15 & ~15 } })
    if (this.#bindGroups.size > 4000) this.#bindGroups.clear()
    this.#bindGroups.set(key, group = this.device.createBindGroup({ layout: variant.layout, entries }))
    return group
  }

  /** WebGPU has no texel buffers; the shaders read a TEXEL_WIDTH wide texture instead. */
  texelTexture(b, [format, size]) {
    const count = Math.floor(b.length / size), rows = Math.max(1, Math.ceil(count / TEXEL_WIDTH)), data = new Uint8Array(rows * TEXEL_WIDTH * size)
    if (b.buffer.copy) data.set(b.buffer.copy.subarray(b.offset, b.offset + b.length))
    const texture = this.device.createTexture({ size: [TEXEL_WIDTH, rows], format, usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST })
    this.device.queue.writeTexture({ texture }, data, { bytesPerRow: TEXEL_WIDTH * size }, [TEXEL_WIDTH, rows])
    return texture
  }

  /** Indices that draw a triangle fan of n vertices as a list. */
  fan(n) {
    if (!this.#fans.has(n)) {
      const list = new Uint16Array((n - 2) * 3 + 1 & ~1)
      for (let k = 0; k < n - 2; k++) list.set([0, k + 1, k + 2], k * 3)
      const buffer = this.device.createBuffer({ size: list.byteLength, usage: GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST })
      this.device.queue.writeBuffer(buffer, 0, list)
      this.#fans.set(n, buffer)
    }
    return this.#fans.get(n)
  }

  clear(id, value) {
    const t = this.textures.get(id)
    this.#usedTextures.add(id)
    for (let mip = 0; mip < t.mips; mip++) {
      const view = t.gpu.createView({ baseMipLevel: mip, mipLevelCount: 1, dimension: '2d', arrayLayerCount: 1 })
      this.encoder.beginRenderPass(t.depth ? { colorAttachments: [], depthStencilAttachment: { view, depthLoadOp: 'clear', depthClearValue: value, depthStoreOp: 'store' } }
        : { colorAttachments: [{ view, loadOp: 'clear', clearValue: value, storeOp: 'store' }] }).end()
    }
  }

  /** WebGPU clears whole attachments only, so part of one is cleared by drawing over it. */
  clearRegion(color, depth, mip, [x, y, w, h], value, depthValue) {
    const key = `${color.format}|${depth?.format}`
    if (!this.#clears.has(key)) {
      const module = this.device.createShaderModule({ code: `
        struct Clear { color: vec4f, depth: f32 }
        @group(0) @binding(0) var<uniform> clear: Clear;
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f { return vec4f(f32(i & 1) * 4 - 1, f32(i >> 1) * 4 - 1, clear.depth, 1); }
        @fragment fn fs() -> @location(0) vec4f { return clear.color; }` })
      this.#clears.set(key, this.device.createRenderPipeline({ layout: 'auto', vertex: { module }, fragment: { module, targets: [{ format: color.format }] },
        depthStencil: depth ? { format: depth.format, depthCompare: 'always', depthWriteEnabled: true } : undefined }))
    }
    const pipeline = this.#clears.get(key), buffer = this.device.createBuffer({ size: 32, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST })
    this.device.queue.writeBuffer(buffer, 0, new Float32Array([...value, depthValue, 0, 0, 0]))
    const one = t => t.gpu.createView({ baseMipLevel: mip, mipLevelCount: 1 })
    const pass = this.encoder.beginRenderPass({ colorAttachments: [{ view: one(color), loadOp: 'load', storeOp: 'store' }], depthStencilAttachment: depth ? { view: one(depth), depthLoadOp: 'load', depthStoreOp: 'store' } : undefined })
    const width = Math.max(1, color.width >> mip), height = Math.max(1, color.height >> mip)
    pass.setScissorRect(Math.min(x, width), Math.min(y, height), Math.max(0, Math.min(w, width - x)), Math.max(0, Math.min(h, height - y)))
    pass.setPipeline(pipeline)
    pass.setBindGroup(0, this.device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer } }] }))
    pass.draw(3)
    pass.end()
    this.#usedTextures.add(color.id)
    if (depth) this.#usedTextures.add(depth.id)
  }

  present(view) {
    const { width, height } = view.texture
    if (this.canvas.width !== width || this.canvas.height !== height) Object.assign(this.canvas, { width, height })
    const pass = this.encoder.beginRenderPass({ colorAttachments: [{ view: this.context.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }] })
    pass.setPipeline(this.presentPipeline)
    pass.setBindGroup(0, this.device.createBindGroup({ layout: this.presentPipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: view.target }] }))
    pass.draw(3)
    pass.end()
  }
}
