const root = '/api/workflow-webhooks'
const byId = id => document.getElementById(`webhook-${id}`)
const states = { paused: 'Paused', enabled: 'Enabled', revoked: 'Revoked' }
const actions = {
  enable: {
    label: 'Enable webhook',
    effect: 'This endpoint will accept authenticated events for the selected publication.',
    complete: 'Webhook enabled.',
  },
  rotate: {
    label: 'Rotate credential',
    effect: 'A new credential will replace the current one. The endpoint and its receipts stay available to the new credential.',
    complete: 'Credential rotated.',
  },
  revoke: {
    label: 'Revoke webhook',
    effect: 'Revocation is permanent for this endpoint. Already admitted runs remain in the queue.',
    complete: 'Webhook revoked.',
  },
}

function keyPath(endpoint) {
  return `${root}/${encodeURIComponent(endpoint)}`
}

export function workflowWebhooks(request, currentPublication) {
  const panel = document.getElementById('workflow-webhooks')
  const summary = panel.querySelector('summary')
  const form = byId('form')
  let current

  function clearCredential() {
    byId('credential').value = ''
    byId('issued').hidden = true
  }

  function retireView() {
    current?.controller.abort()
    current = undefined
    clearCredential()
    form.reset()
    for (const id of ['list', 'heading', 'meta', 'definition', 'status', 'review-summary']) {
      byId(id).replaceChildren()
    }
    for (const id of ['controls', 'form', 'detail', 'review']) byId(id).hidden = true
  }

  function renderControls(view) {
    const item = view.selected
    const hasActions = item && item.state !== 'revoked' && !view.review && !view.creating
    byId('controls').hidden = !view.enabled
    byId('form').hidden = !view.creating
    byId('detail').hidden = !item
    byId('review').hidden = !view.review
    byId('prev').hidden = view.cursors.length <= 1
    byId('next').hidden = view.catalog?.next_after == null
    byId('enable').hidden = !hasActions || item.state !== 'paused' || !item.credential_configured
    byId('rotate').hidden = !hasActions
    byId('revoke').hidden = !hasActions
    byId('fields').disabled = view.busy
    panel.querySelectorAll('button').forEach(button => { button.disabled = view.busy && button.id !== 'webhook-hide' })
  }

  function renderCatalog(view) {
    const rows = (view.catalog?.items ?? []).map(item => {
      const row = document.createElement('li')
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = `${item.endpoint} · ${states[item.state]}`
      button.setAttribute('aria-current', String(item.endpoint === view.selected?.endpoint))
      button.onclick = () => perform(async view => {
        clearEditors(view)
        await refreshSelected(view, item.endpoint)
        return { focus: 'heading' }
      })
      row.append(button)
      return row
    })
    byId('list').replaceChildren(...rows)
  }

  function select(view, item) {
    view.selected = item
    byId('heading').textContent = item.endpoint
    byId('meta').textContent = `${states[item.state]} · Generation ${item.generation}`
    const details = [
      ['Workflow', item.workflow_id], ['Published revision', item.publication],
      ['Local endpoint', `/api/webhooks/local/v1/${item.endpoint}`],
      ['Credential', item.credential_configured ? 'Configured' : 'Unavailable'],
    ]
    byId('definition').replaceChildren(...details.map(([label, value]) => {
      const group = document.createElement('div')
      const term = document.createElement('dt')
      const text = document.createElement('dd')
      term.textContent = label
      text.textContent = value
      group.append(term, text)
      return group
    }))
    const position = view.catalog?.items.findIndex(entry => entry.endpoint === item.endpoint) ?? -1
    if (position >= 0) view.catalog.items[position] = item
    renderCatalog(view)
  }

  function api(view, path, data) {
    return request(path, data, data === undefined ? 'GET' : 'POST', view.controller.signal)
  }

  async function loadCatalog(view, cursors = view.cursors) {
    const params = new URLSearchParams({ limit: '10' })
    if (cursors.at(-1) != null) params.set('after', cursors.at(-1))
    const catalog = await api(view, `${root}?${params}`)
    if (current !== view) return
    view.catalog = catalog
    view.cursors = cursors
    renderCatalog(view)
  }

  async function refreshSelected(view, endpoint) {
    const result = await api(view, keyPath(endpoint))
    if (current === view) select(view, result.webhook)
  }

  function clearEditors(view) {
    view.creating = false
    view.review = null
    form.reset()
  }

  function showCredential(view, value) {
    // Only the issued response supplies a credential. It never enters panel state.
    if (current !== view || !panel.open || !value) return
    byId('credential').value = value
    byId('issued').hidden = false
  }

  async function perform(operation) {
    const view = current
    if (!view || view.busy || !panel.open) return
    clearCredential()
    view.busy = true
    byId('status').textContent = 'Working…'
    renderControls(view)
    let result
    try {
      result = await operation(view)
      if (current === view) byId('status').textContent = result?.message ?? ''
    } catch (error) {
      if (current === view) byId('status').textContent = error.message
    } finally {
      if (current === view) {
        view.busy = false
        renderControls(view)
        const focus = result?.focus && byId(result.focus)
        if (focus && !focus.closest('[hidden]')) focus.focus()
      }
    }
  }

  summary.addEventListener('click', () => {
    if (panel.open) retireView()
  })
  panel.addEventListener('toggle', () => {
    if (!panel.open || panel.hidden) {
      retireView()
    } else if (!current) {
      current = { controller: new AbortController(), cursors: [null] }
      void perform(async view => {
        const mode = await api(view, '/api/workflow-webhook-mode')
        if (current !== view) return
        view.enabled = mode.enabled
        if (!view.enabled) return { message: 'Local webhooks are disabled on this server.' }
        await loadCatalog(view)
        return { message: 'Local webhooks are enabled on this server.' }
      })
    }
  })

  byId('new').onclick = () => {
    const view = current
    if (!view || view.busy) return
    clearCredential()
    clearEditors(view)
    view.creating = true
    const chosen = currentPublication()
    byId('workflow').value = chosen.revision ? chosen.id : ''
    byId('publication').value = chosen.revision ?? ''
    renderControls(view)
    byId('name').focus()
  }
  byId('cancel-form').onclick = () => {
    clearEditors(current)
    renderControls(current)
    byId('new').focus()
  }
  form.onsubmit = event => {
    event.preventDefault()
    const draft = {
      endpoint: byId('name').value,
      workflow_id: byId('workflow').value,
      publication: byId('publication').valueAsNumber,
    }
    return perform(async view => {
      const result = await api(view, root, draft)
      if (current !== view) return
      clearEditors(view)
      select(view, result.webhook)
      showCredential(view, result.credential)
      await loadCatalog(view, [null])
      return { message: 'Paused webhook created.', focus: 'issued-heading' }
    })
  }

  function review(command) {
    const view = current
    if (!view?.selected || view.busy) return
    clearCredential()
    const item = view.selected
    const action = actions[command]
    view.review = { command, item }
    byId('review-heading').textContent = action.label
    byId('review-summary').textContent = `${item.endpoint} · ${item.workflow_id} · Published revision ${item.publication}. ${action.effect}`
    byId('confirm').textContent = action.label
    renderControls(view)
    byId('review-heading').focus()
  }

  for (const command of Object.keys(actions)) byId(command).onclick = () => review(command)
  byId('cancel-review').onclick = () => {
    const trigger = current.review.command
    current.review = null
    renderControls(current)
    byId(trigger).focus()
  }
  byId('confirm').onclick = () => perform(async view => {
    const { command, item } = view.review
    try {
      const result = await api(view, `${keyPath(item.endpoint)}/commands`, { expected_generation: item.generation, command })
      if (current !== view) return
      clearEditors(view)
      select(view, result.webhook)
      showCredential(view, result.credential)
      return { message: actions[command].complete, focus: result.credential ? 'issued-heading' : 'heading' }
    } catch (error) {
      if (current !== view || error.cause?.error !== 'conflict') throw error
      clearEditors(view)
      await refreshSelected(view, item.endpoint)
      return { message: 'Webhook changed. Review its current settings before trying again.', focus: 'heading' }
    }
  })
  byId('hide').onclick = () => {
    clearCredential()
    byId('heading').focus()
  }
  byId('refresh').onclick = () => perform(async view => {
    clearEditors(view)
    await loadCatalog(view, [null])
    if (view.selected) await refreshSelected(view, view.selected.endpoint)
    return { message: 'Webhooks refreshed.', focus: 'refresh' }
  })
  byId('prev').onclick = () => perform(async view => {
    await loadCatalog(view, view.cursors.slice(0, -1))
    return { focus: 'refresh' }
  })
  byId('next').onclick = () => perform(async view => {
    await loadCatalog(view, [...view.cursors, view.catalog.next_after])
    return { focus: 'refresh' }
  })

  function reset() {
    retireView()
    panel.open = false
    panel.hidden = true
  }
  window.addEventListener('pagehide', reset)
  window.addEventListener('pageshow', event => {
    if (event.persisted && panel.dataset.operator === 'true') panel.hidden = false
  })
  return {
    attach() {
      reset()
      panel.dataset.operator = 'true'
      panel.hidden = false
    },
    reset() {
      delete panel.dataset.operator
      reset()
    },
  }
}
