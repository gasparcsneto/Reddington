const INSERT_KINDS = [
  { kind: 'guardrail', title: 'Guardrail', group: 'Safety' },
  { kind: 'router', title: 'Router', group: 'Models' },
  { kind: 'llm', title: 'LLM', group: 'Models' },
  { kind: 'agent', title: 'Agent', group: 'Models' },
  { kind: 'cache', title: 'Cache', group: 'Data' },
  { kind: 'web_extract', title: 'Web Extract', group: 'Data' },
  { kind: 'data_table', title: 'Data Table', group: 'Data' },
  { kind: 'media', title: 'Media', group: 'Data' },
  { kind: 'knowledge', title: 'Knowledge', group: 'Data' },
  { kind: 'code', title: 'Code', group: 'Logic' },
  { kind: 'transform', title: 'Transform', group: 'Logic' },
  { kind: 'condition', title: 'Condition', group: 'Logic' },
  { kind: 'notify', title: 'Notify', group: 'Actions' },
  { kind: 'http', title: 'HTTP', group: 'Actions' },
  { kind: 'loop', title: 'Loop', group: 'Logic' },
  { kind: 'set', title: 'Set', group: 'Logic' },
]

function bezierMidpoint(from, to) {
  const bend = Math.max(40, Math.abs(to.x - from.x) * 0.45)
  const p0 = from
  const p1 = { x: from.x + bend, y: from.y }
  const p2 = { x: to.x - bend, y: to.y }
  const p3 = to
  const t = 0.5
  const mt = 1 - t
  return {
    x: mt ** 3 * p0.x + 3 * mt ** 2 * t * p1.x + 3 * mt * t ** 2 * p2.x + t ** 3 * p3.x,
    y: mt ** 3 * p0.y + 3 * mt ** 2 * t * p1.y + 3 * mt * t ** 2 * p2.y + t ** 3 * p3.y,
  }
}

