const FIELD_IDS = [
  'llm-prompt',
  'agent-node-prompt',
  'agent-node-instructions',
  'compare-prompt',
  'http-url',
  'http-headers',
  'http-query',
  'http-body-json',
  'http-body-text',
  'http-body-form',
  'http-body-multipart',
  'http-keep-name',
  'transform-template',
  'knowledge-query',
  'knowledge-content-template',
  'crew-prompt',
  'router-prompt',
  'human-input-title',
  'human-input-instructions',
  'loop-prompt',
  'notify-title',
  'notify-message',
  'notify-email-to',
  'notify-email-cc',
  'notify-email-bcc',
  'notify-email-reply-to',
  'cache-key-template',
  'cache-value-template',
  'web-extract-url',
  'web-extract-html',
  'data-table-record',
  'data-table-filter-value',
  'condition-literal',
  'fields',
]

const byId = (id) => document.getElementById(id)
const TOKEN_MIME = 'application/x-reddington-expression-token'

function insertAtCursor(field, token) {
  const start = field.selectionStart ?? field.value.length
  const end = field.selectionEnd ?? field.value.length
  field.value = `${field.value.slice(0, start)}${token}${field.value.slice(end)}`
  const cursor = start + token.length
  field.focus()
  field.setSelectionRange(cursor, cursor)
  field.dispatchEvent(new Event('input', { bubbles: true }))
}

// Adds a function to the token the cursor is in, or the one that ends right
// before it: `{{input.name}}` becomes `{{input.name | upper}}`.
function applyFunction(field, usage) {
  const cursor = field.selectionEnd ?? field.value.length
  const open = field.value.lastIndexOf('{{', Math.max(cursor - 1, 0))
  if (open < 0) return false
  const close = field.value.indexOf('}}', open)
  if (close < 0 || close + 2 < cursor) return false
  const inner = field.value.slice(open + 2, close).trimEnd()
  if (!inner.trim()) return false
  const token = `{{${inner} | ${usage}}}`
  field.value = `${field.value.slice(0, open)}${token}${field.value.slice(close + 2)}`
  field.focus()
  field.setSelectionRange(open + token.length, open + token.length)
  field.dispatchEvent(new Event('input', { bubbles: true }))
  return true
}

