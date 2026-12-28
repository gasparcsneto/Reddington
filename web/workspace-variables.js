function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

export function workspaceVariables({ request, scoped = path => path, message }) {
  const panel = document.getElementById('variables-panel')
  const list = document.getElementById('variables-list')
  const envList = document.getElementById('variables-env-status')
  const status = document.getElementById('variables-status')
  const form = document.getElementById('variables-create')
  const state = { variables: [], env: [], selected: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function fillForm(variable) {
    document.getElementById('variables-create-id').value = variable?.id ?? ''
    document.getElementById('variables-create-id').readOnly = Boolean(variable)
    document.getElementById('variables-create-key').value = variable?.key ?? ''
    document.getElementById('variables-create-value').value = variable?.value ?? ''
    document.getElementById('variables-create-description').value = variable?.description ?? ''
  }

  function renderCollection(host, items, emptyText, renderItem) {
    if (!host) return
    host.replaceChildren()
    if (!items.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = emptyText
      host.append(empty)
      return
    }
    for (const item of items) host.append(renderItem(item))
  }

  function variableCard(variable) {
    const card = document.createElement('article')
    card.className = 'explorer-item'
    card.dataset.kind = 'set'
    card.dataset.id = variable.id
    const title = document.createElement('strong')
    title.textContent = variable.key
    const meta = document.createElement('span')
    meta.textContent = variable.redacted
      ? 'Sensitive legacy data hidden. Delete and recreate as a non-secret variable.'
      : `${variable.value} · ${variable.description || variable.id}`
    const actions = document.createElement('span')
    actions.className = 'explorer-actions'
    const edit = document.createElement('button')
    edit.type = 'button'
    edit.textContent = 'Edit'
    edit.disabled = Boolean(variable.redacted)
    edit.onclick = event => {
      event.stopPropagation()
      if (variable.redacted) return
      state.selected = variable.id
      fillForm(variable)
    }
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = 'Delete'
    remove.onclick = async event => {
      event.stopPropagation()
      await request(scoped(`/api/variables/${encodeURIComponent(variable.id)}`), undefined, 'DELETE')
      await refresh()
      message?.(`Deleted variable ${variable.key}.`)
    }
    actions.append(edit, remove)
    card.append(title, meta, actions)
    card.onclick = () => {
      if (variable.redacted) return
      state.selected = variable.id
      fillForm(variable)
    }
    return card
  }

  function envCard(item) {
    const card = document.createElement('article')
    card.className = 'explorer-item'
    card.dataset.kind = item.is_set ? 'memory' : 'condition'
    const title = document.createElement('strong')
    title.textContent = item.name
    const meta = document.createElement('span')
    meta.textContent = (item.used_by ?? []).map(entry => entry.kind + ':' + entry.id).join(', ') || 'unused'
    card.append(title, meta, badge(item.is_set ? 'Set' : 'Missing', item.is_set ? 'local' : 'workflow'))
    return card
  }

  function render() {
    renderCollection(list, state.variables, 'No workspace variables yet.', variableCard)
    renderCollection(envList, state.env, 'No secret env-var references in this workspace.', envCard)
  }

  async function refresh() {
    try {
      state.variables = await request(scoped('/api/variables'), undefined, 'GET')
      if (state.selected && !state.variables.some(item => item.id === state.selected && !item.redacted)) {
        state.selected = null
        fillForm(null)
      }
      state.env = await request(scoped('/api/variables/env-status'), undefined, 'GET')
      render()
      setStatus(`${state.variables.length} variables · ${state.env.filter(item => !item.is_set).length} missing secrets`)
    } catch (error) {
      setStatus(error.message, true)
    }
  }

  async function open() {
    if (panel) panel.hidden = false
    await refresh()
  }

  function close() {
    if (panel) panel.hidden = true
  }

  async function renderExplorer(host) {
    await refresh()
    if (!host) return
    host.replaceChildren()
    const heading = document.createElement('p')
    heading.className = 'explorer-empty'
    heading.textContent = 'Non-secret workspace variables and secret env-var status. Values never include raw tokens.'
    host.append(heading)
    const varsTitle = document.createElement('h3')
    varsTitle.textContent = 'Workspace variables'
    host.append(varsTitle)
    const varsHost = document.createElement('div')
    varsHost.id = 'explorer-variables-list'
    host.append(varsHost)
    renderCollection(varsHost, state.variables, 'No workspace variables yet.', variableCard)
    const envTitle = document.createElement('h3')
    envTitle.textContent = 'Secret env-var status'
    host.append(envTitle)
    const envHost = document.createElement('div')
    envHost.id = 'explorer-env-status'
    host.append(envHost)
    renderCollection(envHost, state.env, 'No secret env-var references in this workspace.', envCard)
    const openButton = document.createElement('button')
    openButton.type = 'button'
    openButton.textContent = 'Open Variables'
    openButton.onclick = () => open()
    host.append(openButton)
  }

  form?.addEventListener('submit', async event => {
    event.preventDefault()
    const id = document.getElementById('variables-create-id').value.trim()
    const payload = {
      id,
      key: document.getElementById('variables-create-key').value.trim(),
      value: document.getElementById('variables-create-value').value,
      description: document.getElementById('variables-create-description').value.trim(),
    }
    try {
      if (state.selected && state.variables.some(item => item.id === state.selected)) {
        await request(scoped(`/api/variables/${encodeURIComponent(state.selected)}`), {
          key: payload.key,
          value: payload.value,
          description: payload.description,
        }, 'PUT')
      } else {
        await request(scoped('/api/variables'), payload, 'POST')
      }
      state.selected = null
      fillForm(null)
      await refresh()
      message?.(`Saved variable ${payload.key}.`)
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  document.getElementById('variables-refresh')?.addEventListener('click', () => refresh())
  document.getElementById('variables-close')?.addEventListener('click', () => close())
  document.getElementById('variables-open')?.addEventListener('click', () => open())
  document.getElementById('chat-open-variables')?.addEventListener('click', () => open())

  return { open, close, refresh, renderExplorer }
}
