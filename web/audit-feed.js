const ENTITY_TYPES = [
  'workflow',
  'credential',
  'trigger',
  'dlq',
  'variable',
  'budget',
  'published_api',
  'workspace',
  'test_suite',
  'arena',
]

function formatTime(value) {
  if (!value) return ''
  try {
    return new Date(Number(value)).toLocaleString()
  } catch {
    return String(value)
  }
}

export function auditFeed({ request, scoped = path => path }) {
  const state = { entityType: '', query: '', events: [], members: [] }

  function download(filename, content, type) {
    const blob = new Blob([content], { type })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = filename
    link.click()
    URL.revokeObjectURL(url)
  }

  async function fetchEvents(format = 'json') {
    const params = new URLSearchParams()
    if (state.entityType) params.set('entity_type', state.entityType)
    if (state.query) params.set('q', state.query)
    params.set('limit', '100')
    params.set('format', format)
    const path = scoped(`/api/audit?${params.toString()}`)
    // `request` carries the session when sign-in is on; the CSV is returned as text.
    if (format === 'csv') return request(path, undefined, 'GET', undefined, text => text)
    return request(path, undefined, 'GET')
  }

  function render(host) {
    if (!host) return
    host.replaceChildren()
    const toolbar = document.createElement('div')
    toolbar.className = 'audit-toolbar'
    const search = document.createElement('input')
    search.type = 'search'
    search.placeholder = 'Search audit events'
    search.value = state.query
    search.setAttribute('aria-label', 'Search audit events')
    search.addEventListener('input', () => {
      state.query = search.value.trim()
      refresh(host)
    })
    const pills = document.createElement('div')
    pills.className = 'audit-pills'
    const all = document.createElement('button')
    all.type = 'button'
    all.textContent = 'All'
    all.setAttribute('aria-pressed', String(!state.entityType))
    all.addEventListener('click', () => {
      state.entityType = ''
      refresh(host)
    })
    pills.append(all)
    for (const entity of ENTITY_TYPES) {
      const pill = document.createElement('button')
      pill.type = 'button'
      pill.textContent = entity.replaceAll('_', ' ')
      pill.setAttribute('aria-pressed', String(state.entityType === entity))
      pill.addEventListener('click', () => {
        state.entityType = entity
        refresh(host)
      })
      pills.append(pill)
    }
    const exports = document.createElement('div')
    exports.className = 'audit-exports'
    const jsonButton = document.createElement('button')
    jsonButton.type = 'button'
    jsonButton.textContent = 'Export JSON'
    jsonButton.addEventListener('click', async () => {
      const payload = await fetchEvents('json')
      download('audit.json', JSON.stringify(payload, null, 2), 'application/json')
    })
    const csvButton = document.createElement('button')
    csvButton.type = 'button'
    csvButton.textContent = 'Export CSV'
    csvButton.addEventListener('click', async () => {
      download('audit.csv', await fetchEvents('csv'), 'text/csv')
    })
    exports.append(jsonButton, csvButton)
    toolbar.append(search, pills, exports)
    host.append(toolbar)
    if (state.members.length) {
      const members = document.createElement('p')
      members.className = 'audit-summary audit-members'
      members.textContent = `Members: ${state.members.map(member => `${member.id} (${member.role}${member.signed_in ? ', signed in' : ''})`).join(' · ')}`
      host.append(members)
    }
    if (!state.events.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No audit events yet.'
      host.append(empty)
      return
    }
    const list = document.createElement('ol')
    list.className = 'audit-list'
    list.setAttribute('aria-label', 'Workspace audit events')
    for (const event of state.events) {
      const row = document.createElement('li')
      row.className = 'audit-row'
      const badge = document.createElement('span')
      badge.className = `explorer-badge explorer-badge-${event.entity_type === 'credential' ? 'workflow' : 'skill'}`
      badge.textContent = event.entity_type
      const action = document.createElement('strong')
      action.textContent = event.action
      const name = document.createElement('span')
      name.textContent = event.entity_name
      const summary = document.createElement('span')
      summary.className = 'audit-summary'
      summary.textContent = event.summary
      const time = document.createElement('time')
      time.dateTime = String(event.created_at)
      time.textContent = formatTime(event.created_at)
      const actor = document.createElement('span')
      actor.className = 'audit-summary audit-actor'
      actor.textContent = `by ${event.actor ?? 'system'}${event.actor_role && event.actor_role !== event.actor ? ` (${event.actor_role})` : ''}`
      row.append(badge, action, name, summary, actor, time)
      list.append(row)
    }
    host.append(list)
  }

  async function refresh(host) {
    try {
      const payload = await fetchEvents('json')
      state.events = payload.events ?? []
      // Only the owner can list members; with sign-in off the list is empty.
      state.members = (await request('/api/access/members', undefined, 'GET').catch(() => null))?.members ?? []
      render(host)
    } catch (error) {
      if (!host) return
      host.replaceChildren()
      const message = document.createElement('p')
      message.className = 'explorer-empty'
      message.textContent = error.message
      host.append(message)
    }
  }

  return { refresh, render }
}
