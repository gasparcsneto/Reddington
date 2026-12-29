// Fit the graph within an unobstructed rectangle of the current viewport.
// Overlays use viewport-relative CSS pixels. Only the camera changes.
export function fitVisibleGraph(bounds, width, height, overlays, minScale, maxScale) {
  const gap = 14
  const usable = { left: gap, top: gap, right: width - gap, bottom: height - gap }
  if (usable.right <= usable.left || usable.bottom <= usable.top) return null
  const blockers = overlays.map(rect => ({
    left: Math.max(usable.left, rect.left - gap),
    top: Math.max(usable.top, rect.top - gap),
    right: Math.min(usable.right, rect.right + gap),
    bottom: Math.min(usable.bottom, rect.bottom + gap),
  })).filter(rect => rect.left < rect.right && rect.top < rect.bottom)
  const xs = [...new Set([usable.left, usable.right, ...blockers.flatMap(rect => [rect.left, rect.right])])].sort((a, b) => a - b)
  const ys = [...new Set([usable.top, usable.bottom, ...blockers.flatMap(rect => [rect.top, rect.bottom])])].sort((a, b) => a - b)
  const graphWidth = Math.max(1, bounds.right - bounds.left)
  const graphHeight = Math.max(1, bounds.bottom - bounds.top)
  let best = null
  for (const [i, left] of xs.entries()) {
    for (const right of xs.slice(i + 1)) {
      for (const [j, top] of ys.entries()) {
        for (const bottom of ys.slice(j + 1)) {
          if (blockers.some(rect => left < rect.right && right > rect.left &&
              top < rect.bottom && bottom > rect.top)) continue
          const w = right - left, h = bottom - top
          const scale = Math.min(w / graphWidth, h / graphHeight, 1, maxScale)
          const area = w * h
          if (!best || scale > best.scale || (scale === best.scale && area > best.area)) {
            best = { left, top, right, bottom, scale, area }
          }
        }
      }
    }
  }
  if (!best) return null
  const scale = Math.max(minScale, best.scale)
  // Retain a comfortable top-left anchor when there is room. At the minimum
  // zoom, an oversized graph may still require manual panning.
  const extraX = Math.max(0, Math.min(58, (best.right - best.left - graphWidth * scale) / 2))
  const extraY = Math.max(0, Math.min(58, (best.bottom - best.top - graphHeight * scale) / 2))
  return { scale, x: best.left + extraX - bounds.left * scale, y: best.top + extraY - bounds.top * scale }
}

