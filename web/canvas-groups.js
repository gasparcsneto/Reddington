const COLORS = ['indigo', 'emerald', 'amber', 'rose', 'slate']
const NODE_WIDTH = 220
const NODE_HEIGHT = 88

function nextId(groups) {
  let index = groups.length + 1
  while (groups.some(group => group.id === `group-${index}`)) index += 1
  return `group-${index}`
}

function nodeBox(node) {
  const point = node.position ?? { x: 50, y: 80 }
  return { x: point.x, y: point.y, width: NODE_WIDTH, height: NODE_HEIGHT }
}

function inside(group, node) {
  const box = nodeBox(node)
  return box.x >= group.x
    && box.y >= group.y
    && box.x + 24 <= group.x + group.width
    && box.y + 24 <= group.y + group.height
}

export function canvasGroups({
  getDoc,
  getSelected,
  record,
  markDirty,
  bumpSchema,
  draw,
  view,
}) {
  const layer = document.getElementById('groups')

  function groups() {
    const doc = getDoc()
    if (!doc) return []
    if (!Array.isArray(doc.groups)) doc.groups = []
    return doc.groups
  }

  function members(group) {
    const doc = getDoc()
    return (doc?.nodes ?? []).filter(node => inside(group, node))
  }

  function addGroup() {
    const doc = getDoc()
    if (!doc) throw new Error('Open a workflow before adding a canvas group.')
    record?.()
    const list = groups()
    const selectedId = getSelected?.()
    const selected = (doc.nodes ?? []).filter(node => node.id === selectedId)
    let frame
    if (selected.length) {
      const boxes = selected.map(nodeBox)
      const minX = Math.min(...boxes.map(box => box.x)) - 28
      const minY = Math.min(...boxes.map(box => box.y)) - 48
      const maxX = Math.max(...boxes.map(box => box.x + box.width)) + 28
      const maxY = Math.max(...boxes.map(box => box.y + box.height)) + 28
      frame = {
        id: nextId(list),
        title: selected.length === 1 ? `Group · ${selected[0].id}` : 'Selected nodes',
        color: COLORS[list.length % COLORS.length],
        x: Math.max(8, minX),
        y: Math.max(8, minY),
        width: Math.max(240, maxX - minX),
        height: Math.max(140, maxY - minY),
      }
    } else {
      frame = {
        id: nextId(list),
        title: `Group ${list.length + 1}`,
        color: COLORS[list.length % COLORS.length],
        x: 36 + list.length * 18,
        y: 72 + list.length * 18,
        width: 360,
        height: 200,
      }
    }
    list.push(frame)
    bumpSchema?.(26)
    markDirty?.()
    draw?.()
    return frame
  }

  function render() {
    if (!layer) return
    layer.replaceChildren()
    for (const group of groups()) {
      layer.append(card(group))
    }
  }

  function card(group) {
    const element = document.createElement('article')
    element.className = `canvas-group canvas-group-${group.color || 'indigo'}`
    element.dataset.group = group.id
    element.style.left = `${group.x}px`
    element.style.top = `${group.y}px`
    element.style.width = `${group.width}px`
    element.style.height = `${group.height}px`

    const header = document.createElement('header')
    header.className = 'canvas-group-header'
    const title = document.createElement('input')
    title.className = 'canvas-group-title'
    title.value = group.title ?? ''
    title.maxLength = 120
    title.setAttribute('aria-label', 'Canvas group title')
    const colors = document.createElement('div')
    colors.className = 'canvas-group-colors'
    for (const color of COLORS) {
      const swatch = document.createElement('button')
      swatch.type = 'button'
      swatch.className = `canvas-group-swatch canvas-group-${color}`
      swatch.dataset.color = color
      swatch.title = color
      swatch.setAttribute('aria-label', `Set group color ${color}`)
      swatch.addEventListener('click', (event) => {
        event.stopPropagation()
        record?.()
        group.color = color
        bumpSchema?.(26)
        markDirty?.()
        render()
      })
      colors.append(swatch)
    }
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.className = 'canvas-group-delete'
    remove.textContent = 'Delete'
    remove.addEventListener('click', (event) => {
      event.stopPropagation()
      record?.()
      const list = groups()
      const index = list.findIndex(item => item.id === group.id)
      if (index >= 0) list.splice(index, 1)
      markDirty?.()
      draw?.()
    })
    header.append(title, colors, remove)

    const persist = () => {
      const nextTitle = title.value.trim() || 'Group'
      if (nextTitle === group.title) return
      record?.()
      group.title = nextTitle
      bumpSchema?.(26)
      markDirty?.()
    }
    title.addEventListener('change', persist)

    header.addEventListener('pointerdown', (start) => {
      if (start.button !== 0 || start.target.closest('input, button')) return
      start.stopPropagation()
      start.preventDefault()
      const before = { x: group.x, y: group.y }
      const movers = members(group).map(node => ({
        node,
        x: (node.position ?? { x: 50, y: 80 }).x,
        y: (node.position ?? { x: 50, y: 80 }).y,
      }))
      record?.()
      header.setPointerCapture(start.pointerId)
      header.onpointermove = (move) => {
        const scale = view?.scale || 1
        const dx = Math.round((move.clientX - start.clientX) / scale)
        const dy = Math.round((move.clientY - start.clientY) / scale)
        group.x = before.x + dx
        group.y = before.y + dy
        element.style.left = `${group.x}px`
        element.style.top = `${group.y}px`
        for (const item of movers) {
          item.node.position = { x: item.x + dx, y: item.y + dy }
          const nodeEl = document.querySelector(`.graph-node[data-node="${item.node.id}"]`)
          if (nodeEl) {
            nodeEl.style.left = `${item.node.position.x}px`
            nodeEl.style.top = `${item.node.position.y}px`
          }
        }
      }
      header.onlostpointercapture = () => {
        header.onpointermove = null
        bumpSchema?.(26)
        markDirty?.()
        draw?.()
      }
    })

    const resize = document.createElement('button')
    resize.type = 'button'
    resize.className = 'canvas-group-resize'
    resize.setAttribute('aria-label', 'Resize group frame')
    resize.addEventListener('pointerdown', (start) => {
      if (start.button !== 0) return
      start.stopPropagation()
      start.preventDefault()
      const before = { width: group.width, height: group.height }
      record?.()
      resize.setPointerCapture(start.pointerId)
      resize.onpointermove = (move) => {
        const scale = view?.scale || 1
        group.width = Math.max(160, Math.round(before.width + (move.clientX - start.clientX) / scale))
        group.height = Math.max(120, Math.round(before.height + (move.clientY - start.clientY) / scale))
        element.style.width = `${group.width}px`
        element.style.height = `${group.height}px`
      }
      resize.onlostpointercapture = () => {
        resize.onpointermove = null
        bumpSchema?.(26)
        markDirty?.()
      }
    })

    element.append(header, resize)
    return element
  }

  function bindShortcut() {
    window.addEventListener('keydown', (event) => {
      const typing = event.target?.closest?.('input, textarea, select, [contenteditable="true"]')
      if (typing) return
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'g') {
        event.preventDefault()
        addGroup()
      }
    })
  }

  return { addGroup, render, bindShortcut }
}
