#!/usr/bin/env node
// Builds the mod and runs Minecraft 26.3 + Fabric with no display, GPU or sound device.
//   game.mjs build | game.mjs run [-Dprop=value ...] | game.mjs bundle (see vps.sh)
// Game files are read from an existing launcher's folder (LAUNCHER_DIR); nothing there is written.
import { execFileSync, spawn } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, writeFileSync, readdirSync, rmSync, cpSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const env = process.env
const prism = env.LAUNCHER_DIR ?? join(homedir(), '.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher')
const versionFile = env.VERSION_JSON ?? join(homedir(), '.minecraft/versions/26.3/26.3.json')
const loaderFile = join(prism, 'meta/net.fabricmc.fabric-loader/0.20.1.json')
const libraries = join(prism, 'libraries')
const client = join(libraries, 'com/mojang/minecraft/26.3/minecraft-26.3-client.jar')
const out = join(root, 'mod/build')

const mavenPath = name => {
  const [group, artifact, version, classifier] = name.split(':')
  return `${group.replaceAll('.', '/')}/${artifact}/${version}/${artifact}-${version}${classifier ? '-' + classifier : ''}.jar`
}

/** The same library in Gradle's cache, which keeps each file under a folder named by its hash. */
function gradleCopy(path) {
  const parts = path.split('/'), file = parts.pop(), version = parts.pop(), artifact = parts.pop()
  const dir = join(homedir(), '.gradle/caches/modules-2/files-2.1', parts.join('.'), artifact, version)
  if (!existsSync(dir)) return null
  return readdirSync(dir).map(hash => join(dir, hash, file)).find(existsSync)
}

function classpath() {
  const version = JSON.parse(readFileSync(versionFile)), loader = JSON.parse(readFileSync(loaderFile))
  const allowed = lib => !lib.rules || lib.rules.reduce((ok, r) => !r.os || r.os.name === 'linux' ? r.action === 'allow' : ok, false)
  const names = new Map() // the loader's libraries win over the game's
  for (const lib of [...version.libraries.filter(allowed), ...loader.libraries]) {
    const parts = lib.name.split(':')
    names.set([parts[0], parts[1], parts[3]].join(':'), mavenPath(lib.name))
  }
  const found = [], missing = []
  for (const path of names.values()) {
    const at = [join(libraries, path), gradleCopy(path)].find(p => p && existsSync(p))
    at ? found.push(at) : missing.push(path)
  }
  if (missing.length) console.error('missing libraries:', missing.join(' '))
  return { version, loader, jars: [...found, client] }
}

/** Runs a JVM in a memory-capped scope, so it dies instead of taking the machine with it. */
const capped = (mem, args) => ['--user', '--scope', '-q', '-p', `MemoryMax=${mem}`, '-p', 'MemorySwapMax=0', ...args]

function build() {
  const { jars } = classpath()
  rmSync(out, { recursive: true, force: true })
  mkdirSync(join(out, 'classes'), { recursive: true })
  const src = join(root, 'mod/src/main')
  const files = readdirSync(join(src, 'java'), { recursive: true }).filter(f => f.endsWith('.java')).map(f => join(src, 'java', f))
  execFileSync('systemd-run', capped('1G', ['javac', '-J-Xmx512m', '-proc:none', '--release', '25', '-nowarn', '-cp', jars.join(':'), '-d', join(out, 'classes'), ...files]), { stdio: 'inherit' })
  cpSync(join(src, 'resources'), join(out, 'classes'), { recursive: true })
  execFileSync('jar', ['-J-Xmx256m', '-cf', join(out, 'weblauncher.jar'), '-C', join(out, 'classes'), '.'], { stdio: 'inherit' })
}

const OPTIONS = ['onboardAccessibility:false', 'pauseOnLostFocus:false', 'tutorialStep:none', 'enableVsync:false', 'inactivityFpsLimit:"minimized"']
const NO_DEVICES = { SDL_VIDEO_DRIVER: 'dummy', ALSOFT_DRIVERS: 'null', DISPLAY: '', WAYLAND_DISPLAY: '' }

/** Java's arguments, given where everything is. */
const command = ({ version, loader }, at, jvmArgs) => [`-Xmx${at.heap}`, '-XX:+UseCompactObjectHeaders', '--enable-native-access=ALL-UNNAMED', '--sun-misc-unsafe-memory-access=allow',
  `-Dfabric.addMods=${at.mod}`, `-Dweblauncher.socket=${at.socket}`, ...jvmArgs, '-cp', at.jars.join(':'), loader.mainClass?.client ?? loader.mainClass,
  '--username', 'Bench', '--uuid', '00000000000000000000000000000001', '--accessToken', '0', '--version', '26.3', '--gameDir', at.dir,
  '--assetsDir', at.assets, '--assetIndex', version.assetIndex.id, '--width', at.width, '--height', at.height]

