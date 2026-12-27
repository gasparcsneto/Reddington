const byId = (id) => document.getElementById(id)

function formatTime(ms) {
  if (!ms) return 'never'
  try {
    return new Date(ms).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC')
  } catch {
    return String(ms)
  }
}

function sourceLabel(source) {
  return String(source ?? 'manual').toUpperCase()
}

export function dlqStudio({
  request,
  scoped,
  message,
  getWorkflows,
  getWorkflow,
  saveWorkflow,
  openWorkflow,
  inspectFailedNode,
  markDirty,
}) {
  const drawer = byId('dlq-drawer')
  const list = byId('dlq-list')
  const badge = byId('dlq-badge')
  const status = byId('dlq-status')
  const state = { entries: [], open: 0, selected: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function renderBadge() {
    if (!badge) return
    badge.hidden = state.open <= 0
    badge.textContent = String(state.open)
  }

  function fillErrorWorkflowSelect() {
    const select = byId('error-workflow-id')
    if (!select) return
    const current = getWorkflow?.()?.error_workflow_id ?? ''
    const workflows = getWorkflows?.() ?? []
    select.replaceChildren()
    const none = document.createElement('option')
    none.value = ''
    none.textContent = 'None'
    select.append(none)
    for (const workflow of workflows) {
      if (workflow.id === getWorkflow?.()?.id) continue
      const option = document.createElement('option')
      option.value = workflow.id
      option.textContent = `${workflow.name} (${workflow.id})`
      select.append(option)
    }
    select.value = current
  }

  function storeErrorWorkflow() {
    const workflow = getWorkflow?.()
    const select = byId('error-workflow-id')
    if (!workflow || !select) return
    const value = select.value.trim()
    // Only a change is an edit: a save or a run of an untouched workflow makes no new revision.
    if (value === (workflow.error_workflow_id ?? '')) return
    if (value) workflow.error_workflow_id = value
    else delete workflow.error_workflow_id
    markDirty?.()
  }

  async function refresh() {
    const payload = await request(scoped('/api/dlq?limit=100'), undefined, 'GET')
    state.entries = payload.entries ?? []
    state.open = payload.open ?? state.entries.filter(item => item.status === 'open').length
    renderBadge()
    render()
    fillErrorWorkflowSelect()
    return payload
  }

  function render() {
    if (!list) return
    list.replaceChildren()
    const openEntries = state.entries.filter(item => item.status === 'open')
    if (!openEntries.length) {
      const empty = document.createElement('p')
      empty.textContent = 'No open dead-letter runs. Failed workflows appear here for inspect, replay, or dismiss.'
      list.append(empty)
      return
    }
    for (const entry of openEntries) {
      const row = document.createElement('article')
      row.className = 'dlq-card'
      row.dataset.id = entry.id
      const title = document.createElement('strong')
      title.textContent = entry.workflow_name
      const meta = document.createElement('span')
      meta.className = 'dlq-meta'
      meta.textContent = `${sourceLabel(entry.source)} · ${formatTime(entry.created_at)}`
      const node = document.createElement('span')
      node.className = 'dlq-node-badge'
      node.textContent = entry.failed_node_id ? `${entry.failed_node_id} · ${entry.failed_node_kind ?? 'node'}` : 'run failed'
      const error = document.createElement('p')
      error.textContent = entry.error_message
      const actions = document.createElement('div')
      actions.className = 'chat-actions'
      const inspect = document.createElement('button')
      inspect.type = 'button'
      inspect.textContent = 'Inspect in Canvas'
      inspect.onclick = () => inspectEntry(entry)
      const replay = document.createElement('button')
      replay.type = 'button'
      replay.textContent = 'Replay'
      replay.onclick = () => replayEntry(entry, false)
      const retry = document.createElement('button')
      retry.type = 'button'
      retry.textContent = 'Retry from Failed Node'
      retry.onclick = () => replayEntry(entry, true)
      const dismiss = document.createElement('button')
      dismiss.type = 'button'
      dismiss.textContent = 'Dismiss'
      dismiss.onclick = () => dismissEntry(entry)
      actions.append(inspect, replay, retry, dismiss)
      const editor = document.createElement('textarea')
      editor.className = 'dlq-input-editor'
      editor.rows = 3
      editor.spellcheck = false
      editor.value = JSON.stringify(entry.input_payload ?? {}, null, 2)
      editor.setAttribute('aria-label', `Replay input for ${entry.workflow_name}`)
      row.append(title, meta, node, error, editor, actions)
      list.append(row)
    }
  }

  async function inspectEntry(entry) {
    close()
    await openWorkflow?.(entry.workflow_id)
    inspectFailedNode?.(entry.failed_node_id)
  }

  async function replayEntry(entry, fromFailedNode) {
    const row = list?.querySelector(`[data-id="${entry.id}"]`)
    const editor = row?.querySelector('.dlq-input-editor')
    let overrideInput
    try {
      overrideInput = JSON.parse(editor?.value || '{}')
    } catch {
      setStatus('Replay input must be valid JSON.', true)
      return
    }
    setStatus(fromFailedNode ? 'Retrying from the failed node…' : 'Replaying failed run…')
    try {
      const result = await request(`/api/dlq/${encodeURIComponent(entry.id)}/replay`, {
        override_input: overrideInput,
        from_failed_node: fromFailedNode,
      })
      if (result.ok) {
        setStatus(`Replay succeeded as run ${result.run_id}.`)
        message?.(`DLQ replay succeeded for ${entry.workflow_name}.`)
      } else if (!['dead_letter', 'cancelled', 'failed'].includes(result.state)) {
        // Longer than this request waited: not a failure. The entry is settled when the run ends.
        setStatus(`Run ${result.run_id} is still running; this entry is settled when it ends.`)
      } else {
        setStatus(result.error || 'Replay failed again.', true)
        message?.(result.error || 'Replay failed again.', true)
      }
      await refresh()
    } catch (error) {
      setStatus(error.message, true)
      message?.(error.message, true)
    }
  }

  async function dismissEntry(entry) {
    await request(`/api/dlq/${encodeURIComponent(entry.id)}/dismiss`, {})
    await refresh()
    setStatus(`Dismissed ${entry.workflow_name}.`)
  }

  function open() {
    if (drawer) drawer.hidden = false
    refresh().catch(error => setStatus(error.message, true))
  }

  function close() {
    if (drawer) drawer.hidden = true
  }

  byId('dlq-open')?.addEventListener('click', open)
  byId('dlq-close')?.addEventListener('click', close)
  byId('dlq-refresh')?.addEventListener('click', () => refresh().catch(error => setStatus(error.message, true)))
  byId('error-workflow-id')?.addEventListener('change', storeErrorWorkflow)
  byId('preflight-error-workflow')?.addEventListener('change', () => {
    const preflight = byId('preflight-error-workflow')
    const settings = byId('error-workflow-id')
    if (preflight && settings) settings.value = preflight.value
    storeErrorWorkflow()
  })

  return { open, close, refresh, fillErrorWorkflowSelect, storeErrorWorkflow }
}
