const byId = id => document.getElementById(`routine-${id}`)
const pageSize = 10
const histories = {
  decisions: 'after_decision_ms',
  occurrences: 'after_occurrence_ms',
  configurations: 'after_revision',
}
const policyLabels = { skip: 'Skip missed time', coalesce_latest: 'Record latest within 24 hours' }
const dispositionLabels = { scheduled: 'On time', catch_up: 'Recovered', skipped: 'Skipped' }
const configurationLabels = { create: 'Created', replace: 'Schedule edited', enable: 'Enabled', pause: 'Paused' }
const actionLabels = { replace: 'Schedule saved.', enable: 'Routine enabled.', pause: 'Routine paused.' }
const deliveryPolicies = { on_time: 'Scheduled occurrences', all_occurrences: 'Scheduled and recovered occurrences' }

function state(routine) {
  if (!routine.enabled) return 'Paused'
  return routine.next_ms == null ? 'Exhausted' : 'Enabled'
}

function firstHistoryPages() {
  return { decisions: [null], occurrences: [null], configurations: [null] }
}

function utcTime(ms) {
  const time = document.createElement('time')
  time.dateTime = new Date(ms).toISOString()
  time.textContent = time.dateTime.replace('T', ' ').replace(/(?:\.000)?Z$/, ' UTC')
  return time
}

function listPage(path, pages) {
  const parameters = new URLSearchParams({ limit: pageSize })
  if (pages.at(-1) != null) parameters.set('after', pages.at(-1))
  return `${path}?${parameters}`
}

function snapshotPage(path, pages) {
  const parameters = new URLSearchParams({ limit: pageSize })
  for (const [type, name] of Object.entries(histories)) {
    const value = pages[type].at(-1)
    if (value != null) parameters.set(name, value)
  }
  return `${path}?${parameters}`
}

function readDefinition() {
  const title = byId('title').value
  if (!title.trim() || new TextEncoder().encode(title).length > 160) {
    throw new Error('Enter a routine title of up to 160 UTF-8 bytes.')
  }
  const anchor = byId('start').valueAsNumber
  if (!Number.isFinite(anchor)) throw new Error('Enter a start date and time in UTC.')
  return {
    title,
    schedule: {
      anchor_ms: anchor,
      interval_ms: byId('frequency').value === 'once' ? null : Math.round(byId('period').valueAsNumber * 1000),
      grace_ms: Math.round(byId('grace').valueAsNumber * 1000),
      misfire: byId('policy').value,
    },
  }
}

function historyRow(type, record) {
  const row = document.createElement('li')
  if (type === 'configurations') {
    row.append(`Revision ${record.revision} · ${configurationLabels[record.command]} · `, utcTime(record.recorded_ms))
  } else if (type === 'occurrences') {
    row.append(`${dispositionLabels[record.kind]} · Revision ${record.revision} · Scheduled `, utcTime(record.scheduled_ms))
    row.append(' · Recorded ', utcTime(record.recorded_ms))
  } else {
    row.append(`${dispositionLabels[record.disposition]} · ${record.considered} considered, ${record.skipped} missed · `,
      utcTime(record.first_ms))
    if (record.first_ms !== record.through_ms) row.append(' to ', utcTime(record.through_ms))
    row.append(` · Revision ${record.revision}`)
  }
  return row
}

