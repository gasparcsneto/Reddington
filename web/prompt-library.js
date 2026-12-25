function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function parseList(value) {
  return String(value ?? '')
    .split(',')
    .map(item => item.trim())
    .filter(Boolean)
}

function variablesFromTemplate(template) {
  const names = [...(template?.variables ?? [])]
  const source = `${template?.system_prompt ?? ''}\n${template?.user_template ?? ''}`
  for (const match of source.matchAll(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g)) {
    if (!names.includes(match[1])) names.push(match[1])
  }
  return names
}

export function promptLibrary({ request, scoped = path => path, getSelectedNode, applyTemplate, markDirty, message }) {
  const panel = document.getElementById('prompt-library-panel')
  const list = document.getElementById('prompt-library-list')
  const status = document.getElementById('prompt-library-status')
  const form = document.getElementById('prompt-create')
  const testOutput = document.getElementById('prompt-test-output')
  const state = { templates: [], selected: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function selected() {
    return state.templates.find(item => item.id === state.selected) ?? null
  }

  function fillForm(template) {
    document.getElementById('prompt-create-id').value = template?.id ?? ''
    document.getElementById('prompt-create-id').readOnly = Boolean(template)
    document.getElementById('prompt-create-name').value = template?.name ?? ''
    document.getElementById('prompt-create-description').value = template?.description ?? ''
    document.getElementById('prompt-create-system').value = template?.system_prompt ?? ''
    document.getElementById('prompt-create-user').value = template?.user_template ?? ''
    document.getElementById('prompt-create-variables').value = (template?.variables ?? []).join(', ')
    document.getElementById('prompt-create-tags').value = (template?.tags ?? []).join(', ')
    document.getElementById('prompt-create-profile').value = template?.recommended_profile ?? 'any'
    fillTestVariables(template)
  }

  function fillTestVariables(template) {
    const host = document.getElementById('prompt-test-variables')
    if (!host) return
    host.replaceChildren()
    for (const name of variablesFromTemplate(template)) {
      const label = document.createElement('label')
      label.textContent = name
      const input = document.createElement('input')
      input.dataset.variable = name
      input.spellcheck = false
      input.placeholder = `{{${name}}}`
      label.append(input)
      host.append(label)
    }
  }

  function renderList() {
    if (!list) return
    list.replaceChildren()
    if (!state.templates.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No prompt templates in this workspace yet.'
      list.append(empty)
      return
    }
    for (const template of state.templates) {
      const row = document.createElement('button')
      row.type = 'button'
      row.className = 'prompt-library-item'
      row.dataset.id = template.id
      const title = document.createElement('strong')
      title.textContent = template.name
      const meta = document.createElement('span')
      meta.textContent = `${template.id} · v${template.version}`
      row.append(title, meta, badge(template.recommended_profile ?? 'any', template.recommended_profile === 'any' ? 'skill' : template.recommended_profile))
      row.onclick = () => select(template.id)
      list.append(row)
    }
  }

  function fillPickers() {
    for (const id of ['llm-prompt-picker', 'agent-prompt-picker', 'compare-prompt-picker']) {
      const select = document.getElementById(id)
      if (!select) continue
      const current = select.value
      select.replaceChildren(new Option('Insert a prompt template', ''))
      for (const template of state.templates) {
        select.add(new Option(`${template.name} · ${template.recommended_profile}`, template.id))
      }
      if ([...select.options].some(option => option.value === current)) select.value = current
    }
  }

  async function refresh() {
    try {
      state.templates = await request(scoped('/api/prompts'), undefined, 'GET')
      if (state.selected && !state.templates.some(item => item.id === state.selected)) state.selected = null
      renderList()
      fillPickers()
      setStatus(`${state.templates.length} prompt templates in this workspace.`)
      return state.templates
    } catch (error) {
      setStatus(error.message, true)
      throw error
    }
  }

  function select(id) {
    state.selected = id
    const template = selected()
    fillForm(template)
    if (panel) panel.hidden = false
    renderList()
  }

  async function open() {
    if (panel) panel.hidden = false
    await refresh()
    panel?.scrollIntoView({ block: 'nearest' })
  }

  function close() {
    if (panel) panel.hidden = true
  }

  function draftFromForm() {
    return {
      id: document.getElementById('prompt-create-id').value.trim(),
      name: document.getElementById('prompt-create-name').value.trim(),
      description: document.getElementById('prompt-create-description').value.trim(),
      system_prompt: document.getElementById('prompt-create-system').value,
      user_template: document.getElementById('prompt-create-user').value,
      variables: parseList(document.getElementById('prompt-create-variables').value),
      tags: parseList(document.getElementById('prompt-create-tags').value),
      recommended_profile: document.getElementById('prompt-create-profile').value || 'any',
    }
  }

  async function save(event) {
    event?.preventDefault()
    const draft = draftFromForm()
    if (!draft.id || !draft.name || !draft.user_template.trim()) {
      throw new Error('Prompt ID, name, and user template are required.')
    }
    const existing = state.templates.find(item => item.id === draft.id)
    if (existing) {
      const { id, ...update } = draft
      await request(scoped(`/api/prompts/${encodeURIComponent(id)}`), update, 'PUT')
    } else {
      await request(scoped('/api/prompts'), draft, 'POST')
    }
    await refresh()
    select(draft.id)
    message?.(`Saved prompt ${draft.name}.`)
  }

  async function remove() {
    const template = selected()
    if (!template) throw new Error('Select a prompt template to delete.')
    await request(scoped(`/api/prompts/${encodeURIComponent(template.id)}`), undefined, 'DELETE')
    state.selected = null
    fillForm(null)
    await refresh()
    message?.(`Deleted prompt ${template.name}.`)
  }

  async function testRender() {
    const template = selected() ?? state.templates.find(item => item.id === document.getElementById('prompt-create-id').value.trim())
    if (!template) throw new Error('Select a prompt template to test.')
    const variables = {}
    for (const input of document.querySelectorAll('#prompt-test-variables input[data-variable]')) {
      if (input.value.trim()) variables[input.dataset.variable] = input.value
    }
    const rendered = await request(scoped(`/api/prompts/${encodeURIComponent(template.id)}/render`), { variables }, 'POST')
    if (testOutput) {
      const missing = rendered.missing_variables?.length
        ? `Missing variables: ${rendered.missing_variables.join(', ')}\n\n`
        : ''
      testOutput.textContent = `${missing}System:\n${rendered.system_prompt}\n\nUser:\n${rendered.user_prompt}`
    }
    setStatus(rendered.rendered ? `Rendered ${template.name}.` : `Rendered ${template.name} with missing variables.`, !rendered.rendered)
    return rendered
  }

  function insertIntoNode(template) {
    const node = getSelectedNode?.()
    if (!node || !['llm', 'agent', 'compare'].includes(node.kind)) {
      throw new Error('Select an LLM, agent, or compare node before inserting a prompt.')
    }
    applyTemplate?.(node, template)
    markDirty?.()
    message?.(`Inserted ${template.name} into the ${node.kind} node.`)
  }

  async function insertSelected(selectId) {
    const select = document.getElementById(selectId)
    const template = state.templates.find(item => item.id === select?.value)
    if (!template) throw new Error('Choose a prompt template to insert.')
    insertIntoNode(template)
    if (select) select.value = ''
  }

  form?.addEventListener('submit', event => {
    save(event).catch(error => setStatus(error.message, true))
  })
  document.getElementById('prompt-library-open')?.addEventListener('click', () => open().catch(error => setStatus(error.message, true)))
  document.getElementById('prompt-library-close')?.addEventListener('click', close)
  document.getElementById('prompt-library-refresh')?.addEventListener('click', () => refresh().catch(error => setStatus(error.message, true)))
  document.getElementById('prompt-delete')?.addEventListener('click', () => remove().catch(error => setStatus(error.message, true)))
  document.getElementById('prompt-test')?.addEventListener('click', () => testRender().catch(error => setStatus(error.message, true)))
  document.getElementById('prompt-insert-node')?.addEventListener('click', () => {
    try {
      const template = selected()
      if (!template) throw new Error('Select a prompt template to insert.')
      insertIntoNode(template)
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  document.getElementById('prompt-create-new')?.addEventListener('click', () => {
    state.selected = null
    fillForm(null)
    document.getElementById('prompt-create-id').readOnly = false
  })
  for (const id of ['llm-prompt-picker', 'agent-prompt-picker', 'compare-prompt-picker']) {
    document.getElementById(id)?.addEventListener('change', () => {
      insertSelected(id).catch(error => message?.(error.message))
    })
  }

  return {
    refresh,
    open,
    close,
    templates: () => state.templates,
    select,
    insertIntoNode,
  }
}
