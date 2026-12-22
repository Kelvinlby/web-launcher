#!/usr/bin/env node
// A worse network in front of the daemon:   slow-link.mjs [Mbps 50] [ping ms 100] [port 8780] [to 8770]
// The rate counts for what the browser receives. Send SIGUSR2 to cut every connection, as when a network drops.
import { connect, createServer } from 'node:net'
const [mbps = 50, ping = 100, port = 8780, to = 8770] = process.argv.slice(2).map(Number)
const open = new Set()
let free = 0 // when the shared link has sent all it was given
const pass = (from, into, limited) => from.on('data', data => {
  const now = performance.now()
  if (limited) free = Math.max(free, now) + data.length * 8 / mbps / 1000
  const wait = (limited ? free - now : 0) + ping / 2
  // Little fits into the link; the rest waits at the sender, as with real TCP.
  if (limited && free - now > 60) { from.pause(); setTimeout(() => from.resume(), free - now - 40) }
  setTimeout(() => into.writable && into.write(data), wait)
}).on('close', () => setTimeout(() => into.destroy(), ping / 2)).on('error', () => {})
createServer(client => {
  const daemon = connect(to, '127.0.0.1')
  open.add(client).add(daemon)
  client.on('close', () => { open.delete(client); open.delete(daemon) })
  client.setNoDelay(true)
  daemon.setNoDelay(true)
  pass(client, daemon, false)
  pass(daemon, client, true)
}).listen(port, '127.0.0.1', () => console.log(`http://localhost:${port}/play  ${mbps} Mbps, ${ping} ms`))
process.on('SIGUSR2', () => { for (const s of open) s.destroy() })
