const byId = id => document.getElementById(id)

export function historyOperations({ request, scoped, getRole, getFilters, applyFilters, refreshHistory, message }) {
  const preset = byId('history-preset')
  const name = byId('history-preset-name')
  const actionList = byId('history-action-list')
  const advance = byId('history-action-advance')
  const deleteSelected = byId('history-delete-selected')
  const selected = new Set()
  let workspace, current, presets = [], actions = []
  let busy = false

  function operateOwner() { return ['owner', 'operator'].includes(getRole()) }
  function operateEditor() { return operateOwner() || getRole() === 'editor' }
  function sameWorkspace(where) { return scoped('/') === where }

  function updateScope() {
    const place = scoped('/')
    if (workspace !== place) {
      workspace = place
      selected.clear()
      current = undefined
      presets = []
      actions = []
      name.value = ''
    }
    byId('history-operations').hidden = !operateEditor()
    byId('history-owner-operations').hidden = !operateOwner()
  }

  function makeOption(id, label) {
    const option = document.createElement('option')
    option.value = id
    option.textContent = label
    return option
  }

  function render() {
    const choice = preset.value
    preset.replaceChildren(makeOption('', 'New filter'), ...presets.map(item => makeOption(item.id, item.name)))
    preset.value = presets.some(item => item.id === choice) ? choice : ''
    byId('history-preset-apply').disabled = !preset.value || busy
    byId('history-preset-remove').disabled = !preset.value || busy
    const selection = current?.id === undefined ? '' : String(current.id)
    actionList.replaceChildren(makeOption('', 'Choose an action'), ...actions.map(action => {
      const label = action.kind === 'remove' ? 'Remove from history' : 'Replay failures'
      return makeOption(String(action.id), `#${action.id} · ${label} · ${action.done + action.refused}/${action.total}`)
    }))
    if (actions.some(action => String(action.id) === selection)) actionList.value = selection
    const notice = byId('history-action-progress')
    notice.textContent = current
      ? `${current.total} selected · ${current.pending} remaining · ${current.done} completed · ${current.refused} unavailable.`
      : ''
    const issues = byId('history-action-issues')
    issues.replaceChildren(...(current?.issues ?? []).map(issue => {
      const row = document.createElement('li')
      row.textContent = `#${issue.run_id} · ${issue.reason}`
      return row
    }))
    deleteSelected.disabled = !selected.size || busy
    byId('history-delete-matching').disabled = busy
    byId('history-replay-matching').disabled = busy
    advance.hidden = !current?.pending
    advance.disabled = busy
    advance.textContent = current?.started ? 'Continue action' : 'Confirm action'
  }

  async function refresh() {
    updateScope()
    if (!operateEditor()) return
    const where = workspace
    const stored = await request(scoped('/api/run-history/presets'), undefined, 'GET')
    if (!sameWorkspace(where)) return
    presets = stored
    if (operateOwner()) {
      const available = await request(scoped('/api/run-history/actions'), undefined, 'GET')
      if (!sameWorkspace(where)) return
      actions = available
    }
    render()
  }

  async function run(operation) {
    if (busy) return
    updateScope()
    const where = workspace
    busy = true
    render()
    try {
      await operation(where)
    } catch (error) {
      if (sameWorkspace(where)) message?.(error.message, true)
    } finally {
      busy = false
      if (sameWorkspace(where)) render()
    }
  }

  function pick(item) {
    updateScope()
    if (!operateOwner()) return []
    const label = document.createElement('label')
    label.className = 'checkbox-row'
    const checkbox = document.createElement('input')
    checkbox.type = 'checkbox'
    checkbox.checked = selected.has(item.run_id)
    const where = workspace
    checkbox.addEventListener('change', event => {
      if (!sameWorkspace(where)) return
      if (event.target.checked) selected.add(item.run_id)
      else selected.delete(item.run_id)
      render()
    })
    label.append(checkbox, ` Select run #${item.run_id} for removal`)
    return [label]
  }

  function prepare(kind, useSelection) {
    return run(async where => {
      const request_key = crypto.randomUUID()
      const selection = useSelection ? { run_ids: [...selected] } : { filters: getFilters() }
      const created = await request(scoped('/api/run-history/actions'), { request_key, kind, ...selection })
      if (!sameWorkspace(where)) return
      current = created
      actions = [current, ...actions.filter(item => item.id !== current.id)]
    })
  }

  async function resume(where) {
    if (!current?.pending || !operateOwner()) return
    if (!current.started) {
      const verb = current.kind === 'remove'
        ? 'Remove the selected run data and annotations from history? Operational receipts stay available.'
        : 'Replay the matching failures that satisfy the local replay policy?'
      if (!window.confirm(verb)) return
    }
    const path = scoped(`/api/run-history/actions/${current.id}`)
    // Each request advances a bounded batch in one transaction. An unchanged
    // pending count indicates backpressure and needs another explicit attempt.
    while (current.pending && sameWorkspace(where)) {
      const prior = current.pending
      const updated = await request(path, {})
      if (!sameWorkspace(where)) return
      current = updated
      actions = actions.map(item => item.id === current.id ? current : item)
      render()
      if (updated.pending === prior) {
        message?.('The execution queue is full. Continue when it has room.')
        break
      }
    }
    selected.clear()
    await refreshHistory()
  }

  preset.onchange = () => {
    name.value = presets.find(item => item.id === preset.value)?.name ?? ''
    render()
  }
  byId('history-preset-apply').onclick = () => run(async () => {
    const stored = presets.find(item => item.id === preset.value)
    if (stored) await applyFilters(stored.filters)
  })
  byId('history-preset-form').onsubmit = event => {
    event.preventDefault()
    run(async where => {
      const stored = presets.find(item => item.id === preset.value)
      const id = stored?.id ?? crypto.randomUUID()
      const saved = await request(scoped(`/api/run-history/presets/${id}`), {
        name: name.value, filters: getFilters(), expected_generation: stored?.generation ?? null,
      }, 'PUT')
      if (!sameWorkspace(where)) return
      presets = [...presets.filter(item => item.id !== id), saved]
        .sort((left, right) => left.name.localeCompare(right.name))
      render()
      preset.value = id
      preset.onchange()
    })
  }
  byId('history-preset-remove').onclick = () => run(async where => {
    const stored = presets.find(item => item.id === preset.value)
    if (!stored) return
    await request(scoped(`/api/run-history/presets/${stored.id}`), {
      expected_generation: stored.generation,
    }, 'DELETE')
    if (!sameWorkspace(where)) return
    presets = presets.filter(item => item.id !== stored.id)
    preset.value = ''
    name.value = ''
  })
  deleteSelected.onclick = () => prepare('remove', true)
  byId('history-delete-matching').onclick = () => prepare('remove', false)
  byId('history-replay-matching').onclick = () => prepare('replay', false)
  actionList.onchange = () => {
    const id = actionList.value
    run(async where => {
      if (!id) {
        current = undefined
        return
      }
      const result = await request(scoped(`/api/run-history/actions/${id}`), undefined, 'GET')
      if (sameWorkspace(where)) current = result
    })
  }
  advance.onclick = () => run(resume)

  return { refresh, pick }
}
