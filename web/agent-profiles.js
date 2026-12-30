const root = '/api/agent-profiles'

const TOOL_PRESETS = [
  { id: 'none', name: 'No tools', tools: [] },
  { id: 'calculate', name: 'Calculator', tools: ['calculator'] },
  { id: 'checklist', name: 'Attempt checklist', tools: ['todo_list', 'todo_write'] },
]

// Presets only supply ids to the existing allow-list. An empty override and
// inheritance stay distinct even when the input shows an empty string.
export function agentToolSelection(select, input, { canInherit = false, request, scoped = path => path } = {}) {
  const choices = canInherit ? [{ id: 'inherit', name: 'Inherit from profile' }, ...TOOL_PRESETS] : TOOL_PRESETS
  const registry = '/api/agent-toolsets'
  let saved = []
  let scope = null
  let pending = 0
  let managed = null
  const selected = () => saved.find(item => select.value === `saved:${item.id}`)

  function showOptions(value) {
    select.replaceChildren(
      ...choices.map(({ id, name }) => new Option(name, id)),
      ...saved.map(({ id, name }) => new Option(name, `saved:${id}`)),
      new Option('Custom list', 'custom'),
    )
    select.value = value
    if (!select.value) select.value = 'custom'
  }
  showOptions(select.value || choices[0].id)

  async function refresh(force = false) {
    const url = scoped(registry)
    if (!request || (!force && scope === url)) return
    if (scope !== url) {
      saved = []
      scope = null
      showOptions(select.value)
    }
    const ticket = ++pending
    const list = await request(url, undefined, 'GET')
    if (ticket !== pending || url !== scoped(registry)) return
    saved = list
    scope = url
    showOptions(select.value)
  }

  function read() {
    const tools = input.value.split(',').map(value => value.trim()).filter(Boolean)
    if (tools.some(id => !/^[A-Za-z0-9_-]{1,64}$/.test(id))) {
      throw new Error('Use tool IDs with 1–64 letters, digits, hyphens or underscores.')
    }
    return canInherit && select.value === 'inherit' && !tools.length ? undefined : tools
  }

  function fill(tools) {
    const values = tools ?? []
    const preset = TOOL_PRESETS.find(item => item.tools.length === values.length &&
      item.tools.every((id, index) => id === values[index]))
    select.value = canInherit && tools == null ? 'inherit' : preset?.id ?? 'custom'
    input.value = values.join(', ')
  }

  select.addEventListener('change', () => {
    const named = scope === scoped(registry) ? selected() : null
    const choice = choices.find(item => item.id === select.value) ?? named
    if (choice) input.value = (choice.tools ?? []).join(', ')
    if (named && nameInput) {
      managed = named
      nameInput.value = named.name
    }
    if (!choice && select.value.startsWith('saved:')) showOptions('custom')
  })
  input.addEventListener('input', () => { select.value = 'custom' })

  let nameInput
  if (request) {
    const panel = document.createElement('details')
    panel.dataset.toolsetManager = select.id
    const caption = document.createElement('summary')
    caption.textContent = 'Manage named toolsets'
    const label = document.createElement('label')
    label.textContent = 'Toolset name '
    nameInput = document.createElement('input')
    nameInput.maxLength = 96
    label.append(nameInput)
    const status = document.createElement('p')
    status.setAttribute('role', 'status')
    let managementScope = null
    const buttons = []

    function control(text, kind) {
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = text
      button.onclick = async () => {
        const current = scoped(registry)
        if (managementScope !== current) {
          status.textContent = 'Open this panel again after changing workspace.'
          return
        }
        const existing = managed
        if (kind !== 'create' && !existing) {
          status.textContent = 'Select the named toolset to change.'
          return
        }
        for (const item of buttons) item.disabled = true
        try {
          if (kind === 'delete') {
            if (!confirm(`Delete the toolset "${existing.name}"?`)) return
            await request(scoped(`${registry}/${existing.id}?revision=${existing.revision}`), undefined, 'DELETE')
          } else {
            const tools = read()
            if (!tools) throw new Error('Choose an explicit list of tools to save.')
            const draft = { name: nameInput.value, tools, expected_revision: kind === 'update' ? existing.revision : null }
            const result = kind === 'update'
              ? await request(scoped(`${registry}/${existing.id}`), draft, 'PUT')
              : await request(current, draft, 'POST')
            await refresh(true)
            if (current === scoped(registry)) {
              managed = result
              select.value = `saved:${result.id}`
            }
          }
          if (kind === 'delete') {
            await refresh(true)
            if (current === scoped(registry)) {
              managed = null
              nameInput.value = ''
            }
          }
          if (current === scoped(registry)) status.textContent = 'Toolsets saved.'
        } catch (error) {
          if (current === scoped(registry)) status.textContent = error.message
        } finally {
          for (const item of buttons) item.disabled = document.body.dataset.role === 'viewer'
        }
      }
      buttons.push(button)
      return button
    }

    panel.append(caption, label, control('Save as toolset', 'create'),
      control('Update selected toolset', 'update'), control('Delete selected toolset', 'delete'), status)
    caption.addEventListener('click', () => {
      if (panel.open) return
      managementScope = scoped(registry)
      managed = scope === managementScope ? selected() ?? null : null
      nameInput.value = managed?.name ?? ''
      status.textContent = ''
      for (const button of buttons) button.disabled = document.body.dataset.role === 'viewer'
      refresh(true).catch(error => { status.textContent = error.message })
    })
    select.addEventListener('focus', () => refresh().catch(error => { status.textContent = error.message }))
    input.closest('label')?.after(panel)
  }

  return { fill, read }
}

export function agentProfiles(request) {
  const state = { profiles: [] }

  async function refresh() {
    state.profiles = await request(root, undefined, 'GET')
    return state.profiles
  }

  async function create(draft) {
    const created = await request(root, draft)
    await refresh()
    return created
  }

  async function update(id, draft) {
    const saved = await request(`${root}/${id}`, draft, 'PUT')
    await refresh()
    return saved
  }

  async function remove(id) {
    await request(`${root}/${id}`, undefined, 'DELETE')
    await refresh()
  }

  async function traces(runId) {
    return request(`/api/runs/${runId}/delegation-traces`, undefined, 'GET')
  }

  async function planNode(workflowId, nodeId, revision) {
    return request(`/api/workflows/${workflowId}/agent-nodes/${nodeId}/plan`, { revision })
  }

  return {
    refresh,
    create,
    update,
    remove,
    traces,
    planNode,
    profiles: () => state.profiles,
    profile: id => state.profiles.find(item => item.id === id) ?? null,
  }
}
