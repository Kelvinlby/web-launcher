// Mouse and keyboard for the game. Messages are {u32 type, u32 bytes, payload}; see mod/.../render/Input.java.
const MOVE = 1, BUTTON = 2, WHEEL = 3, KEY = 4, TEXT = 5, RELEASE_ALL = 6, ESCAPE = 41

// SDL scancodes, which are USB HID usages, by DOM key code.
const SCANCODE = { Enter: 40, Escape: ESCAPE, Backspace: 42, Tab: 43, Space: 44, Minus: 45, Equal: 46, BracketLeft: 47, BracketRight: 48, Backslash: 49, Semicolon: 51, Quote: 52, Backquote: 53, Comma: 54, Period: 55, Slash: 56, CapsLock: 57,
  PrintScreen: 70, ScrollLock: 71, Pause: 72, Insert: 73, Home: 74, PageUp: 75, Delete: 76, End: 77, PageDown: 78, ArrowRight: 79, ArrowLeft: 80, ArrowDown: 81, ArrowUp: 82, NumLock: 83, NumpadDivide: 84, NumpadMultiply: 85, NumpadSubtract: 86,
  NumpadAdd: 87, NumpadEnter: 88, Numpad0: 98, NumpadDecimal: 99, IntlBackslash: 100, ControlLeft: 224, ShiftLeft: 225, AltLeft: 226, MetaLeft: 227, ControlRight: 228, ShiftRight: 229, AltRight: 230, MetaRight: 231 }
for (let i = 0; i < 26; i++) SCANCODE['Key' + String.fromCharCode(65 + i)] = 4 + i
for (let i = 1; i <= 9; i++) SCANCODE['Digit' + i] = 29 + i, SCANCODE['Numpad' + i] = 88 + i
SCANCODE.Digit0 = 39
for (let i = 1; i <= 12; i++) SCANCODE['F' + i] = 57 + i
const NAMED_KEYCODE = { Enter: 13, Escape: 27, Backspace: 8, Tab: 9, Delete: 127 }
const keycode = e => NAMED_KEYCODE[e.key] ?? (e.key.length === 1 ? e.key.toLowerCase().codePointAt(0) : 0x40000000 | (SCANCODE[e.code] ?? 0))
const modifiers = e => (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 64 : 0) | (e.altKey ? 256 : 0) | (e.metaKey ? 1024 : 0)

export class Input {
  /** All mouse movement sent so far. What the game has not used yet, the page turns the view by itself. */
  moved = { x: 0, y: 0 }
  #keys = new Map(); #buttons = new Set() // what is held down, by scancode and by button
  #grabbed = false; #expectUnlock = false; #at = { x: 0, y: 0 }

  constructor(canvas, send) {
    this.canvas = canvas
    this.send = send
    canvas.addEventListener('contextmenu', e => e.preventDefault())
    canvas.addEventListener('mousemove', e => this.#move(e))
    canvas.addEventListener('mousedown', e => {
      e.preventDefault()
      if (this.#grabbed && !this.locked) return this.#lock() // that click was for getting the mouse back
      this.#button(e, 1)
    })
    addEventListener('mouseup', e => this.#button(e, 0))
    canvas.addEventListener('wheel', e => { e.preventDefault(); this.#floats(WHEEL, -Math.sign(e.deltaX), -Math.sign(e.deltaY)) }, { passive: false })
    addEventListener('keydown', e => this.#key(e, e.repeat ? -1 : 1))
    addEventListener('keyup', e => this.#key(e, 0))
    addEventListener('blur', () => { this.#keys.clear(); this.#buttons.clear(); this.#message(RELEASE_ALL, new ArrayBuffer(0)) })
    document.addEventListener('pointerlockchange', () => {
      // Granted too late: the game has given the mouse back meanwhile.
      if (this.locked && !this.#grabbed) { this.#expectUnlock = true; return document.exitPointerLock() }
      // The browser keeps Escape for itself while it holds the mouse, so losing the mouse is how it shows.
      if (!this.locked && this.#grabbed && !this.#expectUnlock && document.hasFocus()) this.#press(ESCAPE, 27)
      this.#expectUnlock = false
    })
  }

  /** Presses again what is still held, after the game was made to let go of it. */
  resend() {
    if (!this.#grabbed) return // in a menu it would click twice
    for (const key of this.#keys.values()) this.#ints(KEY, ...key, 1)
    for (const button of this.#buttons) this.#ints(BUTTON, button + 1, 1)
  }

  get locked() { return document.pointerLockElement === this.canvas }

  /** Follows the game: it takes the mouse to play and gives it back for menus. */
  set grabbed(value) {
    if (value === this.#grabbed) return
    this.#grabbed = value
    if (value) this.#lock()
    else if (this.locked) { this.#expectUnlock = true; document.exitPointerLock() }
  }

  async #lock() {
    try { await this.canvas.requestPointerLock({ unadjustedMovement: true }) } catch { try { await this.canvas.requestPointerLock() } catch { /* the next click tries again */ } }
  }

  #message(type, payload) {
    const message = new Uint8Array(8 + payload.byteLength), head = new DataView(message.buffer)
    head.setUint32(0, type, true)
    head.setUint32(4, payload.byteLength, true)
    message.set(new Uint8Array(payload.buffer ?? payload), 8)
    this.send(message)
  }
  #floats(type, ...values) { this.#message(type, new Float32Array(values)) }
  #ints(type, ...values) { this.#message(type, new Int32Array(values)) }

  #move(e) {
    if (this.#grabbed && !this.locked) return
    const { canvas } = this, box = canvas.getBoundingClientRect(), scale = Math.min(box.width / canvas.width, box.height / canvas.height)
    if (!this.locked) this.#at = { x: (e.clientX - box.left - (box.width - canvas.width * scale) / 2) / scale, y: (e.clientY - box.top - (box.height - canvas.height * scale) / 2) / scale }
    this.moved.x = this.moved.x + Math.fround(e.movementX)
    this.moved.y = this.moved.y + Math.fround(e.movementY)
    this.#floats(MOVE, this.#at.x, this.#at.y, e.movementX, e.movementY)
  }

  #button(e, action) {
    // Released anywhere, but only what was pressed here.
    if (action) this.#buttons.add(e.button)
    else if (!this.#buttons.delete(e.button)) return
    if (!this.locked) this.#move(e)
    this.#ints(BUTTON, e.button + 1, action) // left, middle, right as SDL counts them
  }

  #press(scancode, code) {
    this.#ints(KEY, scancode, code, 0, 1)
    this.#ints(KEY, scancode, code, 0, 0)
  }

  #key(e, action) {
    const scancode = SCANCODE[e.code]
    if (scancode === undefined || document.body.classList.contains('waiting')) return // a notice has the keyboard
    if (e.code !== 'F12') e.preventDefault()
    const key = [scancode, keycode(e), modifiers(e)]
    action ? this.#keys.set(scancode, key) : this.#keys.delete(scancode)
    this.#ints(KEY, ...key, action)
    if (action && [...e.key].length === 1 && !e.ctrlKey && !e.metaKey) this.#message(TEXT, new TextEncoder().encode(e.key))
  }
}
