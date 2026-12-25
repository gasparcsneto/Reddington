const byId = (id) => document.getElementById(id)

function formatTime(ms) {
  if (!ms) return 'never'
  try {
    return new Date(ms).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC')
  } catch {
    return String(ms)
  }
}

export function notificationsFeed({ request, scoped, message }) {
  const state = { items: [], unread: 0 }

  function renderBadge() {
    const badge = byId('notifications-badge')
    if (!badge) return
    badge.hidden = state.unread <= 0
    badge.textContent = String(state.unread)
  }

  function render() {
    const list = byId('notifications-feed-list')
    if (!list) return
    list.replaceChildren()
    if (!state.items.length) {
      const empty = document.createElement('p')
      empty.textContent = 'No notifications yet. Run a notify node to populate the feed.'
      list.append(empty)
      return
    }
    for (const item of state.items) {
      const row = document.createElement('article')
      row.className = 'notification-card'
      row.dataset.severity = item.severity
      row.dataset.unread = item.read_at ? 'false' : 'true'
      const title = document.createElement('strong')
      title.textContent = item.title
      const meta = document.createElement('span')
      meta.className = 'notification-meta'
      meta.textContent = `${item.channel} · ${item.severity} · ${item.status} · ${item.delivery_mode} · ${formatTime(item.created_at)}`
      const body = document.createElement('p')
      body.textContent = item.message
      const preview = document.createElement('pre')
      preview.textContent = JSON.stringify(item.payload ?? {}, null, 2)
      const actions = document.createElement('div')
      actions.className = 'chat-actions'
      const mark = document.createElement('button')
      mark.type = 'button'
      mark.textContent = item.read_at ? 'Read' : 'Mark Read'
      mark.disabled = Boolean(item.read_at)
      mark.onclick = () => runUi(async () => {
        await request(`/api/notifications/${encodeURIComponent(item.id)}/read`, {})
        await refresh()
      })
      actions.append(mark)
      row.append(title, meta, body, preview, actions)
      list.append(row)
    }
  }

  async function refresh() {
    const result = await request(scoped('/api/notifications?limit=40'), undefined, 'GET')
    state.items = result.notifications ?? []
    state.unread = result.unread_count ?? 0
    renderBadge()
    render()
    return result
  }

  async function open() {
    const panel = byId('notifications-drawer')
    if (panel) panel.hidden = false
    await refresh()
  }

  function close() {
    const panel = byId('notifications-drawer')
    if (panel) panel.hidden = true
  }

  async function markAll() {
    await request(scoped('/api/notifications/read-all'), {})
    await refresh()
    message?.('Marked notifications read.')
  }

  async function runUi(operation) {
    try {
      await operation()
    } catch (error) {
      message?.(error.message, true)
    }
  }

  function bind() {
    byId('notifications-open')?.addEventListener('click', () => runUi(() => open()))
    byId('notifications-close')?.addEventListener('click', () => close())
    byId('notifications-refresh')?.addEventListener('click', () => runUi(() => refresh()))
    byId('notifications-read-all')?.addEventListener('click', () => runUi(() => markAll()))
  }

  bind()
  refresh().catch(() => {})

  return { open, close, refresh, state: () => state }
}