export function edgeInsert({
  getDoc,
  record,
  markDirty,
  draw,
  point,
  outputAnchor,
  inputAnchor,
  isFolded,
  defaultConfig,
  bumpForKind,
  selectNode,
  commit,
}) {
  const layer = document.getElementById('edge-inserts')
  const popover = document.getElementById('edge-insert-popover')
  const search = document.getElementById('edge-insert-search')
  const list = document.getElementById('edge-insert-list')
  let hoverKey = null
  let selectedKey = null
  let pending = null

  function edgeKey(edge) {
    return `${edge.from}|${edge.from_port ?? 'main'}|${edge.to}|${edge.to_port ?? 'main'}`
  }

  function hidePopover() {
    if (popover) popover.hidden = true
    pending = null
  }

  function renderPills(query = '') {
    if (!list) return
    const needle = query.trim().toLowerCase()
    list.replaceChildren()
    const groups = new Map()
    for (const item of INSERT_KINDS) {
      if (needle && !`${item.kind} ${item.title} ${item.group}`.toLowerCase().includes(needle)) continue
      if (!groups.has(item.group)) groups.set(item.group, [])
      groups.get(item.group).push(item)
    }
    for (const [group, items] of groups) {
      const heading = document.createElement('div')
      heading.className = 'edge-insert-group'
      heading.textContent = group
      list.append(heading)
      const row = document.createElement('div')
      row.className = 'edge-insert-pills'
      for (const item of items) {
        const button = document.createElement('button')
        button.type = 'button'
        button.dataset.kind = item.kind
        button.textContent = item.title
        button.addEventListener('click', (event) => {
          event.preventDefault()
          event.stopPropagation()
          insertKind(item.kind)
        })
        row.append(button)
      }
      list.append(row)
    }
  }

  function openPopover(edge, midpoint) {
    pending = { edge, midpoint }
    selectedKey = edgeKey(edge)
    if (!popover) return
    popover.hidden = false
    popover.style.left = `${Math.max(8, midpoint.x - 120)}px`
    popover.style.top = `${Math.max(8, midpoint.y + 16)}px`
    if (search) {
      search.value = ''
      search.focus()
    }
    renderPills('')
    drawButtons()
  }

  function nudgeDownstream(doc, inserted, target) {
    const overlap = doc.nodes.some((node) => {
      if (node.id === inserted.id) return false
      const pos = point(node)
      return Math.abs(pos.x - inserted.position.x) < 180 && Math.abs(pos.y - inserted.position.y) < 80
    })
    if (!overlap) return
    const shift = 240
    const seen = new Set()
    const queue = [target.id]
    while (queue.length) {
      const id = queue.shift()
      if (seen.has(id)) continue
      seen.add(id)
      const node = doc.nodes.find((item) => item.id === id)
      if (node) {
        const pos = point(node)
        node.position = { x: pos.x + shift, y: pos.y }
      }
      for (const edge of doc.edges) {
        if (edge.from === id) queue.push(edge.to)
      }
    }
  }

  function insertKind(kind) {
    const doc = getDoc()
    if (!doc || !pending) return
    const edge = pending.edge
    const source = doc.nodes.find((node) => node.id === edge.from)
    const target = doc.nodes.find((node) => node.id === edge.to)
    if (!source || !target) return
    // What is typed in the node editor belongs to the node selected until now.
    try { commit?.() } catch { /* an invalid field is reported when that node is left or saved */ }
    record?.()
    let count = doc.nodes.length
    while (doc.nodes.some((node) => node.id === `step-${count}`)) count++
    const from = point(source)
    const to = point(target)
    const config = defaultConfig(kind)
    const node = {
      id: `step-${count}`,
      ...config,
      position: {
        x: Math.round((from.x + to.x) / 2),
        y: Math.round((from.y + to.y) / 2),
      },
    }
    bumpForKind?.(kind)
    doc.nodes.push(node)
    doc.edges = doc.edges.filter((item) => edgeKey(item) !== edgeKey(edge))
    doc.edges.push({
      from: edge.from,
      from_port: edge.from_port ?? 'main',
      to: node.id,
      to_port: node.inputs?.[0] ?? 'main',
    })
    const outgoingPort = kind === 'condition' ? 'true' : 'main'
    doc.edges.push({
      from: node.id,
      from_port: outgoingPort,
      to: edge.to,
      to_port: edge.to_port ?? 'main',
    })
    nudgeDownstream(doc, node, target)
    hidePopover()
    selectedKey = null
    markDirty?.()
    selectNode?.(node.id)
    draw?.()
  }

  function drawButtons() {
    if (!layer) return
    const doc = getDoc()
    layer.replaceChildren()
    if (!doc) return
    if (pending && (isFolded?.(pending.edge.from) || isFolded?.(pending.edge.to))) {
      selectedKey = null
      hidePopover()
    }
    for (const edge of doc.edges) {
      if (isFolded?.(edge.from) || isFolded?.(edge.to)) continue
      const source = doc.nodes.find((node) => node.id === edge.from)
      const target = doc.nodes.find((node) => node.id === edge.to)
      if (!source || !target) continue
      const start = outputAnchor(source, edge.from_port)
      const end = inputAnchor(target, edge.to_port)
      const mid = bezierMidpoint(start, end)
      const key = edgeKey(edge)
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'edge-insert-btn'
      button.dataset.edge = key
      button.setAttribute('aria-label', `Insert node between ${edge.from} and ${edge.to}`)
      button.textContent = '+'
      button.style.left = `${mid.x}px`
      button.style.top = `${mid.y}px`
      if (hoverKey === key || selectedKey === key) button.dataset.visible = 'true'
      button.addEventListener('pointerenter', () => {
        hoverKey = key
        button.dataset.visible = 'true'
      })
      button.addEventListener('pointerleave', () => {
        if (hoverKey === key) hoverKey = null
        if (selectedKey !== key) button.dataset.visible = 'false'
      })
      button.addEventListener('click', (event) => {
        event.preventDefault()
        event.stopPropagation()
        openPopover(edge, mid)
      })
      layer.append(button)
    }
  }

  search?.addEventListener('input', () => renderPills(search.value))
  document.addEventListener('pointerdown', (event) => {
    if (!popover || popover.hidden) return
    if (event.target.closest?.('#edge-insert-popover, .edge-insert-btn')) return
    hidePopover()
    selectedKey = null
    drawButtons()
  })

  return {
    drawButtons,
    hidePopover,
    hoverEdge(key) {
      hoverKey = key
      drawButtons()
    },
  }
}
