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

export function auditFeed({ request, scoped = path => path, isActive = () => true }) {
  let generation = 0
  const state = { entityType: '', query: '', events: [], members: [], actor: '', note: '' }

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

  // Owners change roles, remove members and reload the sign-in file here. New
  // members are created on the server's machine, so no token ever crosses HTTP.
  function memberAdmin(host) {
    const panel = document.createElement('details')
    panel.className = 'audit-member-admin'
    panel.open = Boolean(state.note)
    const title = document.createElement('summary')
    title.textContent = 'Manage members'
    const act = async (work, done) => {
      try {
        await work()
        if (done !== undefined) state.note = done
      } catch (error) {
        state.note = error.message
      }
      await refresh(host)
    }
    const rows = state.members.map(member => {
      const row = document.createElement('div')
      row.className = 'audit-member-row'
      const name = document.createElement('span')
      name.textContent = member.id === state.actor ? `${member.id} (you)` : member.id
      // An API key is listed with the people: it has a role, and removing it ends its access at once.
      if (member.api_key) {
        const ends = Number.isInteger(member.api_key.expires_ms) ? new Date(member.api_key.expires_ms).toLocaleDateString() : ''
        name.textContent = `${member.id} · API key${member.api_key.expired ? ` · expired ${ends}` : ends ? ` · until ${ends}` : ' · no end date'}`
        name.dataset.apiKey = member.api_key.expired ? 'expired' : 'active'
      }
      const fixed = member.id === state.actor || member.role === 'profile'
      const role = document.createElement('select')
      role.setAttribute('aria-label', `Role of ${member.id}`)
      for (const option of member.role === 'profile' ? ['profile'] : member.api_key ? ['editor', 'viewer'] : ['owner', 'editor', 'viewer']) {
        role.append(new Option(option, option, false, option === member.role))
      }
      role.disabled = fixed
      role.addEventListener('change', () => act(
        () => request(`/api/access/members/${encodeURIComponent(member.id)}`, { role: role.value }, 'PATCH'),
        member.api_key ? `${member.id} is now ${role.value}.` : `${member.id} is now ${role.value}. They must sign in again.`,
      ))
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove'
      remove.disabled = fixed
      remove.addEventListener('click', () => {
        if (remove.dataset.armed !== 'true') {
          remove.dataset.armed = 'true'
          remove.textContent = 'Confirm remove'
          return
        }
        act(() => request(`/api/access/members/${encodeURIComponent(member.id)}`, undefined, 'DELETE'), member.api_key ? `${member.id} was removed; the key no longer works.` : `${member.id} was removed and signed out.`)
      })
      row.append(name, role, remove)
      return row
    })
    const reload = document.createElement('button')
    reload.type = 'button'
    reload.textContent = 'Reload members'
    reload.addEventListener('click', () => act(async () => {
      const { changes } = await request('/api/access/members/reload', {})
      const parts = ['added', 'removed', 'changed'].filter(key => changes[key].length).map(key => `${key}: ${changes[key].join(', ')}`)
      state.note = parts.length ? `Reloaded — ${parts.join('; ')}.` : 'Reloaded — nothing changed.'
    }))
    const hint = document.createElement('p')
    hint.className = 'audit-summary'
    hint.textContent = 'To add a member, run `reddington auth-entry <id> <owner|editor|viewer> --write` on the server, hand them the token it prints, then press Reload members. For a program, `reddington api-key <name> <editor|viewer> [--days N] --write` makes an API key the same way.'
    const note = document.createElement('p')
    note.className = 'audit-summary audit-member-note'
    note.setAttribute('role', 'status')
    note.textContent = state.note
    panel.append(title, ...rows, reload, hint, note)
    return panel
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
      members.textContent = `Members: ${state.members.map(member => `${member.id} (${member.role}${member.api_key ? ' key' : ''}${member.signed_in ? member.api_key ? ', in use' : ', signed in' : ''})`).join(' · ')}`
      host.append(members, memberAdmin(host))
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
    const current = ++generation
    // The explorer reuses its list for every tab. Never paint a stale response
    // over another tab, or let an older search replace a newer one.
    const canPaint = () => host && current === generation && isActive(host)
    try {
      const payload = await fetchEvents('json')
      const members = (await request('/api/access/members', undefined, 'GET').catch(() => null))?.members ?? []
      const actor = members.length && !state.actor
        ? (await request('/api/access', undefined, 'GET').catch(() => null))?.actor ?? ''
        : state.actor
      if (!canPaint()) return
      state.events = payload.events ?? []
      state.members = members
      state.actor = actor
      render(host)
    } catch (error) {
      if (!canPaint()) return
      host.replaceChildren()
      const message = document.createElement('p')
      message.className = 'explorer-empty'
      message.textContent = error.message
      host.append(message)
    }
  }

  return { refresh, render }
}
