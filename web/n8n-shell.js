import { FIELD_IDS } from './expression-picker.js'

const INPUT_TOKEN_MIME = 'application/x-reddington-input-token'
const MAX_INPUT_PREVIEW_ROWS = 250
const MAX_SAMPLE_TABLE_COLUMNS = 12
const PREVIEW_HINT = 'Result preview appears when a parameter uses {{ ... }}.'

const KIND_ICON = {
  trigger: '▶', manual: '▶', llm: '✦', agent: '☺', crew: '☰', router: '⇄', compare: '⚖',
  http: '↗', web_extract: '◉', media: '▣', notify: '⚑', mcp_pure: '⬡', mcp_tool: '⬡',
  data_table: '▦', knowledge: '⌘', memory: '✎', cache: '▤', set: '＝', transform: '⇄',
  code: '</>', condition: '?', switch: '⎇', loop: '↻', wait: '◷', join: '⊕', batch: '☰',
  subworkflow: '⧉', guardrail: '⛨', checkpoint: '⚑', human_input: '☺',
}

const KIND_COLOR = {
  trigger: '#3d7a6a', llm: '#3d6f8a', agent: '#6b4c9a', crew: '#0f766e', router: '#b45309',
  compare: '#c46b3a', http: '#0f766e', web_extract: '#1d4ed8', data_table: '#0f766e',
  knowledge: '#1d4ed8', memory: '#8a6a3d', cache: '#0f766e', set: '#5a7a4a',
  transform: '#a21caf', code: '#0f766e', condition: '#a67c4a', switch: '#8a4a3d',
  loop: '#4338ca', wait: '#6a5a8a', join: '#8a5a5a', batch: '#4a8a7a',
  subworkflow: '#3d6a8a', guardrail: '#0e7490', checkpoint: '#3d5a8a',
  human_input: '#be185d', media: '#0369a1', notify: '#c2410c', mcp_pure: '#8a4a6a',
}

const CATEGORY_COPY = {
  ai: ['AI & Agents', 'Models, agents, crews, routers, and arenas'],
  io: ['Triggers & I/O', 'Starts, HTTP, files, web extract, and alerts'],
  data: ['Data & Memory', 'Tables, knowledge, cache, transforms, and code'],
  flow: ['Flow & Control', 'Branches, loops, waits, joins, and batches'],
  safety: ['Safety & Ops', 'Guardrails, checkpoints, and human input'],
}

const byId = (id) => document.getElementById(id)

function clickId(id) {
  byId(id)?.click()
}

