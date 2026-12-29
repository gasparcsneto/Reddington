const COLORS = ['amber', 'blue', 'purple', 'emerald', 'coral', 'rose', 'teal', 'slate']

function appendInline(element, text) {
  const tokens = /(`[^`]+`|\*\*[^*]+\*\*|\*[^*]+\*)/g
  let offset = 0
  for (const match of text.matchAll(tokens)) {
    const token = match[0]
    const edge = token.startsWith('**') ? 2 : 1
    const node = document.createElement(edge === 2 ? 'strong' : token.startsWith('`') ? 'code' : 'em')
    node.textContent = token.slice(edge, -edge)
    element.append(text.slice(offset, match.index), node)
    offset = match.index + token.length
  }
  element.append(text.slice(offset))
}

function renderMarkdown(preview, body) {
  preview.replaceChildren()
  let list
  for (const line of body.split('\n')) {
    const bullet = /^(?:[-*] |(\d{1,6})\. )(.+)$/.exec(line)
    if (bullet) {
      const tag = bullet[1] ? 'OL' : 'UL'
      if (list?.tagName !== tag) {
        list = document.createElement(tag)
        if (bullet[1]) list.start = Number(bullet[1])
        preview.append(list)
      }
      const item = document.createElement('li')
      appendInline(item, bullet[2])
      list.append(item)
      continue
    }
    list = undefined
    if (!line.trim()) continue
    const heading = /^(#{1,3}) (.+)$/.exec(line)
    const item = document.createElement(heading ? `h${heading[1].length + 2}` : 'p')
    appendInline(item, heading ? heading[2] : line)
    preview.append(item)
  }
}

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
  const dialog = document.getElementById('workflow-notes-dialog')
  const dialogNotes = document.getElementById('workflow-notes-list')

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
    const list = notes()
    layer?.replaceChildren(...list.map(note => card(note)))
    if (dialog?.open) {
      dialogNotes.replaceChildren(...list.map(note => card(note, false)))
      if (!list.length) dialogNotes.textContent = 'No sticky notes on this workflow.'
    }
  }

  function openNotes() {
    if (!getDoc()) throw new Error('Open a workflow before editing its sticky notes.')
    dialog.showModal()
    render()
  }

  document.getElementById('workflow-notes-add')?.addEventListener('click', addNote)
  dialog?.addEventListener('close', render)

  function card(note, onCanvas = true) {
    const element = document.createElement('article')
    element.className = `canvas-sticky canvas-sticky-${note.color || 'amber'}`
    element.dataset.annotation = note.id
    if (onCanvas) {
      element.style.left = `${note.x}px`
      element.style.top = `${note.y}px`
      element.style.width = `${note.width}px`
      element.style.height = `${note.height}px`
    }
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
      swatch.setAttribute('aria-pressed', String(color === (note.color ?? 'amber')))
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
    const tools = document.createElement('div')
    tools.className = 'canvas-sticky-tools'
    const format = document.createElement('select')
    format.setAttribute('aria-label', 'Sticky note format')
    format.append(new Option('Plain text', 'plain'), new Option('Markdown', 'markdown'))
    format.value = note.format ?? 'plain'
    const toggle = document.createElement('button')
    toggle.type = 'button'
    header.append(title, colors, remove, tools)
    tools.append(format, toggle)

    const body = document.createElement('textarea')
    body.className = 'canvas-sticky-body'
    body.value = note.body ?? ''
    body.maxLength = 4096
    body.setAttribute('aria-label', 'Sticky note body')
    const preview = document.createElement('div')
    preview.className = 'canvas-sticky-preview'
    preview.setAttribute('aria-label', 'Sticky note preview')
    preview.tabIndex = 0

    const showPreview = visible => {
      toggle.hidden = format.value !== 'markdown'
      preview.hidden = toggle.hidden || !visible
      body.hidden = !preview.hidden
      toggle.textContent = preview.hidden ? 'Preview' : 'Edit'
      if (!preview.hidden) renderMarkdown(preview, body.value)
    }

    const persist = () => {
      const nextTitle = title.value.trim() || 'Note'
      const nextBody = body.value
      if (nextTitle === note.title && nextBody === note.body && format.value === (note.format ?? 'plain')) return
      record?.()
      note.title = nextTitle
      note.body = nextBody
      if (format.value === 'markdown') note.format = format.value
      else delete note.format
      bumpSchema?.(19)
      markDirty?.()
    }
    title.addEventListener('change', persist)
    body.addEventListener('change', persist)
    format.addEventListener('change', () => {
      persist()
      showPreview(false)
    })
    toggle.addEventListener('click', () => {
      persist()
      showPreview(preview.hidden)
      if (!body.hidden) body.focus()
    })
    showPreview(format.value === 'markdown')

    element.addEventListener('pointerdown', (start) => {
      if (!onCanvas || start.button !== 0 || start.target.closest('input, textarea, select, button, .canvas-sticky-preview')) return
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

    element.append(header, body, preview)
    return element
  }

  return { addNote, openNotes, render }
}