function run(jvmArgs) {
  const { jars, ...game } = classpath(), dir = join(root, 'run')
  mkdirSync(dir, { recursive: true })
  if (!existsSync(join(dir, 'options.txt'))) writeFileSync(join(dir, 'options.txt'), [`maxFps:${env.FPS ?? 60}`, `renderDistance:${env.VIEW ?? 12}`, ...OPTIONS, ''].join('\n'))
  const args = command(game, { jars, dir, heap: env.HEAP ?? '1G', mod: join(out, 'weblauncher.jar'), socket: env.SOCKET ?? join(dir, 'relay.sock'),
    assets: join(prism, 'assets'), width: env.W ?? '1920', height: env.H ?? '1080' }, jvmArgs)
  const pin = env.CPUS ? ['taskset', '-c', env.CPUS] : []
  const child = spawn('systemd-run', capped(env.MEM ?? '2G', [...pin, 'java', ...args]), { cwd: dir, stdio: 'inherit', env: { ...env, ...NO_DEVICES } })
  child.on('exit', (code, signal) => process.exit(code ?? (signal ? 1 : 0)))
}

/**
 * Collects everything a server needs into dist/test, for the owner's own server only: it holds Minecraft's files, so it
 * must never be published. Music is left out, as there is no sound yet.
 */
function bundle() {
  build()
  const { version, loader, jars } = classpath(), to = join(root, 'dist/test'), index = JSON.parse(readFileSync(join(prism, `assets/indexes/${version.assetIndex.id}.json`)))
  const put = (from, path) => { mkdirSync(dirname(join(to, path)), { recursive: true }); cpSync(from, join(to, path), { recursive: true }) }
  rmSync(to, { recursive: true, force: true })
  const kept = Object.entries(index.objects).filter(([name]) => !/^minecraft\/sounds\/(music|records)\//.test(name))
  for (const { hash } of new Map(kept.map(([, o]) => [o.hash, o])).values()) put(join(prism, 'assets/objects', hash.slice(0, 2), hash), `assets/objects/${hash.slice(0, 2)}/${hash}`)
  mkdirSync(join(to, 'assets/indexes'), { recursive: true })
  writeFileSync(join(to, `assets/indexes/${version.assetIndex.id}.json`), JSON.stringify({ ...index, objects: Object.fromEntries(kept) }))
  const used = jars.filter(j => !/natives-linux-(arm64|arm32|riscv64|ppc64le)/.test(j))
  const names = used.map((j, i) => { const name = `libraries/${i}-${j.split('/').pop()}`; put(j, name); return name })
  put(join(prism, 'java', version.javaVersion.component), 'java')
  put(join(out, 'weblauncher.jar'), 'weblauncher.jar')
  put(join(root, 'daemon/target/x86_64-unknown-linux-musl/release/weblauncher'), 'weblauncher')
  put(join(root, 'scripts/on-server.sh'), 'run.sh')
  // Paths are relative to run/, where the game runs.
  const args = command({ version, loader }, { jars: names.map(n => '../' + n), dir: '.', heap: '${HEAP:-1G}', mod: '../weblauncher.jar', socket: '$PWD/relay.sock', assets: '../assets', width: '${W:-1920}', height: '${H:-1080}' }, [])
  const quoted = args.map(a => `"${a}"`), at = quoted.indexOf('"-cp"')
  writeFileSync(join(to, 'game.sh'), ['#!/bin/sh', '# The game itself; run.sh starts it. Arguments go to Java.', 'cd "$(dirname "$0")/run" || exit 1',
    '[ -f options.txt ] || cat > options.txt <<END', 'maxFps:${FPS:-60}', 'renderDistance:${VIEW:-12}', ...OPTIONS, 'END',
    'export LC_ALL=C.UTF-8 # or worlds and files with other letters in their names break',
    `export ${Object.entries(NO_DEVICES).map(([k, v]) => `${k}=${v}`).join(' ')}`,
    `exec ../java/bin/java ${quoted.slice(0, at).join(' ')} "$@" ${quoted.slice(at).join(' ')}`, ''].join('\n'), { mode: 0o755 })
}

const [task, ...rest] = process.argv.slice(2)
if (task === 'build') build()
else if (task === 'run') run(rest)
else if (task === 'bundle') bundle()
else process.exit(console.error('usage: game.mjs build | run [-Dprop=value ...] | bundle') ?? 2)
