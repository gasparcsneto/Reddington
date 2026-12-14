// Synthetic downstream effect inside the disposable network.
const http = require('node:http')

const effects = new Set()
const attempts = new Map()
const events = []
let active = 0
let peak = 0

http.createServer((request, response) => {
  const url = new URL(request.url, 'http://localhost')
  response.setHeader('content-type', 'application/json')
  if (url.pathname === '/state') {
    response.end(JSON.stringify({ events, effects: [...effects], active, peak }))
    return
  }
  const key = url.searchParams.get('key') ?? ''
  if (url.pathname !== '/effect' || !/^[a-z0-9-]{1,48}$/.test(key)) {
    response.statusCode = 400
    response.end('{}')
    return
  }
  const attempt = (attempts.get(key) ?? 0) + 1
  attempts.set(key, attempt)
  if (url.searchParams.get('retry') === '1' && attempt === 1) {
    events.push({ key, attempt, outcome: 'transient', at: Date.now() })
    response.statusCode = 503
    response.end('{}')
    return
  }
  const duplicate = effects.has(key)
  effects.add(key)
  events.push({ key, attempt, outcome: duplicate ? 'duplicate' : 'committed', at: Date.now() })
  active += 1
  peak = Math.max(peak, active)
  const delay = attempt === 1 ? Number(url.searchParams.get('hold')) : 0
  setTimeout(() => {
    active -= 1
    response.end(JSON.stringify({ key, attempt, duplicate }))
  }, Math.min(Math.max(delay || 0, 0), 15000))
}).listen(8787, '0.0.0.0')