export function canvasErgonomics({
  getDoc,
  restoreDoc,
  draw,
  markDirty,
  fitGraph,
  resetView,
  applyView,
  view,
  viewport,
  point,
}) {
  const undoStack = []
  const redoStack = []
  const limit = 50
  let applying = false

  function snapshot() {
    const doc = getDoc()
    return doc ? JSON.stringify(doc) : null
  }

  function record() {
    if (applying) return
    const current = snapshot()
    if (!current) return
    if (undoStack.at(-1) === current) return
    undoStack.push(current)
    if (undoStack.length > limit) undoStack.shift()
    redoStack.length = 0
    syncButtons()
  }

  function applySnapshot(encoded) {
    applying = true
    restoreDoc(JSON.parse(encoded))
    applying = false
    draw()
    markDirty()
    renderMinimap()
    syncButtons()
  }

  function undo() {
    const current = snapshot()
    const previous = undoStack.pop()
    if (!previous) return
    if (current) redoStack.push(current)
    applySnapshot(previous)
  }

  function redo() {
    const current = snapshot()
    const next = redoStack.pop()
    if (!next) return
    if (current) undoStack.push(current)
    applySnapshot(next)
  }

  function autoLayout() {
    const doc = getDoc()
    if (!doc?.nodes?.length) return
    record()
    const incoming = new Map(doc.nodes.map(node => [node.id, 0]))
    const children = new Map(doc.nodes.map(node => [node.id, []]))
    for (const edge of doc.edges) {
      incoming.set(edge.to, (incoming.get(edge.to) ?? 0) + 1)
      children.get(edge.from)?.push(edge.to)
    }
    const rank = new Map()
    const queue = doc.nodes.filter(node => (incoming.get(node.id) ?? 0) === 0).map(node => node.id)
    for (const id of queue) rank.set(id, 0)
    while (queue.length) {
      const id = queue.shift()
      for (const child of children.get(id) ?? []) {
        rank.set(child, Math.max(rank.get(child) ?? 0, (rank.get(id) ?? 0) + 1))
        incoming.set(child, (incoming.get(child) ?? 1) - 1)
        if ((incoming.get(child) ?? 0) <= 0) queue.push(child)
      }
    }
    const columns = new Map()
    for (const node of doc.nodes) {
      const column = rank.get(node.id) ?? 0
      if (!columns.has(column)) columns.set(column, [])
      columns.get(column).push(node)
    }
    for (const [column, nodes] of [...columns.entries()].sort((a, b) => a[0] - b[0])) {
      nodes.forEach((node, index) => {
        node.position = { x: 40 + column * 230, y: 48 + index * 140 }
      })
    }
    markDirty()
    draw()
    fitGraph()
    renderMinimap()
  }

  function graphBounds(doc) {
    let minX = Infinity
    let minY = Infinity
    let maxX = -Infinity
    let maxY = -Infinity
    for (const node of doc.nodes) {
      const pos = point(node)
      minX = Math.min(minX, pos.x)
      minY = Math.min(minY, pos.y)
      maxX = Math.max(maxX, pos.x + 180)
      maxY = Math.max(maxY, pos.y + 110)
    }
    if (!Number.isFinite(minX)) return { minX: 0, minY: 0, maxX: 800, maxY: 500 }
    return { minX, minY, maxX, maxY }
  }

  function renderMinimap() {
    const canvas = document.getElementById('canvas-minimap')
    const doc = getDoc()
    if (!canvas || !doc) return
    const ctx = canvas.getContext('2d')
    const width = canvas.width
    const height = canvas.height
    ctx.clearRect(0, 0, width, height)
    ctx.fillStyle = '#efeae2'
    ctx.fillRect(0, 0, width, height)
    const bounds = graphBounds(doc)
    const pad = 8
    const scale = Math.min(
      (width - pad * 2) / Math.max(1, bounds.maxX - bounds.minX),
      (height - pad * 2) / Math.max(1, bounds.maxY - bounds.minY),
    )
    const mapX = (x) => pad + (x - bounds.minX) * scale
    const mapY = (y) => pad + (y - bounds.minY) * scale
    ctx.strokeStyle = '#8a7568'
    ctx.lineWidth = 1
    for (const edge of doc.edges) {
      const from = doc.nodes.find(node => node.id === edge.from)
      const to = doc.nodes.find(node => node.id === edge.to)
      if (!from || !to) continue
      const a = point(from)
      const b = point(to)
      ctx.beginPath()
      ctx.moveTo(mapX(a.x + 80), mapY(a.y + 30))
      ctx.lineTo(mapX(b.x + 80), mapY(b.y + 30))
      ctx.stroke()
    }
    for (const node of doc.nodes) {
      const pos = point(node)
      ctx.fillStyle = node.kind === 'compare' ? '#c46b3a' : node.kind === 'http' ? '#0f766e' : node.kind === 'transform' ? '#a21caf' : '#6a5a4a'
      ctx.fillRect(mapX(pos.x), mapY(pos.y), Math.max(8, 160 * scale), Math.max(6, 64 * scale))
    }
    if (viewport) {
      const rect = viewport.getBoundingClientRect()
      const viewX = (-view.x) / view.scale
      const viewY = (-view.y) / view.scale
      ctx.strokeStyle = '#ad3523'
      ctx.lineWidth = 1.5
      ctx.strokeRect(mapX(viewX), mapY(viewY), (rect.width / view.scale) * scale, (rect.height / view.scale) * scale)
    }
    canvas.dataset.minX = String(bounds.minX)
    canvas.dataset.minY = String(bounds.minY)
    canvas.dataset.scale = String(scale)
    canvas.dataset.pad = String(pad)
  }

  function panFromMinimap(event) {
    const canvas = document.getElementById('canvas-minimap')
    if (!canvas || !viewport) return
    const rect = canvas.getBoundingClientRect()
    const scale = Number(canvas.dataset.scale || 1)
    const pad = Number(canvas.dataset.pad || 8)
    const minX = Number(canvas.dataset.minX || 0)
    const minY = Number(canvas.dataset.minY || 0)
    const canvasX = minX + (event.clientX - rect.left - pad) / scale
    const canvasY = minY + (event.clientY - rect.top - pad) / scale
    const viewRect = viewport.getBoundingClientRect()
    view.x = viewRect.width / 2 - canvasX * view.scale
    view.y = viewRect.height / 2 - canvasY * view.scale
    applyView()
    renderMinimap()
  }

  function syncButtons() {
    const undoButton = document.getElementById('canvas-undo')
    const redoButton = document.getElementById('canvas-redo')
    if (undoButton) undoButton.disabled = undoStack.length === 0
    if (redoButton) redoButton.disabled = redoStack.length === 0
  }

  function bind() {
    document.getElementById('canvas-undo')?.addEventListener('click', undo)
    document.getElementById('canvas-redo')?.addEventListener('click', redo)
    document.getElementById('auto-layout')?.addEventListener('click', autoLayout)
    document.getElementById('fit-view')?.addEventListener('click', () => {
      fitGraph()
      renderMinimap()
    })
    document.getElementById('zoom-reset')?.addEventListener('click', () => {
      resetView()
      renderMinimap()
    })
    document.getElementById('canvas-minimap')?.addEventListener('click', panFromMinimap)
    window.addEventListener('keydown', (event) => {
      if (document.body.dataset.role === 'profile') return
      const typing = event.target?.closest?.('input, textarea, select, [contenteditable="true"]')
      if (typing) return
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z' && event.shiftKey) {
        event.preventDefault()
        redo()
      } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z') {
        event.preventDefault()
        undo()
      } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'y') {
        event.preventDefault()
        redo()
      }
    })
    syncButtons()
  }

  return { record, undo, redo, autoLayout, renderMinimap, bind, resetHistory() { undoStack.length = 0; redoStack.length = 0; syncButtons() } }
}