export function n8nShell({ request, getWorkflow, getSelected, getWorkspaceId, views, commit, message, runUpTo, closeMapper } = {}) {
  // Runs the selected node and what leads to it, and nothing after it.
  const runSelected = () => {
    const node = getSelected?.()
    if (node && runUpTo) runUpTo(node.id)
    else clickId('run')
  }
  document.body.classList.add('n8n-shell')
  const layout = byId('workspace')
  layout?.classList.add('n8n-layout')
  if (layout && !layout.dataset.panel) layout.dataset.panel = ''
  if (layout) layout.dataset.explorer = 'closed'

  const drawer = byId('node-drawer')
  const search = byId('node-palette-search')
  const overflow = byId('header-overflow-menu')
  const inspector = document.querySelector('.inspector')
  const logsBar = byId('canvas-logs-bar')
  const state = { connectFrom: null, pane: 'parameters', inputPane: 'schema' }
  let inputCatalog = null
  let inputDrag = null
  let previewPending = null
  let previewShown = null

  function setPanel(panel) {
    if (!layout) return
    const next = layout.dataset.panel === panel ? '' : panel
    layout.dataset.panel = next
    layout.dataset.explorer = next ? 'open' : 'closed'
    byId('toggle-explorer')?.setAttribute('aria-pressed', String(Boolean(next)))
    for (const button of document.querySelectorAll('[data-rail-panel]')) {
      button.setAttribute('aria-pressed', String(button.dataset.railPanel === next))
    }
    if (next === 'ai') clickExplorerTab('providers')
    if (next === 'data') clickExplorerTab('tables')
    if (next === 'credentials') clickExplorerTab('credentials')
    if (next === 'system') clickExplorerTab('audit')
    if (next === 'ops') {
      byId('runs')?.scrollIntoView({ block: 'nearest' })
    }
  }

  function clickExplorerTab(tab) {
    const match = [...document.querySelectorAll('#explorer-tabs button')].find(button =>
      (button.dataset.tab || button.textContent || '').toLowerCase().includes(tab)
      || button.textContent?.toLowerCase() === tab
    )
    match?.click()
  }

  function openDrawer(fromNodeId = null) {
    state.connectFrom = fromNodeId
    if (!drawer) return
    drawer.hidden = false
    drawer.dataset.open = 'true'
    search?.focus()
    search?.select()
    showCategories(!search?.value)
  }

  function closeDrawer() {
    if (!drawer) return
    drawer.dataset.open = 'false'
    drawer.hidden = true
    state.connectFrom = null
  }

  function showCategories(show) {
    const cats = byId('node-drawer-categories')
    const nodes = document.querySelector('.node-palette-nodes')
    if (cats) cats.hidden = !show
    if (nodes) nodes.hidden = Boolean(show)
  }

  function openEditor() {
    if (!inspector) return
    inspector.hidden = false
    inspector.dataset.open = 'true'
    closeMapper?.()
    clearExpressionPreview()
    clearInputDrag()
    lastField = null
    inputCatalog = null
    byId('node-editor-input-search').value = ''
    selectInputPane('schema')
    refreshEditorPanes()
  }

  // Leaving the node editor keeps what was typed in it. A field that cannot be
  // stored keeps the editor open, with the reason in the status line.
  function closeEditor() {
    if (!inspector || inspector.dataset.open !== 'true') return true
    try {
      commit?.()
    } catch (error) {
      message?.(error.message, true)
      return false
    }
    inspector.dataset.open = 'false'
    closeMapper?.()
    clearExpressionPreview()
    clearInputDrag()
    lastField = null
    inputCatalog = null
    byId('node-editor-input-fields')?.replaceChildren()
    return true
  }

  function selectedGraphNode() {
    return document.querySelector('.graph-node[data-primary-selected="true"]')
  }

  function inputContext() {
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    const workspace = getWorkspaceId?.() ?? 'default'
    return workflow?.id && node?.id ? JSON.stringify([workflow.id, node.id, workspace]) : null
  }

  function inputCatalogCurrent(view) {
    return inputCatalog === view && inspector?.dataset.open === 'true' && view.key === inputContext()
  }

  function inputReferenceButton(item, view) {
    const button = document.createElement('button')
    button.type = 'button'
    button.className = 'expression-pill'
    button.textContent = `T  ${item.label}`
    button.title = item.token
    if (item.real) {
      button.dataset.inputToken = item.token
      button.draggable = true
      button.addEventListener('dragstart', event => {
        if (!inputCatalogCurrent(view) || !button.isConnected || !event.dataTransfer) {
          event.preventDefault()
          return
        }
        clearInputDrag()
        inputDrag = { view, button, token: item.token, field: lastField, target: null }
        event.dataTransfer.setData(INPUT_TOKEN_MIME, item.token)
        event.dataTransfer.effectAllowed = 'copy'
      })
      button.addEventListener('dragend', clearInputDrag)
    }
    button.addEventListener('click', () => {
      if (inputCatalogCurrent(view) && button.isConnected) insertExpression(item.token)
    })
    return button
  }

  function matchingInputFields(items, query) {
    const seen = new Set()
    return items.filter(item => {
      if (seen.has(item.token) || ![item.label, item.token].some(text => text.toLowerCase().includes(query))) return false
      seen.add(item.token)
      return true
    })
  }

  function selectInputPane(pane) {
    if (!['schema', 'table', 'json', 'sample'].includes(pane)) return
    if (state.inputPane !== pane && inputCatalog) inputCatalog.sampleState = null
    state.inputPane = pane
    byId('node-editor-input-search-label')?.toggleAttribute('hidden', pane === 'sample')
    for (const tab of document.querySelectorAll('[data-input-tab]')) {
      tab.setAttribute('aria-pressed', String(tab.dataset.inputTab === pane))
    }
    renderInputFields()
  }

  // Samples are opt-in and scoped to one source. In-flight work cannot
  // repopulate another node, workspace, source selection or catalog tab.
  async function loadInputSample(view) {
    const source = view.sampleSource ?? ''
    const [workflowId, nodeId, workspace] = JSON.parse(view.key)
    const ticket = { source, loading: true }
    view.sampleState = ticket
    renderInputFields()
    try {
      const query = new URLSearchParams({ workspace_id: workspace })
      if (source) query.set('source_node', source)
      const path = `/api/workflows/${encodeURIComponent(workflowId)}/nodes/${encodeURIComponent(nodeId)}/upstream-sample?${query}`
      const result = await request(path, undefined, 'GET')
      if (!inputCatalogCurrent(view) || state.inputPane !== 'sample' || view.sampleState !== ticket) return
      if (result.workflow_id !== workflowId || result.node_id !== nodeId || result.workspace_id !== workspace ||
          result.source_node !== (source || null)) {
        ticket.error = 'Sample context changed. Reopen the source.'
      } else {
        ticket.result = result
      }
    } catch {
      if (!inputCatalogCurrent(view) || state.inputPane !== 'sample' || view.sampleState !== ticket) return
      ticket.error = 'Recorded sample unavailable.'
    }
    ticket.loading = false
    renderInputFields()
  }

  function renderInputSample(host, view) {
    if (!view.sampleSources) return
    const label = document.createElement('label')
    label.textContent = 'Recorded source'
    const select = document.createElement('select')
    select.id = 'node-editor-sample-source'
    select.setAttribute('aria-label', 'Recorded source')
    for (const [id, name] of [['', 'Trigger input'], ...view.sampleSources.map(id => [id, id + ' output'])]) {
      const option = document.createElement('option')
      option.value = id
      option.textContent = name
      select.append(option)
    }
    select.value = view.sampleSource ?? ''
    select.addEventListener('change', () => {
      if (!inputCatalogCurrent(view) || state.inputPane !== 'sample') return
      view.sampleSource = select.value
      view.sampleState = null
      loadInputSample(view)
    })
    label.append(select)
    host.append(label)
    const info = document.createElement('p')
    info.className = 'explorer-empty'
    const current = view.sampleState
    const result = current?.result
    if (current?.loading || !current) {
      info.textContent = 'Loading recorded sample…'
    } else if (current.error) {
      info.textContent = current.error
    } else if (!result || result.source === 'none') {
      info.textContent = 'No recorded data for this source.'
    } else {
      info.textContent = (result.source === 'pinned' ? 'Pinned' : 'Recorded (may be from an earlier run)') +
        ' bounded sample — not the raw payload.' + (result.redacted ? ' Sensitive fields masked or omitted.' : '') +
        (result.truncated ? ' Sample truncated.' : '')
      host.append(info)
      renderSampleData(host, view, current, result.sample)
      return
    }
    host.append(info)
    if (!current) loadInputSample(view)
  }

  function renderSampleData(host, view, ticket, sample) {
    // Only use the typed projection already returned by the sample endpoint;
    // changing its presentation never fetches a less-redacted payload.
    const lists = Object.entries(sample ?? {}).filter(([, value]) =>
      Array.isArray(value) && value.length > 0 && value.every(row => row && typeof row === 'object' && !Array.isArray(row)))
    let chosen = null
    if (lists.length) {
      const label = document.createElement('label')
      label.textContent = 'Display'
      const select = document.createElement('select')
      select.id = 'node-editor-sample-display'
      select.setAttribute('aria-label', 'Sample display')
      const options = [['', 'JSON'], ...lists.map(([key], index) => [String(index), 'Table · ' + (key || '(empty key)')])]
      for (const [value, name] of options) {
        const option = document.createElement('option')
        option.value = value
        option.textContent = name
        select.append(option)
      }
      select.value = ticket.tableIndex ?? ''
      if (select.value !== '') chosen = lists[Number(select.value)]?.[1] ?? null
      select.addEventListener('change', () => {
        if (!inputCatalogCurrent(view) || state.inputPane !== 'sample' || view.sampleState !== ticket) return
        ticket.tableIndex = select.value
        renderInputFields()
      })
      label.append(select)
      host.append(label)
    }
    if (!chosen) {
      const pre = document.createElement('pre')
      pre.className = 'input-catalog-json'
      pre.dataset.inputSample = 'true'
      pre.textContent = JSON.stringify(sample, null, 2)
      host.append(pre)
      return
    }
    const allColumns = [...new Set(chosen.flatMap(row => Object.keys(row)))]
    const columns = allColumns.slice(0, MAX_SAMPLE_TABLE_COLUMNS)
    const note = document.createElement('p')
    note.className = 'explorer-empty'
    note.textContent = `${chosen.length} sampled records.` + (columns.length < allColumns.length
      ? ` Showing first ${columns.length} of ${allColumns.length} fields; choose JSON for the rest.` : '')
    host.append(note)
    if (!columns.length) return
    const wrapper = document.createElement('div')
    wrapper.className = 'input-sample-table-wrap'
    const table = document.createElement('table')
    table.className = 'input-catalog-table input-sample-table'
    table.dataset.inputSampleTable = 'true'
    const headings = table.createTHead().insertRow()
    for (const key of columns) {
      const th = document.createElement('th')
      th.scope = 'col'
      th.textContent = key || '(empty key)'
      headings.append(th)
    }
    const body = table.createTBody()
    for (const row of chosen) {
      const tr = body.insertRow()
      for (const key of columns) {
        const cell = tr.insertCell()
        if (Object.hasOwn(row, key)) {
          cell.textContent = JSON.stringify(row[key])
        } else {
          cell.textContent = '—'
          cell.title = 'Field absent'
        }
      }
    }
    wrapper.append(table)
    host.append(wrapper)
  }

  function renderInputPreview(host, view, query) {
    const matches = matchingInputFields(view.fields, query)
    if (!matches.length) return
    const rows = matches.slice(0, MAX_INPUT_PREVIEW_ROWS)
    const note = document.createElement('p')
    note.className = 'explorer-empty'
    note.textContent = (state.inputPane === 'table'
      ? 'Field previews, not full input data.'
      : 'JSON field catalog, not the original payload.')
      + (matches.length > rows.length ? ' Showing first ' + rows.length + ' of ' + matches.length + ' matches; narrow your search.' : '')
    host.append(note)
    if (state.inputPane === 'json') {
      const pre = document.createElement('pre')
      pre.className = 'input-catalog-json'
      pre.textContent = JSON.stringify(rows.map(item => ({
        reference: item.token,
        preview: item.preview || null,
      })), null, 2)
      host.append(pre)
      return
    }
    const table = document.createElement('table')
    table.className = 'input-catalog-table'
    const headings = table.createTHead().insertRow()
    for (const label of ['Reference', 'Preview']) {
      const th = document.createElement('th')
      th.scope = 'col'
      th.textContent = label
      headings.append(th)
    }
    const body = table.createTBody()
    for (const item of rows) {
      const row = body.insertRow()
      row.insertCell().append(inputReferenceButton(item, view))
      row.insertCell().textContent = item.preview || '—'
    }
    host.append(table)
  }

  function renderInputFields() {
    const host = byId('node-editor-input-fields')
    const view = inputCatalog
    if (!host || !view || !inputCatalogCurrent(view)) return
    const query = (byId('node-editor-input-search')?.value ?? '').trim().toLowerCase()
    clearInputDrag()
    host.replaceChildren()
    if (state.inputPane === 'schema') {
      for (const item of matchingInputFields([...view.shortcuts, ...view.fields], query)) {
        host.append(inputReferenceButton(item, view))
      }
    } else if (state.inputPane === 'sample') {
      renderInputSample(host, view)
    } else {
      renderInputPreview(host, view, query)
    }
    if (view.status || !host.childElementCount) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = view.status || 'No matching input fields.'
      host.append(empty)
    }
  }

  async function refreshInputFields(workflow, node) {
    const key = inputContext()
    if (!key) {
      inputCatalog = null
      byId('node-editor-input-fields')?.replaceChildren()
      return
    }
    if (inputCatalog?.key === key) return
    const workspace = getWorkspaceId?.() ?? 'default'
    // Keep the previous context shortcuts reachable while real fields load.
    const shortcuts = [
      { label: 'Variables and context', token: '{{vars.}}' },
      { label: 'input', token: '{{input}}' },
    ]
    for (const edge of (workflow?.edges ?? []).filter(edge => edge.to === node.id)) {
      shortcuts.push({ label: `${edge.from} output`, token: `{{nodes.${edge.from}}}` })
    }
    const view = { key, shortcuts, fields: [], status: 'Loading input fields…' }
    inputCatalog = view
    renderInputFields()
    try {
      const path = `/api/workflows/${encodeURIComponent(workflow.id)}/nodes/${encodeURIComponent(node.id)}/upstream-fields?workspace_id=${encodeURIComponent(workspace)}`
      const catalog = await request(path, undefined, 'GET')
      if (!inputCatalogCurrent(view)) return
      if (catalog.workflow_id !== workflow.id || catalog.node_id !== node.id || catalog.workspace_id !== workspace) {
        view.status = 'Input field context changed. Reopen the node.'
      } else {
        const fields = []
        view.sampleSources = (catalog.upstream_nodes ?? []).map(node => node.id)
          .filter(id => typeof id === 'string' && /^[A-Za-z0-9_-]{1,64}$/.test(id))
        for (const upstream of catalog.upstream_nodes ?? []) {
          fields.push(...(upstream.fields ?? []).filter(field => typeof field.token === 'string' && field.token.startsWith('{{$node.')))
        }
        fields.push(...(catalog.trigger ?? []), ...(catalog.input ?? []))
        view.fields = fields
          .filter(field => typeof field.token === 'string' && /^\{\{(?:\$node|input|trigger)(?:\.[A-Za-z0-9_-]+)*\}\}$/.test(field.token))
          .map(field => ({
            label: field.token, token: field.token, real: true,
            preview: typeof field.preview === 'string' ? field.preview.slice(0, 320) : '',
          }))
        view.status = view.fields.length ? '' : 'Run the workflow or pin upstream data to populate fields.'
      }
    } catch {
      if (!inputCatalogCurrent(view)) return
      view.status = 'Saved input fields unavailable. Save the node and reopen to refresh.'
    }
    if (inputCatalogCurrent(view)) renderInputFields()
  }

  async function refreshEditorPanes() {
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    const inputHost = byId('node-editor-input-fields')
    const outputHost = byId('node-editor-output-body')
    const title = byId('node-editor-center-title')
    if (title) title.textContent = node?.id ? `${node.id} · ${node.kind}` : 'Node'
    if (inputHost) refreshInputFields(workflow, node)
    if (outputHost) {
      const result = byId('result')?.textContent?.trim()
      if (result && !result.startsWith('Select a run')) {
        outputHost.textContent = result
      } else {
        outputHost.textContent = 'Execute this node to view data or set mock data'
      }
    }
    await previewActiveExpression()
  }

  // Clicking a pill takes the focus away from the field it is meant for, so the
  // last field that had it is remembered. A hidden field is never the target.
  let lastField = null
  const shown = (field) => Boolean(field?.isConnected && !field.disabled && field.getClientRects().length)

  function activeField() {
    const pane = document.querySelector('.node-editor-pane[data-pane="center"]')
    const focused = pane?.querySelector('textarea:focus, input:focus')
    if (focused) return focused
    if (shown(lastField) && pane?.contains(lastField)) return lastField
    return [...(pane?.querySelectorAll('textarea, input[type="text"], input:not([type])') ?? [])].find(shown) ?? null
  }

  function clearInputDrag() {
    inputDrag?.target?.removeAttribute('data-expression-drop')
    inputDrag = null
  }

  function inputDropField(event) {
    const field = event.target
    if (!inputDrag || !inputCatalogCurrent(inputDrag.view) || !inputDrag.button.isConnected ||
        !FIELD_IDS.includes(field?.id) || !shown(field) || field.readOnly ||
        field.selectionStart === null || field.selectionStart === undefined ||
        !Array.from(event.dataTransfer?.types ?? []).includes(INPUT_TOKEN_MIME)) return null
    return field
  }

  function insertExpression(token, field = activeField()) {
    if (!field) return
    const start = field.selectionStart ?? field.value.length
    const end = field.selectionEnd ?? field.value.length
    field.value = `${field.value.slice(0, start)}${token}${field.value.slice(end)}`
    field.dispatchEvent(new Event('input', { bubbles: true }))
    field.dispatchEvent(new Event('change', { bubbles: true }))
    field.focus()
    try { field.setSelectionRange(start + token.length, start + token.length) } catch { /* not a text field */ }
    previewActiveExpression()
  }

  function clearExpressionPreview() {
    previewPending = null
    previewShown = null
    const preview = byId('node-editor-expression-preview')
    if (preview) preview.textContent = PREVIEW_HINT
  }

  function samePreview(left, right) {
    return left?.key === right.key && left.field === right.field && left.template === right.template
  }

  async function previewActiveExpression() {
    const preview = byId('node-editor-expression-preview')
    const field = activeField()
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    const key = inputContext()
    if (!preview) return
    if (inspector?.dataset.open !== 'true' || !key || !field ||
        !String(field.value || '').includes('{{')) {
      clearExpressionPreview()
      return
    }
    const view = { key, field, template: field.value }
    if (samePreview(previewPending, view)) return
    if (!samePreview(previewShown, view)) {
      previewShown = view
      preview.textContent = 'Loading expression preview…'
    }
    previewPending = view
    const current = () => previewPending === view && inspector?.dataset.open === 'true' &&
      inputContext() === view.key && field.isConnected && activeField() === field &&
      field.value === view.template
    try {
      const result = await request?.('/api/expressions/preview', {
        template: view.template,
        workflow_id: workflow.id,
        node_id: node?.id,
        workspace_id: getWorkspaceId?.() ?? 'default',
      })
      if (current()) preview.textContent = result?.rendered || 'Preview appears here.'
    } catch (error) {
      if (current()) preview.textContent = error.message
    } finally {
      if (previewPending === view) previewPending = null
    }
  }

  function enhanceNodes() {
    const workflow = getWorkflow?.()
    const outgoing = new Set((workflow?.edges ?? []).map(edge => edge.from))
    for (const element of document.querySelectorAll('.graph-node')) {
      if (element.dataset.n8nEnhanced === 'true') continue
      element.dataset.n8nEnhanced = 'true'
      const kind = element.dataset.kind || 'set'
      const icon = document.createElement('span')
      icon.className = 'node-icon-badge'
      icon.textContent = KIND_ICON[kind] || '●'
      icon.style.background = KIND_COLOR[kind] || '#6b7280'
      element.prepend(icon)

      const actions = document.createElement('span')
      actions.className = 'node-hover-actions'
      for (const [label, title, handler] of [
        ['▶', 'Run up to this node', runSelected],
        ['📌', 'Pin output', () => clickId('pin-enabled')],
        ['⏻', 'Deactivate or activate', () => clickId('node-deactivated')],
        ['⌫', 'Delete', () => clickId('remove-node')],
      ]) {
        const button = document.createElement('button')
        button.type = 'button'
        button.title = title
        button.textContent = label
        button.addEventListener('click', (event) => {
          event.preventDefault()
          event.stopPropagation()
          // The buttons of the node editor act on the selected node: select this one first,
          // and do nothing when the selection could not move (a field of the other node is invalid).
          element.click()
          if (getSelected?.()?.id !== element.dataset.node) return
          handler()
        })
        actions.append(button)
      }
      element.append(actions)

      if (element.classList.contains('run-ok') || element.classList.contains('run-error')) {
        const badge = document.createElement('span')
        badge.className = 'node-status-badge'
        badge.textContent = element.classList.contains('run-ok') ? '✓' : '✗'
        element.append(badge)
      }

      if (!outgoing.has(element.dataset.node)) {
        const add = document.createElement('button')
        add.type = 'button'
        add.className = 'node-leaf-add'
        add.title = 'What happens next?'
        add.textContent = '+'
        add.addEventListener('click', (event) => {
          event.preventDefault()
          event.stopPropagation()
          const nodeId = element.dataset.node
          element.click()
          openDrawer(nodeId)
        })
        element.append(add)
      }

      element.addEventListener('dblclick', (event) => {
        if (event.shiftKey || event.metaKey || event.ctrlKey) return
        event.preventDefault()
        openEditor()
      })
    }
  }

  function bind() {
    // Primary rail overlays belong to the current view. Do not reset forms or
    // close separately opened manager drawers on a view transition.
    views?.onChange?.(() => setPanel(''))
    byId('rail-create')?.addEventListener('click', () => clickId('new'))
    for (const button of document.querySelectorAll('[data-rail-panel]')) {
      button.addEventListener('click', () => setPanel(button.dataset.railPanel))
    }
    byId('rail-collapse')?.addEventListener('click', () => {
      const rail = byId('studio-rail')
      if (!rail) return
      rail.dataset.collapsed = rail.dataset.collapsed === 'true' ? 'false' : 'true'
    })
    byId('canvas-add-node')?.addEventListener('click', () => openDrawer(getSelected?.()?.id ?? null))
    byId('canvas-search')?.addEventListener('click', () => clickId('command-palette-trigger'))
    byId('canvas-add-note')?.addEventListener('click', () => clickId('add-sticky-note'))
    byId('canvas-add-group')?.addEventListener('click', () => clickId('add-group-frame'))
    byId('node-drawer-close')?.addEventListener('click', closeDrawer)
    byId('header-overflow-toggle')?.addEventListener('click', () => {
      if (!overflow) return
      overflow.dataset.open = overflow.dataset.open === 'true' ? 'false' : 'true'
    })
    byId('node-editor-back')?.addEventListener('click', closeEditor)
    byId('node-editor-open')?.addEventListener('click', openEditor)
    byId('node-editor-execute-step')?.addEventListener('click', runSelected)
    byId('logs-toggle')?.addEventListener('click', () => {
      const open = logsBar?.dataset.open === 'true'
      if (logsBar) logsBar.dataset.open = open ? 'false' : 'true'
      document.body.classList.toggle('logs-open', !open)
      syncLogs()
    })
    byId('logs-clear')?.addEventListener('click', () => clickId('clear-run-overlay'))
    byId('header-executions')?.addEventListener('click', () => {
      views?.apply?.('canvas')
      setPanel('ops')
      if (logsBar) logsBar.dataset.open = 'true'
      document.body.classList.add('logs-open')
      syncLogs()
    })
    byId('header-arena')?.addEventListener('click', () => clickId('model-arena-open'))
    byId('minimap-toggle')?.addEventListener('click', () => {
      const minimap = byId('canvas-minimap')
      if (minimap) minimap.hidden = !minimap.hidden
    })

    for (const button of document.querySelectorAll('#node-drawer-categories [data-palette-category]')) {
      button.addEventListener('click', () => {
        const category = button.dataset.paletteCategory
        document.querySelector(`.node-palette-categories [data-palette-category="${category}"]`)?.click()
        showCategories(false)
      })
    }

    search?.addEventListener('input', () => {
      showCategories(!search.value.trim())
    })
    search?.addEventListener('focus', () => {
      showCategories(false)
    })

    document.querySelector('.node-palette-nodes')?.addEventListener('click', (event) => {
      const button = event.target.closest('button[data-kind]')
      if (!button) return
      closeDrawer()
    })

    document.getElementById('nodes')?.addEventListener('click', (event) => {
      const node = event.target.closest('.graph-node')
      if (!node || event.target.closest('.node-leaf-add, .node-hover-actions')) return
      requestAnimationFrame(() => {
        if (event.detail >= 2 && !event.shiftKey && !event.metaKey && !event.ctrlKey) openEditor()
      })
    })

    document.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        closeDrawer()
        if (overflow) overflow.dataset.open = 'false'
      }
      if (event.key === '/' && drawer?.dataset.open === 'true') {
        search?.focus()
      }
    })

    document.addEventListener('click', (event) => {
      if (!overflow || overflow.dataset.open !== 'true') return
      if (event.target.closest('#header-overflow-menu, #header-overflow-toggle')) return
      overflow.dataset.open = 'false'
    })

    inspector?.addEventListener('focusin', (event) => {
      if (event.target.matches?.('textarea, input[type="text"], input:not([type])')) lastField = event.target
    })
    // The node editor covers the canvas: whatever the header or the rail opens goes
    // behind it, so opening one of them leaves the editor first.
    for (const host of [document.querySelector('.n8n-header'), byId('studio-rail')]) {
      host?.addEventListener('click', (event) => {
        if (!event.target.closest('button, a') || event.target.closest('#header-overflow-toggle, #save')) return
        if (inspector?.dataset.open === 'true' && !closeEditor()) {
          event.preventDefault()
          event.stopPropagation()
        }
      }, true)
    }

    const observer = new MutationObserver(() => enhanceNodes())
    const graph = byId('nodes')
    if (graph) observer.observe(graph, { childList: true })
    enhanceNodes()

    for (const tab of document.querySelectorAll('[data-node-editor-tab]')) {
      tab.addEventListener('click', () => {
        state.pane = tab.dataset.nodeEditorTab
        for (const other of document.querySelectorAll('[data-node-editor-tab]')) {
          other.setAttribute('aria-pressed', String(other === tab))
        }
        byId('node-editor-parameters')?.toggleAttribute('hidden', state.pane !== 'parameters')
        byId('node-editor-settings')?.toggleAttribute('hidden', state.pane !== 'settings')
      })
    }
    for (const tab of document.querySelectorAll('[data-input-tab]')) {
      tab.addEventListener('click', () => selectInputPane(tab.dataset.inputTab))
    }

    byId('node-editor-input-search')?.addEventListener('input', renderInputFields)
    const parameters = document.querySelector('.node-editor-pane[data-pane="center"]')
    parameters?.addEventListener('input', () => {
      previewActiveExpression()
    })
    parameters?.addEventListener('dragover', event => {
      const field = inputDropField(event)
      if (!field) return
      event.preventDefault()
      event.dataTransfer.dropEffect = 'copy'
      if (inputDrag.target !== field) inputDrag.target?.removeAttribute('data-expression-drop')
      inputDrag.target = field
      field.setAttribute('data-expression-drop', '')
    })
    parameters?.addEventListener('dragleave', event => {
      if (inputDrag?.target === event.target) {
        inputDrag.target.removeAttribute('data-expression-drop')
        inputDrag.target = null
      }
    })
    parameters?.addEventListener('drop', event => {
      const field = inputDropField(event)
      if (!field) {
        clearInputDrag()
        return
      }
      event.preventDefault()
      const token = event.dataTransfer.getData(INPUT_TOKEN_MIME)
      if (token !== inputDrag.token) {
        clearInputDrag()
        return
      }
      const sameField = inputDrag.field === field
      const start = sameField ? field.selectionStart : field.value.length
      const end = sameField ? field.selectionEnd : field.value.length
      clearInputDrag()
      if (field.maxLength >= 0 && field.value.length - (end - start) + token.length > field.maxLength) {
        message?.('The mapping token would exceed this field’s maximum length.', true)
        return
      }
      field.setSelectionRange(start, end)
      insertExpression(token, field)
    })
  }

  function syncLogs() {
    const host = byId('canvas-logs-body')
    if (!host) return
    const events = byId('events')?.innerText?.trim()
    const result = byId('result')?.innerText?.trim()
    const runState = byId('run-state')?.textContent?.trim()
    host.textContent = [runState, events, result].filter(Boolean).join('\n\n') || 'No execution logs yet.'
  }

  function syncBreadcrumb() {
    const workspace = byId('workspace-switcher')
    const crumb = byId('n8n-workspace-label')
    if (crumb && workspace) {
      crumb.textContent = workspace.selectedOptions[0]?.textContent || 'Default'
    }
  }

  bind()
  byId('workspace-switcher')?.addEventListener('change', syncBreadcrumb)
  setInterval(() => {
    syncBreadcrumb()
    if (document.body.classList.contains('logs-open')) syncLogs()
    enhanceNodes()
    if (inspector?.dataset.open === 'true') refreshEditorPanes()
  }, 1200)

  if (drawer) drawer.hidden = true
  if (inspector) {
    inspector.hidden = false
    inspector.dataset.open = 'false'
  }
  showCategories(true)

  return { openDrawer, closeDrawer, openEditor, closeEditor, setPanel }
}
