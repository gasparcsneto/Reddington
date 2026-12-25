function formatTime(value) {
  if (!value) return ''
  try {
    return new Date(value).toLocaleString()
  } catch {
    return String(value)
  }
}

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `history-badge history-badge-${kind}`
  span.textContent = text
  return span
}

export function workflowHistory({ request, getWorkflowId, onRestored }) {
  const drawer = document.getElementById('version-history')
  const list = document.getElementById('version-history-list')
  const diff = document.getElementById('version-history-diff')
  const status = document.getElementById('version-history-status')
  const compare = document.getElementById('version-history-compare')
  const state = { versions: [], selected: null, diff: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function renderDiff(payload) {
    if (!diff) return
    diff.replaceChildren()
    if (!payload) {
      const empty = document.createElement('p')
      empty.textContent = 'Select a revision to inspect the structured diff against current or another version.'
      diff.append(empty)
      return
    }
    const summary = document.createElement('p')
    summary.className = 'history-diff-summary'
    summary.textContent = `v${payload.from_version} → ${payload.compare_to}`
    diff.append(summary)
    const groups = [
      ['Added nodes', payload.added_nodes, 'added'],
      ['Removed nodes', payload.removed_nodes, 'removed'],
      ['Modified nodes', payload.modified_nodes, 'modified'],
      ['Added edges', payload.added_edges, 'added'],
      ['Removed edges', payload.removed_edges, 'removed'],
      ['Added notes', payload.added_annotations, 'added'],
      ['Removed notes', payload.removed_annotations, 'removed'],
      ['Modified notes', payload.modified_annotations, 'modified'],
      ['Added groups', payload.added_groups, 'added'],
      ['Removed groups', payload.removed_groups, 'removed'],
      ['Modified groups', payload.modified_groups, 'modified'],
    ]
    for (const [title, items, kind] of groups) {
      const heading = document.createElement('h3')
      heading.textContent = `${title} · ${items?.length ?? 0}`
      diff.append(heading)
      const row = document.createElement('div')
      row.className = 'history-diff-badges'
      if (!items?.length) {
        row.append(badge('none', 'empty'))
      } else {
        for (const item of items) {
          const label = item.id
            ? `${item.id}${item.kind_changed ? ` · ${item.from_kind}→${item.to_kind}` : ''}${item.config_changed ? ' · config' : ''}`
            : `${item.from ?? '?'} → ${item.to ?? '?'}`
          row.append(badge(label, kind))
        }
      }
      diff.append(row)
    }
  }

  function renderList() {
    if (!list) return
    list.replaceChildren()
    if (!state.versions.length) {
      const empty = document.createElement('li')
      empty.textContent = 'Save a workflow to record the first immutable revision.'
      list.append(empty)
      return
    }
    for (const version of state.versions) {
      const item = document.createElement('li')
      item.className = 'history-version'
      item.dataset.version = String(version.version)
      if (state.selected === version.version) item.classList.add('is-selected')
      const title = document.createElement('strong')
      title.textContent = `v${version.version}`
      const meta = document.createElement('span')
      meta.textContent = `${version.note ?? 'Saved revision'} · ${version.node_count} nodes · ${version.edge_count} edges · ${formatTime(version.created_at)}`
      const actions = document.createElement('div')
      actions.className = 'history-actions'
      const inspect = document.createElement('button')
      inspect.type = 'button'
      inspect.textContent = 'Diff'
      inspect.onclick = () => showDiff(version.version)
      const restore = document.createElement('button')
      restore.type = 'button'
      restore.className = 'primary'
      restore.textContent = 'Restore'
      restore.onclick = () => restoreVersion(version.version)
      actions.append(inspect, restore)
      item.append(title, meta, actions)
      item.onclick = () => showDiff(version.version)
      list.append(item)
    }
  }

  async function refresh() {
    const workflowId = getWorkflowId()
    if (!workflowId) {
      state.versions = []
      renderList()
      renderDiff(null)
      setStatus('Open or save a workflow to inspect version history.')
      return []
    }
    state.versions = await request(`/api/workflows/${encodeURIComponent(workflowId)}/versions`, undefined, 'GET')
    if (compare) {
      const current = compare.value || 'current'
      compare.replaceChildren()
      compare.add(new Option('Current workflow', 'current'))
      for (const version of state.versions) {
        compare.add(new Option(`v${version.version}`, String(version.version)))
      }
      compare.value = [...compare.options].some(option => option.value === current) ? current : 'current'
    }
    renderList()
    setStatus(`${state.versions.length} immutable revision${state.versions.length === 1 ? '' : 's'}.`)
    return state.versions
  }

  async function showDiff(version) {
    const workflowId = getWorkflowId()
    if (!workflowId) return
    state.selected = version
    renderList()
    const compareTo = compare?.value || 'current'
    state.diff = await request(
      `/api/workflows/${encodeURIComponent(workflowId)}/versions/${version}/diff?compare_to=${encodeURIComponent(compareTo)}`,
      undefined,
      'GET',
    )
    renderDiff(state.diff)
    setStatus(`Diff v${version} against ${compareTo}.`)
  }

  async function restoreVersion(version) {
    const workflowId = getWorkflowId()
    if (!workflowId) return
    const restored = await request(
      `/api/workflows/${encodeURIComponent(workflowId)}/versions/${version}/restore`,
      {},
      'POST',
    )
    await onRestored?.(restored)
    await refresh()
    await showDiff(restored.version.version)
    setStatus(`Restored from v${version}. Live canvas is now revision ${restored.revision.revision}.`)
    return restored
  }

  async function open() {
    if (drawer) drawer.hidden = false
    await refresh()
    if (state.versions[0]) await showDiff(state.versions[0].version)
  }

  function close() {
    if (drawer) drawer.hidden = true
  }

  document.getElementById('version-history-close')?.addEventListener('click', close)
  document.getElementById('version-history-refresh')?.addEventListener('click', () => refresh().catch(error => setStatus(error.message, true)))
  compare?.addEventListener('change', () => {
    if (state.selected) showDiff(state.selected).catch(error => setStatus(error.message, true))
  })

  return { open, close, refresh, restoreVersion, showDiff }
}