export function profileRoutines(request) {
  const panel = document.getElementById('profile-routines')
  let current

  function deliveryControls(view) {
    const { grant, deliveryReview, busy } = view
    const active = Boolean(grant && grant.revoked_ms == null)
    const canAuthorize = grant !== undefined && !active && !deliveryReview
    byId('delivery-policy-field').hidden = !canAuthorize
    byId('delivery-review-open').hidden = !canAuthorize
    byId('delivery-revoke').hidden = !active
    byId('delivery-review').hidden = !deliveryReview
    byId('delivery-review-policy').textContent = deliveryReview ? deliveryPolicies[deliveryReview.policy] : ''
    const grantMeta = byId('delivery-meta')
    if (grant === undefined) grantMeta.textContent = ''
    else if (grant === null) grantMeta.textContent = 'Delivery off'
    else if (active) grantMeta.textContent = `Authorized · Generation ${grant.generation} · ${deliveryPolicies[grant.policy]}`
    else {
      const status = grant.revocation_reason === 'backup' ? 'Revoked in backup' : 'Revoked'
      grantMeta.textContent = `${status} · Generation ${grant.generation}`
    }
    byId('inbox-prev').hidden = view.inboxPages.length < 2
    byId('inbox-next').hidden = view.inbox?.next_after == null
    for (const id of ['delivery-policy', 'delivery-review-open', 'delivery-revoke', 'delivery-refresh',
      'delivery-confirm', 'delivery-review-back', 'inbox-prev', 'inbox-next', 'inbox-refresh']) {
      byId(id).disabled = busy
    }
  }

  function controls(view) {
    const routine = view.snapshot?.routine
    const editing = Boolean(view.form)
    const locked = view.busy || view.stale
    const type = byId('history-kind').value
    byId('detail').hidden = !routine
    byId('form').hidden = !editing
    byId('key-field').hidden = view.form !== 'create'
    byId('key').disabled = view.form !== 'create'
    const periodic = byId('frequency').value === 'interval'
    byId('period-field').hidden = !periodic
    byId('period').disabled = !periodic
    byId('form-heading').textContent = view.form === 'replace' ? 'Edit schedule' : 'New routine'
    byId('save').textContent = view.form === 'replace' ? 'Save schedule' : 'Create routine'
    byId('form-fields').disabled = locked
    byId('save').disabled = locked
    byId('form-back').disabled = view.busy
    byId('new').disabled = locked || editing
    byId('edit').hidden = !routine || routine.enabled
    byId('enable').hidden = !routine || routine.enabled
    byId('pause').hidden = !routine?.enabled
    for (const id of ['edit', 'enable', 'pause']) byId(id).disabled = locked || editing
    for (const id of ['prev', 'next', 'refresh', 'history-kind', 'history-prev', 'history-next']) {
      byId(id).disabled = view.busy
    }
    byId('prev').hidden = view.listPages.length < 2
    byId('next').hidden = view.page?.next_after == null
    byId('history-prev').hidden = view.historyPages[type].length < 2
    byId('history-next').hidden = view.snapshot?.[type].next_after == null
    deliveryControls(view)
    for (const button of byId('list').querySelectorAll('button')) {
      button.disabled = view.busy
      button.setAttribute('aria-current', String(button.dataset.key === routine?.key))
    }
  }

  async function loadPendingPanels(view) {
    for (const load of view.panelLoads) {
      view.panelLoads.delete(load)
      try {
        await load(view)
      } catch (error) {
        if (current === view) byId('status').textContent = error.message
      }
      if (current !== view) break
    }
  }

  function loadOnOpen(details, load) {
    details.ontoggle = () => {
      const view = current
      if (!view) return
      if (!details.open) {
        view.panelLoads.delete(load)
        return
      }
      view.panelLoads.add(load)
      if (!view.busy) void run(() => {})()
    }
  }

  function run(operation) {
    return async () => {
      const view = current
      if (!view || view.busy) return
      let focus
      view.busy = true
      byId('status').textContent = ''
      controls(view)
      try {
        focus = await operation(view)
      } catch (error) {
        if (current === view) byId('status').textContent = error.message
      } finally {
        if (current === view && view.panelLoads.size) await loadPendingPanels(view)
        if (current === view) {
          view.busy = false
          controls(view)
          focus?.focus()
        }
      }
    }
  }

  function get(view, path) {
    return request(path, undefined, 'GET', view.controller.signal)
  }

  function post(view, path, data) {
    return request(path, data, 'POST', view.controller.signal)
  }

  function detailPath(view, key) {
    return `${view.path}/${encodeURIComponent(key)}`
  }

  function closeForm(view) {
    view.form = null
    byId('form').reset()
  }

  function drawHistory(view) {
    const type = byId('history-kind').value
    const records = view.snapshot?.[type].items ?? []
    byId('records').replaceChildren(...records.map(record => historyRow(type, record)))
    byId('history-empty').hidden = records.length !== 0
  }

  function drawRoutine(view) {
    const routine = view.snapshot?.routine
    const schedule = routine?.definition.schedule
    byId('heading').textContent = routine?.definition.title ?? ''
    byId('meta').textContent = routine ? `${state(routine)} · Revision ${routine.revision} · ${routine.key}` : ''
    byId('anchor').replaceChildren(...(schedule ? [utcTime(schedule.anchor_ms)] : []))
    byId('interval').textContent = schedule ? (schedule.interval_ms == null ? 'Once' : `Every ${schedule.interval_ms / 1000} seconds`) : ''
    byId('tolerance').textContent = schedule ? `${schedule.grace_ms / 1000} seconds` : ''
    byId('misfire').textContent = schedule ? policyLabels[schedule.misfire] : ''
    byId('next-time').replaceChildren(...(routine ? [routine.next_ms == null ? '—' : utcTime(routine.next_ms)] : []))
    drawHistory(view)
  }

  function drawList(view) {
    byId('list').replaceChildren(...(view.page?.items ?? []).map(routine => {
      const row = document.createElement('li')
      const button = document.createElement('button')
      button.type = 'button'
      button.dataset.key = routine.key
      button.textContent = `${routine.definition.title} · ${state(routine)}`
      button.onclick = run(async active => {
        await loadRoutine(active, routine.key)
        if (current !== active) return
        closeForm(active)
        return byId('heading')
      })
      row.append(button)
      return row
    }))
  }

  async function loadList(view, pages) {
    const page = await get(view, listPage(view.path, pages))
    if (current !== view) return
    view.page = page
    view.listPages = pages
    drawList(view)
    if (!page.items.length) byId('status').textContent = 'No routines on this page.'
  }

  function clearDelivery(view) {
    view.grant = undefined
    view.deliveryReview = null
    byId('delivery').open = false
    byId('delivery-policy').value = 'on_time'
    byId('delivery-meta').textContent = ''
    byId('delivery-review-policy').textContent = ''
    byId('delivery-review').hidden = true
  }

  function deliveryPath(view) {
    return `${detailPath(view, view.snapshot.routine.key)}/delivery`
  }

  async function loadGrant(view) {
    const grant = await get(view, deliveryPath(view))
    if (current === view) {
      view.grant = grant
      view.deliveryReview = null
    }
  }

  async function changeGrant(view, expectedGeneration, change) {
    let next
    try {
      next = await post(view, deliveryPath(view), { expected_generation: expectedGeneration, change })
    } catch (error) {
      if (current !== view) return
      view.deliveryReview = null
      view.grant = undefined
      if (error.cause?.error === 'conflict') {
        try {
          await loadGrant(view)
        } catch {
          throw new Error('Delivery authorization changed. Refresh delivery before trying again.')
        }
        if (current === view) {
          byId('status').textContent = 'Delivery authorization changed. Review the latest generation before trying again.'
        }
        return byId('delivery-meta')
      }
      throw new Error(`${error.message} Refresh delivery before trying again.`)
    }
    if (current !== view) return
    view.grant = next
    view.deliveryReview = null
    byId('status').textContent = change.command === 'authorize' ? 'Delivery authorized.' : 'Delivery revoked.'
    return byId('delivery-meta')
  }

  function drawInbox(view) {
    const items = view.inbox?.items ?? []
    byId('inbox-list').replaceChildren(...items.map(item => {
      const row = document.createElement('li')
      const label = document.createElement('strong')
      label.textContent = item.routine_key
      row.append(label, ` · ${dispositionLabels[item.kind]} · Scheduled `, utcTime(item.scheduled_ms),
        ' · Published ', utcTime(item.published_ms))
      return row
    }))
    byId('inbox-empty').hidden = !view.inbox || items.length !== 0
  }

  async function loadInbox(view, pages) {
    const inbox = await get(view, listPage(view.inboxPath, pages))
    if (current !== view) return
    view.inbox = inbox
    view.inboxPages = pages
    drawInbox(view)
  }

  async function loadRoutine(view, key, pages = firstHistoryPages()) {
    const snapshot = await get(view, snapshotPage(detailPath(view, key), pages))
    if (current !== view) return
    if (view.snapshot?.routine.key !== key) {
      clearDelivery(view)
      byId('history').open = false
      byId('history-kind').value = 'decisions'
    }
    view.snapshot = snapshot
    view.historyPages = pages
    if (view.page) {
      view.page.items = view.page.items.map(item => item.key === key ? snapshot.routine : item)
      drawList(view)
    }
    drawRoutine(view)
  }

  async function mutate(view, path, data, key, message) {
    let saved
    try {
      saved = await post(view, path, data)
    } catch (error) {
      if (current !== view) return
      if (error.cause?.error === 'conflict' && key !== null) {
        view.stale = true
        closeForm(view)
        try {
          await loadRoutine(view, key)
        } catch {
          throw new Error('Routine changed. Refresh routines to review the latest revision.')
        }
        if (current === view) {
          view.stale = false
          byId('status').textContent = 'Routine changed. Review the latest revision before trying again.'
        }
        return byId('heading')
      }
      if (!error.cause || error.cause.error === 'storage') {
        view.stale = true
        throw new Error('The change could not be confirmed. Refresh routines before editing again.')
      }
      throw error
    }
    if (current !== view) return
    closeForm(view)
    try {
      if (key === null) await loadList(view, [null])
      if (current === view) await loadRoutine(view, saved.key)
    } catch {
      if (current === view) {
        view.stale = true
        byId('status').textContent = 'Routine saved. Refresh routines to review its latest state.'
      }
      return byId('refresh')
    }
    if (current === view) byId('status').textContent = message
    return byId('heading')
  }

  function command(view, name, fields = {}) {
    const { key, revision } = view.snapshot.routine
    return mutate(view, `${detailPath(view, key)}/commands`, {
      expected_revision: revision, change: { command: name, ...fields },
    }, key, actionLabels[name])
  }

  loadOnOpen(panel, async view => {
    if (!view.page) await loadList(view, [null])
  })
  byId('refresh').onclick = run(async view => {
    await loadList(view, [null])
    if (current === view && view.snapshot) await loadRoutine(view, view.snapshot.routine.key)
    if (current === view) {
      view.stale = false
      closeForm(view)
    }
    return byId('refresh')
  })
  for (const [id, forward] of [['prev', false], ['next', true]]) {
    byId(id).onclick = run(async view => {
      await loadList(view, forward ? [...view.listPages, view.page.next_after] : view.listPages.slice(0, -1))
      return byId('list').querySelector('button') ?? byId('refresh')
    })
  }
  byId('new').onclick = run(view => {
    closeForm(view)
    view.form = 'create'
    return byId('key')
  })
  byId('edit').onclick = run(view => {
    const { title, schedule } = view.snapshot.routine.definition
    view.form = 'replace'
    byId('title').value = title
    byId('start').value = new Date(schedule.anchor_ms).toISOString().slice(0, -1)
    byId('frequency').value = schedule.interval_ms == null ? 'once' : 'interval'
    byId('period').value = (schedule.interval_ms ?? 60000) / 1000
    byId('grace').value = schedule.grace_ms / 1000
    byId('policy').value = schedule.misfire
    return byId('title')
  })
  byId('form-back').onclick = run(view => {
    const focus = byId(view.form === 'replace' ? 'edit' : 'new')
    closeForm(view)
    return focus
  })
  byId('frequency').onchange = () => {
    if (current) controls(current)
  }
  const submit = run(view => {
    if (!view.form || view.stale) return
    const definition = readDefinition()
    if (view.form === 'replace') return command(view, 'replace', { definition })
    return mutate(view, view.path, { key: byId('key').value, definition }, null, 'Routine created paused.')
  })
  byId('form').onsubmit = event => {
    event.preventDefault()
    return submit()
  }
  for (const name of ['enable', 'pause']) {
    byId(name).onclick = run(view => command(view, name))
  }
  byId('history-kind').onchange = () => {
    if (current) {
      drawHistory(current)
      controls(current)
    }
  }
  for (const [id, forward] of [['history-prev', false], ['history-next', true]]) {
    byId(id).onclick = run(async view => {
      const type = byId('history-kind').value
      const pages = view.historyPages[type]
      await loadRoutine(view, view.snapshot.routine.key, {
        ...view.historyPages,
        [type]: forward ? [...pages, view.snapshot[type].next_after] : pages.slice(0, -1),
      })
      return byId('records')
    })
  }

  loadOnOpen(byId('delivery'), async view => {
    if (view.snapshot) await loadGrant(view)
  })
  byId('delivery-refresh').onclick = run(async view => {
    await loadGrant(view)
    return byId('delivery-meta')
  })
  byId('delivery-review-open').onclick = run(view => {
    view.deliveryReview = {
      generation: view.grant?.generation ?? 0,
      policy: byId('delivery-policy').value,
    }
    return byId('delivery-review-heading')
  })
  byId('delivery-review-back').onclick = run(view => {
    view.deliveryReview = null
    return byId('delivery-review-open')
  })
  byId('delivery-confirm').onclick = run(view => {
    const { generation, policy } = view.deliveryReview
    return changeGrant(view, generation, { command: 'authorize', policy })
  })
  byId('delivery-revoke').onclick = run(view => changeGrant(view, view.grant.generation, { command: 'revoke' }))
  loadOnOpen(byId('inbox'), async view => {
    if (!view.inbox) await loadInbox(view, [null])
  })
  byId('inbox-refresh').onclick = run(async view => {
    await loadInbox(view, [null])
    return byId('inbox-refresh')
  })
  for (const [id, forward] of [['inbox-prev', false], ['inbox-next', true]]) {
    byId(id).onclick = run(async view => {
      const pages = forward ? [...view.inboxPages, view.inbox.next_after] : view.inboxPages.slice(0, -1)
      await loadInbox(view, pages)
      return byId('inbox-list')
    })
  }

  function reset() {
    current?.controller.abort()
    current = null
    panel.hidden = true
    panel.open = false
    byId('status').textContent = ''
    byId('form').hidden = true
    byId('form').reset()
    byId('detail').hidden = true
    byId('history').open = false
    byId('history-kind').value = 'decisions'
    byId('inbox').open = false
    clearDelivery({})
    drawInbox({})
    drawList({})
    drawRoutine({})
  }

  return {
    reset,
    attach(profile) {
      reset()
      current = {
        path: `/api/agents/${encodeURIComponent(profile)}/routines/schedules`,
        inboxPath: `/api/agents/${encodeURIComponent(profile)}/routines/inbox`,
        controller: new AbortController(),
        listPages: [null],
        inboxPages: [null],
        panelLoads: new Set(),
        historyPages: firstHistoryPages(),
      }
      controls(current)
      panel.hidden = false
    },
  }
}
