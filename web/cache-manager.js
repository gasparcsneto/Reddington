const byId = (id) => document.getElementById(id)

function ttlText(entry) {
  if (entry.ttl_seconds === 0 || entry.ttl_remaining_s == null) return 'no expiry'
  if (entry.ttl_remaining_s >= 3600) return `${Math.round(entry.ttl_remaining_s / 3600)}h left`
  if (entry.ttl_remaining_s >= 60) return `${Math.round(entry.ttl_remaining_s / 60)}m left`
  return `${entry.ttl_remaining_s}s left`
}

export function cacheManager({ request, scoped, message }) {
  const state = { entries: [], total_entries: 0, total_hits: 0, namespace: '', query: '' }

  function renderList(host) {
    if (!host) return
    host.replaceChildren()
    const summary = document.createElement('p')
    summary.className = 'explorer-empty'
    summary.id = 'cache-manager-summary'
    summary.textContent = `${state.total_entries} entries · ${state.total_hits} hits`
    host.append(summary)
    if (!state.entries.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No cached entries in this workspace.'
      host.append(empty)
      return
    }
    for (const entry of state.entries) {
      const card = document.createElement('article')
      card.className = 'cache-entry-card explorer-item'
      card.dataset.kind = 'cache'
      card.dataset.cacheId = entry.id
      const title = document.createElement('strong')
      title.textContent = entry.cache_key
      const meta = document.createElement('p')
      meta.className = 'notification-meta'
      meta.textContent = `${entry.namespace} · ${ttlText(entry)}`
      const preview = document.createElement('pre')
      preview.textContent = entry.value_preview || ''
      const badges = document.createElement('div')
      badges.className = 'file-chips'
      const hits = document.createElement('span')
      hits.className = 'file-chip cache-hit-badge'
      hits.textContent = `${entry.hit_count} hits`
      badges.append(hits)
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Delete'
      remove.addEventListener('click', async (event) => {
        event.stopPropagation()
        await request(`/api/cache/${encodeURIComponent(entry.id)}`, undefined, 'DELETE')
        message('Cache entry deleted.')
        await refresh()
        renderList(host)
        renderDrawer()
      })
      card.append(title, meta, badges, preview, remove)
      host.append(card)
    }
  }

  function renderDrawer() {
    const list = byId('cache-manager-list')
    const summary = byId('cache-drawer-summary')
    if (summary) summary.textContent = `${state.total_entries} entries · ${state.total_hits} hits`
    renderList(list)
  }

  async function refresh() {
    const params = new URLSearchParams()
    if (state.namespace) params.set('namespace', state.namespace)
    if (state.query) params.set('q', state.query)
    const suffix = params.toString() ? `?${params}` : ''
    const payload = await request(scoped(`/api/cache${suffix}`), undefined, 'GET')
    state.entries = payload.entries ?? []
    state.total_entries = payload.total_entries ?? state.entries.length
    state.total_hits = payload.total_hits ?? 0
    return payload
  }

  async function open() {
    const drawer = byId('cache-manager-drawer')
    if (drawer) drawer.hidden = false
    await refresh()
    renderDrawer()
  }

  function close() {
    const drawer = byId('cache-manager-drawer')
    if (drawer) drawer.hidden = true
  }

  async function clearWorkspace() {
    await request(scoped('/api/cache/clear'), {
      namespace: state.namespace || undefined,
    })
    message('Workspace cache cleared.')
    await refresh()
    renderDrawer()
  }

  function bind() {
    byId('cache-manager-open')?.addEventListener('click', () => open().catch(error => message(error.message, true)))
    byId('cache-manager-close')?.addEventListener('click', close)
    byId('cache-clear-workspace')?.addEventListener('click', () => clearWorkspace().catch(error => message(error.message, true)))
    byId('cache-manager-search')?.addEventListener('change', async (event) => {
      state.query = event.target.value.trim()
      await refresh()
      renderDrawer()
    })
    byId('cache-manager-namespace')?.addEventListener('change', async (event) => {
      state.namespace = event.target.value.trim()
      await refresh()
      renderDrawer()
    })
  }

  bind()

  return {
    refresh,
    open,
    close,
    renderExplorer: renderList,
    clearWorkspace,
  }
}