export function expressionPicker({ request, scoped, getWorkflow, getSelected, getWorkspaceId, getDataVersion, message }) {
  const popover = byId('expression-picker')
  const search = byId('expression-picker-search')
  const groups = byId('expression-picker-groups')
  const preview = byId('expression-picker-preview')
  const state = { field: null, catalog: null, functions: null, context: null, generation: 0, previewGeneration: 0, drag: null }
  let pendingCatalog = null

  function contextKey() {
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    return workflow && node
      ? JSON.stringify([workflow.id, node.id, getWorkspaceId?.() ?? 'default', getDataVersion?.() ?? null])
      : null
  }

  function loadCatalog() {
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    const key = contextKey()
    if (!key || !workflow || !node) return Promise.resolve(null)
    if (pendingCatalog?.key === key) return pendingCatalog.result
    const pending = { key, result: null }
    pending.result = request(
      scoped(`/api/workflows/${encodeURIComponent(workflow.id)}/nodes/${encodeURIComponent(node.id)}/upstream-fields`),
      undefined, 'GET',
    ).finally(() => { if (pendingCatalog === pending) pendingCatalog = null })
    pendingCatalog = pending
    return pending.result
  }

  const shown = field => Boolean(field?.isConnected && !field.disabled && !field.readOnly && field.getClientRects().length)
  const current = () => state.context !== null && state.context === contextKey() && shown(state.field)

  function clearDrag() {
    state.drag = null
    document.querySelectorAll('[data-expression-drop]').forEach(field => field.removeAttribute('data-expression-drop'))
  }

  function close() {
    clearDrag()
    state.generation++
    if (popover) popover.hidden = true
    state.field = null
    state.context = null
  }

  // Only a drag we started on a catalog control in this workflow/node/workspace
  // is admissible. Do not treat arbitrary text or external drags as tokens.
  function canDrop(event, field) {
    const drag = state.drag
    return Boolean(drag && shown(field) && drag.context === contextKey() && drag.button.isConnected &&
      drag.isCurrent() && drag.generation === state.generation && Array.from(event.dataTransfer?.types ?? []).includes(TOKEN_MIME))
  }

  function wireDrag(button, token, isCurrent = current) {
    button.draggable = true
    button.title = 'Drag to a mapping field, or click to insert'
    button.addEventListener('dragstart', event => {
      const context = contextKey()
      if (!context || !button.isConnected || !isCurrent() || !event.dataTransfer) {
        event.preventDefault()
        return
      }
      clearDrag()
      state.drag = { token, context, button, isCurrent, generation: state.generation }
      event.dataTransfer.setData(TOKEN_MIME, token)
      event.dataTransfer.effectAllowed = 'copy'
    })
    button.addEventListener('dragend', clearDrag)
  }

  function renderPreview(result) {
    if (!preview) return
    preview.replaceChildren()
    const rendered = document.createElement('div')
    rendered.className = 'expression-preview-rendered'
    rendered.textContent = result?.rendered || 'Preview appears here.'
    preview.append(rendered)
    if (result?.unresolved_tokens?.length) {
      const unresolved = document.createElement('div')
      unresolved.className = 'expression-preview-unresolved'
      unresolved.textContent = `Unresolved: ${result.unresolved_tokens.map(token => `{{${token}}}`).join(', ')}`
      preview.append(unresolved)
    }
  }

  async function refreshPreview() {
    const field = state.field
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    if (!field || !workflow || !current()) return
    const generation = state.generation
    const previewGeneration = ++state.previewGeneration
    const template = field.value
    const stillCurrent = () => current() && state.field === field && field.value === template &&
      state.generation === generation && state.previewGeneration === previewGeneration
    try {
      const result = await request('/api/expressions/preview', {
        template,
        workflow_id: workflow.id,
        node_id: node?.id,
        workspace_id: getWorkspaceId?.() ?? 'default',
        context: {},
      })
      if (stillCurrent()) renderPreview(result)
    } catch (error) {
      if (stillCurrent()) renderPreview({ rendered: error.message, unresolved_tokens: [] })
    }
  }

  function matches(query, values) {
    if (!query) return true
    return values.some(value => String(value ?? '').toLowerCase().includes(query))
  }

  function addGroup(title, items) {
    if (!items.length) return
    const section = document.createElement('section')
    section.className = 'expression-picker-group'
    const heading = document.createElement('h3')
    heading.textContent = title
    section.append(heading)
    for (const item of items) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'expression-picker-item'
      button.innerHTML = ''
      const token = document.createElement('code')
      token.textContent = item.token
      const meta = document.createElement('span')
      meta.textContent = item.preview || item.label || ''
      button.append(token, meta)
      if (item.usage) button.dataset.expressionFunction = item.name
      else wireDrag(button, item.token)
      button.onclick = () => {
        if (!current()) return
        if (!item.usage) insertAtCursor(state.field, item.token)
        else if (!applyFunction(state.field, item.usage)) {
          message?.('Put the cursor in a {{field}} first, then pick a function for it.', true)
          return
        }
        refreshPreview()
      }
      section.append(button)
    }
    groups.append(section)
  }

  function renderCatalog() {
    if (!groups) return
    groups.replaceChildren()
    const query = (search?.value ?? '').trim().toLowerCase()
    const catalog = state.catalog ?? { upstream_nodes: [], workspace_variables: [], trigger: [], input: [] }
    for (const node of catalog.upstream_nodes ?? []) {
      const items = (node.fields ?? [])
        .filter(field => matches(query, [node.id, node.label, field.token, field.path, field.preview]))
        .map(field => ({ token: field.token, preview: `${node.id} · ${field.preview}` }))
      addGroup(`Upstream · ${node.id}`, items)
    }
    addGroup(
      'Workspace Variables',
      (catalog.workspace_variables ?? [])
        .filter(item => matches(query, [item.key, item.token, item.preview]))
        .map(item => ({ token: item.token, preview: item.secret ? '***' : item.preview })),
    )
    addGroup(
      'Trigger / Input',
      [...(catalog.trigger ?? []), ...(catalog.input ?? [])]
        .filter(item => matches(query, [item.token, item.path, item.preview]))
        .map(item => ({ token: item.token, preview: item.preview })),
    )
    if (!groups.childElementCount) {
      const empty = document.createElement('p')
      empty.textContent = 'No matching tokens. Pin a node or run the workflow to populate upstream data.'
      groups.append(empty)
    }
    addGroup(
      'Date and time',
      (state.functions?.clock ?? [])
        .filter(name => matches(query, [name, 'now today date time clock']))
        .map(name => ({ token: `{{${name}}}`, preview: name === '$now' ? 'This instant, UTC' : 'Today, UTC' })),
    )
    // Functions change the field the cursor is in: {{input.name}} -> {{input.name | upper}}.
    const byGroup = new Map()
    for (const item of state.functions?.functions ?? []) {
      if (!matches(query, [item.name, item.group, item.about, 'function'])) continue
      byGroup.set(item.group, [...(byGroup.get(item.group) ?? []), { token: `| ${item.usage}`, preview: item.about, usage: item.usage, name: item.name }])
    }
    for (const [group, items] of byGroup) addGroup(`Functions · ${group}`, items)
  }

  async function openFor(field) {
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    if (!workflow || !node) {
      message?.('Select a node before mapping data.', true)
      return
    }
    clearDrag()
    state.field = field
    state.context = contextKey()
    state.catalog = null
    const generation = ++state.generation
    const stillCurrent = () => current() && state.generation === generation
    if (popover) popover.hidden = false
    if (search) search.value = ''
    if (groups) groups.textContent = 'Loading fields…'
    try {
      const catalog = await loadCatalog()
      if (!stillCurrent()) return
      state.catalog = catalog
      state.functions ??= await request('/api/expressions/functions', undefined, 'GET').catch(() => null)
      if (!stillCurrent()) return
      renderCatalog()
      await refreshPreview()
      if (stillCurrent()) search?.focus()
    } catch (error) {
      if (stillCurrent()) message?.(error.message, true)
    }
  }

  function attach() {
    for (const id of FIELD_IDS) {
      const field = byId(id)
      if (!field || field.dataset.expressionPicker === 'true') continue
      field.dataset.expressionPicker = 'true'
      field.addEventListener('dragover', event => {
        if (!canDrop(event, field)) return
        event.preventDefault()
        event.dataTransfer.dropEffect = 'copy'
        field.setAttribute('data-expression-drop', '')
      })
      field.addEventListener('dragleave', () => field.removeAttribute('data-expression-drop'))
      field.addEventListener('drop', event => {
        field.removeAttribute('data-expression-drop')
        if (!canDrop(event, field)) return
        event.preventDefault()
        const token = event.dataTransfer.getData(TOKEN_MIME)
        if (token !== state.drag.token) {
          clearDrag()
          return
        }
        // A different target appends instead of deleting an unrelated selection.
        const inPicker = current()
        const sameField = inPicker && field === state.field
        const start = sameField ? (field.selectionStart ?? field.value.length) : field.value.length
        const end = sameField ? (field.selectionEnd ?? field.value.length) : field.value.length
        if (field.maxLength >= 0 && field.value.length - (end - start) + token.length > field.maxLength) {
          message?.('The mapping token would exceed this field’s maximum length.', true)
          clearDrag()
          return
        }
        field.setSelectionRange(start, end)
        if (inPicker) state.field = field
        clearDrag()
        insertAtCursor(field, token)
        if (inPicker) refreshPreview()
      })
      const wrap = document.createElement('div')
      wrap.className = 'expression-field'
      field.parentNode?.insertBefore(wrap, field)
      wrap.append(field)
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'expression-map-btn'
      button.title = 'Map Data'
      button.setAttribute('aria-label', 'Map Data')
      button.textContent = '{x}'
      button.addEventListener('click', (event) => {
        event.preventDefault()
        openFor(field)
      })
      wrap.append(button)
    }
  }

  search?.addEventListener('input', renderCatalog)
  // The preview follows what is typed in the field while the picker is open for it.
  let typed = null
  document.addEventListener('input', (event) => {
    if (!state.field || event.target !== state.field) return
    clearTimeout(typed)
    typed = setTimeout(refreshPreview, 250)
  })
  byId('expression-picker-close')?.addEventListener('click', close)
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && popover && !popover.hidden) close()
  })

  return { attach, close, refreshPreview, loadCatalog, contextKey, wireDrag,
    canMapField: field => shown(field) && FIELD_IDS.includes(field.id) }
}
