const root = '/api/workflow-schedules'
const byId = id => document.getElementById(`schedule-${id}`)
const policies = { skip: 'Skip missed times', coalesce_latest: 'Run the latest within 24 hours' }
const outcomes = { scheduled: 'Scheduled', catch_up: 'Recovered', skipped: 'Skipped', revoked: 'Publication revoked' }

function timestamp(ms) {
  return new Date(ms).toISOString()
}

function utc(ms) {
  return timestamp(ms).replace('T', ' ').replace(/(?:\.000)?Z$/, ' UTC')
}

function path(key) {
  return `${root}/${encodeURIComponent(key)}`
}

function page(url, cursors) {
  const params = new URLSearchParams({ limit: '10' })
  if (cursors.at(-1) != null) params.set('after', cursors.at(-1))
  return `${url}?${params}`
}

function state(item) {
  if (item.publication_revoked) return 'Publication revoked'
  if (!item.enabled) return 'Paused'
  return item.next_ms == null ? 'Exhausted' : 'Enabled'
}

function pin(definition) {
  return `${definition.workflow_id} · Published revision ${definition.publication}`
}

function definition() {
  return {
    workflow_id: byId('workflow').value,
    publication: byId('publication').valueAsNumber,
    schedule: {
      anchor_ms: byId('start').valueAsNumber,
      interval_ms: byId('frequency').value === 'once' ? null : Math.round(byId('interval').valueAsNumber * 1000),
      grace_ms: Math.round(byId('grace').valueAsNumber * 1000),
      misfire: byId('misfire').value,
    },
  }
}

function syncInterval() {
  const once = byId('frequency').value === 'once'
  byId('interval-field').hidden = once
  byId('interval').disabled = once
}

