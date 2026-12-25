const COLORS = ['amber', 'blue', 'purple', 'emerald']

function nextId(notes) {
  let index = notes.length + 1
  while (notes.some(note => note.id === `note-${index}`)) index += 1
  return `note-${index}`
}

export function canvasAnnotations({
  getDoc,
  record,
  markDirty,
  bumpSchema,
  draw,
  view,
}) {
  const layer = document.getElementById('annotations')

  function notes() {
    const doc = getDoc()
    if (!doc) return []
    if (!Array.isArray(doc.annotations)) doc.annotations = []
    return doc.annotations
  }

  function addNote() {
    const doc = getDoc()
    if (!doc) throw new Error('Open a workflow before adding a sticky note.')
    record?.()
    const list = notes()
    const note = {
      id: nextId(list),
      kind: 'sticky',
      title: 'Note',
      body: 'Describe this part of the workflow.',
      color: 'amber',
      x: 48 + list.length * 18,
      y: 260 + list.length * 18,
      width: 260,
      height: 150,
    }
    list.push(note)
    bumpSchema?.(19)
    markDirty?.()
    draw?.()
    return note
  }

  function render() {
    if (!layer) return
    layer.replaceChildren()
    for (const note of notes()) {
      layer.append(card(note))
    }
  }

  function card(note) {
    const element = document.createElement('article')
    element.className = `canvas-sticky canvas-sticky-${note.color || 'amber'}`
    element.dataset.annotation = note.id
    element.style.left = `${note.x}px`
    element.style.top = `${note.y}px`
    element.style.width = `${note.width}px`
    element.style.height = `${note.height}px`
    element.tabIndex = 0

    const header = document.createElement('header')
    const title = document.createElement('input')
    title.className = 'canvas-sticky-title'
    title.value = note.title ?? ''
    title.maxLength = 120
    title.setAttribute('aria-label', 'Sticky note title')
    const colors = document.createElement('div')
    colors.className = 'canvas-sticky-colors'
    for (const color of COLORS) {
      const swatch = document.createElement('button')
      swatch.type = 'button'
      swatch.className = `canvas-sticky-swatch canvas-sticky-${color}`
      swatch.dataset.color = color
      swatch.title = color
      swatch.setAttribute('aria-label', `Set sticky note color ${color}`)
      swatch.addEventListener('click', (event) => {
        event.stopPropagation()
        record?.()
        note.color = color
        bumpSchema?.(19)
        markDirty?.()
        render()
      })
      colors.append(swatch)
    }
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.className = 'canvas-sticky-delete'
    remove.textContent = 'Delete'
    remove.addEventListener('click', (event) => {
      event.stopPropagation()
      record?.()
      const list = notes()
      const index = list.findIndex(item => item.id === note.id)
      if (index >= 0) list.splice(index, 1)
      markDirty?.()
      draw?.()
    })
    header.append(title, colors, remove)

    const body = document.createElement('textarea')
    body.className = 'canvas-sticky-body'
    body.value = note.body ?? ''
    body.maxLength = 4096
    body.setAttribute('aria-label', 'Sticky note body')

    const persist = () => {
      const nextTitle = title.value.trim() || 'Note'
      const nextBody = body.value
      if (nextTitle === note.title && nextBody === note.body) return
      record?.()
      note.title = nextTitle
      note.body = nextBody
      bumpSchema?.(19)
      markDirty?.()
    }
    title.addEventListener('change', persist)
    body.addEventListener('change', persist)

    element.addEventListener('pointerdown', (start) => {
      if (start.button !== 0 || start.target.closest('input, textarea, button')) return
      start.stopPropagation()
      const before = { x: note.x, y: note.y }
      record?.()
      element.setPointerCapture(start.pointerId)
      element.onpointermove = (move) => {
        const scale = view?.scale || 1
        note.x = Math.round(before.x + (move.clientX - start.clientX) / scale)
        note.y = Math.round(before.y + (move.clientY - start.clientY) / scale)
        element.style.left = `${note.x}px`
        element.style.top = `${note.y}px`
      }
      element.onlostpointercapture = () => {
        element.onpointermove = null
        bumpSchema?.(19)
        markDirty?.()
      }
    })

    element.append(header, body)
    return element
  }

  return { addNote, render }
}
