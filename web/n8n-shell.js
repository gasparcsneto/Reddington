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

export function n8nShell({ request, getMapper, getWorkflow, getSelected, getWorkspaceId, views, commit, message, runUpTo } = {}) {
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
  const state = { connectFrom: null, pane: 'parameters', inputTab: 'schema', inputCatalog: null, previewRequest: null }

  function setPanel(panel) {
    if (!layout) return
    const next = layout.dataset.panel === panel ? '' : panel
    layout.dataset.panel = next
    layout.dataset.explorer = next ? 'open' : 'closed'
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
    state.inputCatalog = null
    state.previewRequest = null
    lastField = null
    byId('node-editor-input-search').value = ''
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
    state.inputCatalog = null
    state.previewRequest = null
    lastField = null
    byId('node-editor-input-fields')?.replaceChildren()
    return true
  }

  function selectedGraphNode() {
    return document.querySelector('.graph-node[data-primary-selected="true"]')
  }

  function catalogCurrent(catalog) {
    return inspector?.dataset.open === 'true' && state.inputCatalog === catalog &&
      catalog?.key === getMapper?.()?.contextKey()
  }

  async function loadInputFields() {
    const mapper = getMapper?.()
    const key = mapper?.contextKey()
    if (!key || state.inputCatalog?.key === key) return
    const catalog = { key, data: null, status: 'Loading input fields…' }
    state.inputCatalog = catalog
    renderInputFields()
    try {
      const data = await mapper.loadCatalog()
      if (!catalogCurrent(catalog)) return
      catalog.data = data
      catalog.status = 'Run the workflow or pin an upstream output to see fields.'
    } catch {
      if (!catalogCurrent(catalog)) return
      catalog.status = 'Input fields are unavailable. Save a revision with this node to inspect it.'
    }
    renderInputFields()
  }

  function catalogRows(data) {
    const rows = new Map()
    for (const field of data?.input ?? []) {
      if (field.path.startsWith('input.')) rows.set(field.token, field)
    }
    for (const node of data?.upstream_nodes ?? []) {
      for (const field of node.fields) {
        if (field.token.startsWith('{{$node.')) rows.set(field.token, field)
      }
    }
    const query = byId('node-editor-input-search')?.value.trim().toLowerCase()
    return [...rows.values()].filter(field => !query || field.path.toLowerCase().includes(query))
  }

  function renderInputFields() {
    const host = byId('node-editor-input-fields')
    const catalog = state.inputCatalog
    if (!host || !catalogCurrent(catalog)) return
    host.replaceChildren()
    const rows = catalogRows(catalog.data)
    if (!rows.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = catalog.data && byId('node-editor-input-search')?.value.trim()
        ? 'No matching input fields.' : catalog.status
      host.append(empty)
      return
    }
    if (state.inputTab === 'json') {
      const sample = document.createElement('pre')
      sample.textContent = JSON.stringify(Object.fromEntries(rows.map(field => [field.path, field.preview])), null, 2)
      host.append(sample)
      return
    }
    let body = host
    if (state.inputTab === 'table') {
      const table = document.createElement('table')
      table.className = 'input-catalog-table'
      const headings = table.createTHead().insertRow()
      for (const text of ['Field', 'Preview']) {
        const column = document.createElement('th')
        column.scope = 'col'
        column.textContent = text
        headings.append(column)
      }
      body = table.createTBody()
      host.append(table)
    }
    for (const field of rows) {
      const masked = field.preview === '***'
      const label = document.createElement(masked ? 'span' : 'button')
      label.className = 'expression-pill'
      label.textContent = field.path
      if (!masked) {
        label.type = 'button'
        label.dataset.inputToken = field.token
        getMapper?.()?.wireDrag(label, field.token, () => catalogCurrent(catalog))
        label.addEventListener('click', () => {
          if (catalogCurrent(catalog) && label.isConnected) insertExpression(field.token)
        })
      }
      if (state.inputTab === 'table') {
        const row = body.insertRow()
        row.insertCell().append(label)
        row.insertCell().textContent = field.preview
      } else body.append(label)
    }
  }

  async function refreshEditorPanes() {
    const node = getSelected?.()
    const outputHost = byId('node-editor-output-body')
    const title = byId('node-editor-center-title')
    if (title) title.textContent = node?.id ? `${node.id} · ${node.kind}` : 'Node'
    if (outputHost) {
      const result = byId('result')?.textContent?.trim()
      if (result && !result.startsWith('Select a run')) {
        outputHost.textContent = result
      } else {
        outputHost.textContent = 'Execute this node to view data or set mock data'
      }
    }
    await Promise.all([loadInputFields(), previewActiveExpression()])
  }

  // Clicking a pill takes the focus away from the field it is meant for, so the
  // last field that had it is remembered. A hidden field is never the target.
  let lastField = null

  function activeField() {
    const pane = document.querySelector('.node-editor-pane[data-pane="center"]')
    const focused = pane?.querySelector('textarea:focus, input:focus')
    const mapper = getMapper?.()
    if (mapper?.canMapField(focused)) return focused
    if (pane?.contains(lastField) && mapper?.canMapField(lastField)) return lastField
    return null
  }

  function insertExpression(token) {
    const field = activeField()
    if (!field) {
      message?.('Select a mapping field before inserting a reference.', true)
      return
    }
    const start = field.selectionStart ?? field.value.length
    const end = field.selectionEnd ?? field.value.length
    if (field.maxLength >= 0 && field.value.length - (end - start) + token.length > field.maxLength) {
      message?.('The reference exceeds this field’s maximum length.', true)
      return
    }
    field.value = `${field.value.slice(0, start)}${token}${field.value.slice(end)}`
    field.dispatchEvent(new Event('input', { bubbles: true }))
    field.dispatchEvent(new Event('change', { bubbles: true }))
    field.focus()
    try { field.setSelectionRange(start + token.length, start + token.length) } catch { /* not a text field */ }
    previewActiveExpression()
  }

  async function previewActiveExpression() {
    const preview = byId('node-editor-expression-preview')
    const field = activeField()
    const workflow = getWorkflow?.()
    const node = getSelected?.()
    const context = getMapper?.()?.contextKey()
    if (!preview) return
    if (!field || !workflow || !context || inspector?.dataset.open !== 'true' || !field.value.includes('{{')) {
      state.previewRequest = null
      preview.textContent = 'Result preview appears when a parameter uses {{ ... }}.'
      return
    }
    const template = field.value
    const key = JSON.stringify([context, field.id, template])
    if (state.previewRequest?.key === key) return
    const pending = { key }
    state.previewRequest = pending
    preview.textContent = 'Rendering preview…'
    const current = () => state.previewRequest === pending && inspector?.dataset.open === 'true' &&
      getMapper?.()?.contextKey() === context && activeField() === field && field.value === template
    try {
      const result = await request?.('/api/expressions/preview', {
        template,
        workflow_id: workflow.id,
        node_id: node?.id,
        workspace_id: getWorkspaceId?.() ?? 'default',
      })
      if (current()) preview.textContent = result?.rendered || 'Preview appears here.'
    } catch {
      if (current()) preview.textContent = 'Preview is unavailable for this field.'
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
      if (event.target.closest('#header-overflow-toggle')) return
      if (event.target.closest('#header-overflow-menu') && !event.target.closest('#triggers-history-open')) return
      overflow.dataset.open = 'false'
    })

    inspector?.addEventListener('focusin', (event) => {
      if (getMapper?.()?.canMapField(event.target)) lastField = event.target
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
      tab.addEventListener('click', () => {
        state.inputTab = tab.dataset.inputTab
        for (const other of document.querySelectorAll('[data-input-tab]')) {
          other.setAttribute('aria-pressed', String(other === tab))
        }
        renderInputFields()
      })
    }
    byId('node-editor-input-search')?.addEventListener('input', renderInputFields)

    document.querySelector('.node-editor-pane[data-pane="center"]')?.addEventListener('input', () => {
      previewActiveExpression()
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
