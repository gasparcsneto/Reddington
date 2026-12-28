const NODE_KINDS = [
  { kind: 'trigger', title: 'Trigger', hint: 'Manual, schedule, or webhook start' },
  { kind: 'memory', title: 'Memory', hint: 'Read, write, or search workspace notes' },
  { kind: 'llm', title: 'LLM model', hint: 'Call a registered provider' },
  { kind: 'agent', title: 'Agent', hint: 'Delegate to an agent profile' },
  { kind: 'compare', title: 'Compare / Arena', hint: 'Fan a prompt across candidates' },
  { kind: 'http', title: 'HTTP request', hint: 'Call an HTTP endpoint with env-only auth' },
  { kind: 'transform', title: 'Transform', hint: 'Pick, rename, template, filter or merge JSON; sort, limit, dedupe, summarize, split, join or compare lists; dates; hash, HMAC, base64, uuid; stop with an error; answer a webhook' },
  { kind: 'knowledge', title: 'Knowledge', hint: 'Search or ingest workspace documents' },
  { kind: 'crew', title: 'Crew', hint: 'Orchestrate a sequential, parallel, or debate agent team' },
  { kind: 'router', title: 'Router', hint: 'Route across standard, abliterated, local, and cloud models' },
  { kind: 'human_input', title: 'Human input', hint: 'Pause for a form and approval gate' },
  { kind: 'code', title: 'Code', hint: 'Run a sandboxed Python snippet' },
  { kind: 'loop', title: 'Loop', hint: 'For-each / map over items' },
  { kind: 'guardrail', title: 'Guardrail', hint: 'Policy and PII filter' },
  { kind: 'media', title: 'Media / File', hint: 'Extract documents, tables, and vision payloads' },
  { kind: 'notify', title: 'Notify / Alert', hint: 'Deliver in-app, Slack, Discord, Telegram, or webhook alerts' },
  { kind: 'cache', title: 'Cache / TTL', hint: 'Get, set, or invalidate a workspace SQLite TTL cache' },
  { kind: 'web_extract', title: 'Web Extract', hint: 'Read a URL or inline HTML into markdown, text, links, or metadata' },
  { kind: 'data_table', title: 'Data Table', hint: 'Insert, upsert, query, count, or delete workspace table rows' },
  { kind: 'switch', title: 'Switch', hint: 'Route by named branches' },
  { kind: 'subworkflow', title: 'Subworkflow', hint: 'Invoke another saved workflow' },
  { kind: 'checkpoint', title: 'Checkpoint', hint: 'Save or restore a session snapshot' },
  { kind: 'set', title: 'Set fields', hint: 'Write JSON fields onto the payload' },
  { kind: 'condition', title: 'Condition', hint: 'Branch true / false' },
  { kind: 'wait', title: 'Timed wait', hint: 'Pause for a duration' },
  { kind: 'join', title: 'Join branches', hint: 'Fan-in named inputs' },
  { kind: 'batch', title: 'Batch items', hint: 'Chunk an array field' },
  { kind: 'mcp_pure', title: 'MCP preview', hint: 'Pure MCP fixture preview' },
]

function isPaletteField(target) {
  return Boolean(target?.closest?.('#command-palette'))
}

function isTypingTarget(target) {
  return Boolean(target?.closest?.('input, textarea, select, [contenteditable="true"]'))
}

function matches(query, values) {
  if (!query) return true
  return values.some(value => String(value ?? '').toLowerCase().includes(query))
}

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `command-palette-badge command-palette-badge-${kind}`
  span.textContent = text
  return span
}

export function commandPalette({ collectItems }) {
  const dialog = document.getElementById('command-palette')
  const query = document.getElementById('command-palette-query')
  const results = document.getElementById('command-palette-results')
  const trigger = document.getElementById('command-palette-trigger')
  const state = { items: [], filtered: [], index: 0, open: false }

  function close() {
    if (!dialog) return
    state.open = false
    if (dialog.open) dialog.close()
    trigger?.setAttribute('aria-expanded', 'false')
  }

  function render() {
    if (!results) return
    results.replaceChildren()
    if (!state.filtered.length) {
      const empty = document.createElement('p')
      empty.className = 'command-palette-empty'
      empty.textContent = 'No matching Studio commands.'
      results.append(empty)
      return
    }
    let lastGroup = ''
    state.filtered.forEach((item, index) => {
      if (item.group !== lastGroup) {
        lastGroup = item.group
        const heading = document.createElement('div')
        heading.className = 'command-palette-group'
        heading.textContent = item.group
        results.append(heading)
      }
      const row = document.createElement('button')
      row.type = 'button'
      row.className = 'command-palette-item'
      row.id = `command-palette-item-${index}`
      row.setAttribute('role', 'option')
      row.setAttribute('aria-selected', String(index === state.index))
      row.dataset.index = String(index)
      const title = document.createElement('strong')
      title.textContent = item.title
      const meta = document.createElement('span')
      meta.className = 'command-palette-meta'
      meta.textContent = item.hint ?? item.group
      row.append(title, meta)
      if (item.badges?.length) {
        const badges = document.createElement('div')
        badges.className = 'command-palette-badges'
        for (const itemBadge of item.badges) badges.append(badge(itemBadge.text, itemBadge.kind))
        row.append(badges)
      }
      row.onclick = () => invoke(index)
      results.append(row)
    })
    const active = results.querySelector(`[data-index="${state.index}"]`)
    active?.scrollIntoView({ block: 'nearest' })
    query?.setAttribute('aria-activedescendant', active?.id ?? '')
  }

  function applyFilter() {
    const needle = (query?.value ?? '').trim().toLowerCase()
    state.filtered = state.items.filter(item => matches(needle, [item.title, item.hint, item.group, item.kind, ...(item.keywords ?? [])]))
    state.index = 0
    render()
  }

  async function invoke(index = state.index) {
    const item = state.filtered[index]
    if (!item) return
    close()
    await item.run()
  }

  function move(delta) {
    if (!state.filtered.length) return
    state.index = (state.index + delta + state.filtered.length) % state.filtered.length
    render()
  }

  async function open() {
    if (!dialog || !query) return
    state.items = await collectItems()
    query.value = ''
    applyFilter()
    state.open = true
    trigger?.setAttribute('aria-expanded', 'true')
    if (!dialog.open) dialog.showModal()
    query.focus()
    query.select()
  }

  function toggle() {
    if (state.open) close()
    else open().catch(() => close())
  }

  trigger?.addEventListener('click', () => toggle())
  dialog?.addEventListener('close', () => {
    state.open = false
    trigger?.setAttribute('aria-expanded', 'false')
  })
  dialog?.addEventListener('click', (event) => {
    if (event.target === dialog) close()
  })
  query?.addEventListener('input', applyFilter)
  query?.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      move(1)
    } else if (event.key === 'ArrowUp') {
      event.preventDefault()
      move(-1)
    } else if (event.key === 'Enter') {
      event.preventDefault()
      invoke().catch(() => {})
    } else if (event.key === 'Escape') {
      event.preventDefault()
      close()
    }
  })

  window.addEventListener('keydown', (event) => {
    if (document.body.dataset.role === 'profile') return
    const key = event.key.toLowerCase()
    if ((event.ctrlKey || event.metaKey) && key === 'k') {
      event.preventDefault()
      toggle()
      return
    }
    if (!state.open) return
    if (isTypingTarget(event.target) && !isPaletteField(event.target)) return
    if (event.key === 'Escape') {
      event.preventDefault()
      close()
    }
  })

  return { open, close, toggle, nodeKinds: () => NODE_KINDS }
}

export { NODE_KINDS }