export function workflowSchedules(request, currentPublication) {
  const panel = document.getElementById('workflow-schedules')
  const summary = panel.querySelector('summary')
  const form = byId('form')
  let current

  function renderControls(view) {
    const item = view.history?.schedule
    panel.querySelectorAll('button').forEach(button => { button.disabled = view.busy })
    byId('fields').disabled = view.busy
    const actionsLocked = view.form || view.review
    byId('detail').hidden = !item
    byId('form').hidden = !view.form
    byId('review').hidden = !view.review
    byId('prev').hidden = view.catalogCursors.length === 1
    byId('next').hidden = view.catalog?.next_after == null
    byId('history-prev').hidden = view.historyCursors.length === 1
    byId('history-next').hidden = view.history?.next_after == null
    byId('edit').hidden = !item || item.enabled || Boolean(actionsLocked)
    byId('enable').hidden = !item || item.enabled || item.publication_revoked || Boolean(actionsLocked)
    byId('pause').hidden = !item?.enabled || Boolean(actionsLocked)
    byId('revoke').hidden = !item || item.publication_revoked || Boolean(actionsLocked)
  }

  function renderCatalog(view) {
    const rows = view.catalog.items.map(item => {
      const row = document.createElement('li')
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = `${item.key} · ${state(item)}`
      button.dataset.key = item.key
      button.onclick = () => select(item.key)
      row.append(button)
      return row
    })
    byId('list').replaceChildren(...rows)
    markSelected(view)
  }

  function markSelected(view) {
    byId('list').querySelectorAll('button').forEach(button => {
      button.setAttribute('aria-current', String(button.dataset.key === view.history?.schedule.key))
    })
  }

  function renderHistory(view) {
    markSelected(view)
    const { schedule: item, decisions } = view.history
    const choice = item.definition.schedule
    byId('heading').textContent = item.key
    byId('meta').textContent = `${state(item)} · Schedule revision ${item.revision}`
    const data = [
      ['Workflow', item.definition.workflow_id], ['Published revision', item.definition.publication],
      ['Start (UTC)', utc(choice.anchor_ms)], ['Next occurrence', item.next_ms == null ? 'None' : utc(item.next_ms)],
      ['Frequency', choice.interval_ms == null ? 'Once' : `Every ${choice.interval_ms / 1000} seconds`],
      ['Late tolerance', `${choice.grace_ms / 1000} seconds`], ['Missed times', policies[choice.misfire]],
    ]
    byId('definition').replaceChildren(...data.map(([label, value]) => {
      const group = document.createElement('div')
      const term = document.createElement('dt')
      const text = document.createElement('dd')
      term.textContent = label
      text.textContent = value
      group.append(term, text)
      return group
    }))
    byId('decisions').replaceChildren(...decisions.map(record => {
      const row = document.createElement('li')
      const when = record.first_ms === record.through_ms ? utc(record.first_ms) : `${utc(record.first_ms)} to ${utc(record.through_ms)}`
      const run = record.run_id == null ? '' : ` · Run ${record.run_id}`
      row.textContent = `${outcomes[record.outcome]} · ${when} · Schedule revision ${record.revision}${run} · ${record.skipped} skipped of ${record.considered}`
      return row
    }))
    byId('no-decisions').hidden = decisions.length !== 0
  }

  function api(view, url, data) {
    return request(url, data, data === undefined ? 'GET' : 'POST', view.controller.signal)
  }

  async function loadCatalog(view, cursors = view.catalogCursors) {
    const catalog = await api(view, page(root, cursors))
    if (current !== view) return
    view.catalog = catalog
    view.catalogCursors = cursors
    renderCatalog(view)
  }

  async function loadHistory(view, key, cursors = view.historyCursors) {
    const history = await api(view, page(path(key), cursors))
    if (current !== view) return
    view.history = history
    view.historyCursors = cursors
    renderHistory(view)
  }

  function closeEditors(view) {
    view.form = null
    view.review = null
    form.reset()
    syncInterval()
  }

  async function perform(operation, focus) {
    const view = current
    if (!view || view.busy) return
    view.busy = true
    byId('status').textContent = 'Working…'
    renderControls(view)
    try {
      const status = await operation(view)
      if (current !== view) return
      byId('status').textContent = status ?? ''
    } catch (error) {
      if (current !== view) return
      byId('status').textContent = error.message
    } finally {
      if (current === view) {
        view.busy = false
        renderControls(view)
        if (focus && !byId(focus).closest('[hidden]')) byId(focus).focus()
      }
    }
  }

  function select(key) {
    return perform(async view => {
      closeEditors(view)
      await loadHistory(view, key, [null])
    }, 'heading')
  }

  function openForm(mode) {
    const view = current
    if (!view || view.busy) return
    closeEditors(view)
    const item = view.history?.schedule
    view.form = { mode, item }
    const editing = mode === 'replace'
    const chosen = currentPublication()
    byId('form-title').textContent = editing ? 'Edit paused schedule' : 'New workflow schedule'
    byId('save').textContent = editing ? 'Save schedule' : 'Create paused schedule'
    byId('key-field').hidden = editing
    byId('key').disabled = editing
    byId('key').value = editing ? item.key : ''
    byId('workflow').value = editing ? item.definition.workflow_id : chosen.revision ? chosen.id : ''
    byId('publication').value = editing ? item.definition.publication : chosen.revision ?? ''
    if (editing) {
      const cadence = item.definition.schedule
      byId('start').value = timestamp(cadence.anchor_ms).slice(0, -1)
      if (cadence.interval_ms != null) {
        byId('frequency').value = 'interval'
        byId('interval').value = cadence.interval_ms / 1000
      }
      byId('grace').value = cadence.grace_ms / 1000
      byId('misfire').value = cadence.misfire
    }
    syncInterval()
    renderControls(view)
    byId(editing ? 'workflow' : 'key').focus()
  }

  function review(command) {
    const view = current
    if (!view || view.busy || !view.history) return
    const item = view.history.schedule
    const revoke = command === 'revoke'
    view.review = { command, item }
    byId('review-heading').textContent = revoke ? 'Revoke scheduled admission' : 'Activate schedule'
    const consequence = revoke
      ? 'All schedules pinned to this publication will lose eligibility. Existing runs and manual admission stay available. Revocation is permanent.'
      : `Schedule ${item.key} can admit runs for this publication when the local scheduler is enabled.`
    byId('review-summary').textContent = `${pin(item.definition)}. ${consequence}`
    byId('confirm').textContent = revoke ? 'Revoke scheduled admission' : 'Enable schedule'
    renderControls(view)
    byId('review-heading').focus()
  }

  async function revise(view, item, command, replacement) {
    try {
      if (command === 'revoke') {
        const { workflow_id, publication } = item.definition
        await api(view, `/api/workflows/${encodeURIComponent(workflow_id)}/revisions/${publication}/schedule-revocation`, {})
      } else {
        const change = replacement ? { command, definition: replacement } : { command }
        await api(view, `${path(item.key)}/commands`, { expected_revision: item.revision, change })
      }
    } catch (error) {
      if (current !== view || error.cause?.error !== 'conflict') throw error
      closeEditors(view)
      await loadHistory(view, item.key)
      await loadCatalog(view)
      return 'Schedule changed. Review its current settings before trying again.'
    }
    if (current !== view) return
    closeEditors(view)
    await loadHistory(view, item.key)
    await loadCatalog(view)
    return { replace: 'Schedule saved.', enable: 'Schedule enabled.', pause: 'Schedule paused.', revoke: 'Scheduled admission revoked.' }[command]
  }

  byId('new').onclick = () => openForm('create')
  byId('edit').onclick = () => openForm('replace')
  byId('frequency').onchange = syncInterval
  byId('cancel-form').onclick = () => {
    closeEditors(current)
    renderControls(current)
    byId(current.history ? 'heading' : 'new').focus()
  }
  form.onsubmit = event => {
    event.preventDefault()
    const draft = definition()
    return perform(async view => {
      if (view.form.mode === 'replace') return revise(view, view.form.item, 'replace', draft)
      const created = await api(view, root, { key: byId('key').value, definition: draft })
      if (current !== view) return
      closeEditors(view)
      await loadHistory(view, created.key, [null])
      await loadCatalog(view, [null])
      return 'Paused schedule created.'
    }, 'heading')
  }
  byId('enable').onclick = () => review('enable')
  byId('revoke').onclick = () => review('revoke')
  byId('cancel-review').onclick = () => {
    const trigger = current.review.command
    current.review = null
    renderControls(current)
    byId(trigger).focus()
  }
  byId('confirm').onclick = () => perform(view => revise(view, view.review.item, view.review.command), 'heading')
  byId('pause').onclick = () => perform(view => revise(view, view.history.schedule, 'pause'), 'heading')
  byId('refresh').onclick = () => perform(async view => {
    closeEditors(view)
    await loadCatalog(view, [null])
    if (view.history) await loadHistory(view, view.history.schedule.key, [null])
  }, 'refresh')
  byId('prev').onclick = () => perform(view => loadCatalog(view, view.catalogCursors.slice(0, -1)), 'refresh')
  byId('next').onclick = () => perform(view => loadCatalog(view, [...view.catalogCursors, view.catalog.next_after]), 'refresh')
  byId('history-prev').onclick = () => perform(view => loadHistory(view, view.history.schedule.key, view.historyCursors.slice(0, -1)), 'history-heading')
  byId('history-next').onclick = () => perform(view => loadHistory(view, view.history.schedule.key, [...view.historyCursors, view.history.next_after]), 'history-heading')
  byId('history-refresh').onclick = () => perform(view => loadHistory(view, view.history.schedule.key), 'history-heading')
  summary.onclick = () => {
    if (!panel.open && current && !current.catalog) void perform(view => loadCatalog(view))
  }

  function reset() {
    current?.controller.abort()
    current = undefined
    panel.hidden = true
    panel.open = false
    form.hidden = true
    form.reset()
    syncInterval()
    byId('detail').hidden = true
    byId('review').hidden = true
    for (const id of ['list', 'definition', 'decisions', 'heading', 'meta', 'status', 'review-summary']) {
      byId(id).replaceChildren()
    }
  }

  return {
    attach() {
      reset()
      current = { controller: new AbortController(), catalogCursors: [null], historyCursors: [null] }
      panel.hidden = false
      renderControls(current)
    },
    reset,
  }
}
