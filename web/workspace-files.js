const byId = (id) => document.getElementById(id)

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

async function fileToBase64(file) {
  const buffer = await file.arrayBuffer()
  const bytes = new Uint8Array(buffer)
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return btoa(binary)
}

export function workspaceFiles({ request, scoped = path => path, message }) {
  const state = { files: [], attachments: [], selected: null }

  async function refresh() {
    state.files = await request(scoped('/api/files'), undefined, 'GET')
    return state.files
  }

  function list() {
    return state.files
  }

  async function upload(file) {
    const content_base64 = await fileToBase64(file)
    const uploaded = await request(scoped('/api/files/upload'), {
      filename: file.name,
      mime_type: file.type || undefined,
      content_base64,
    })
    await refresh()
    return uploaded
  }

  async function inspect(id) {
    state.selected = await request(scoped(`/api/files/${encodeURIComponent(id)}?include_data_uri=1`), undefined, 'GET')
    return state.selected
  }

  async function remove(id) {
    await request(scoped(`/api/files/${encodeURIComponent(id)}`), undefined, 'DELETE')
    if (state.selected?.id === id) state.selected = null
    await refresh()
  }

  function attachmentIds() {
    return state.attachments.map(item => item.id)
  }

  function renderChips(host) {
    if (!host) return
    host.replaceChildren()
    for (const item of state.attachments) {
      const chip = document.createElement('span')
      chip.className = 'file-chip'
      chip.textContent = item.filename
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = '×'
      remove.setAttribute('aria-label', `Remove ${item.filename}`)
      remove.onclick = () => {
        state.attachments = state.attachments.filter(entry => entry.id !== item.id)
        renderAllChips()
      }
      chip.append(remove)
      host.append(chip)
    }
    host.hidden = state.attachments.length === 0
  }

  function renderAllChips() {
    renderChips(byId('chat-file-chips'))
    renderChips(byId('side-chat-file-chips'))
  }

  async function attachFile(file) {
    const uploaded = await upload(file)
    const record = uploaded.file ?? uploaded
    if (!state.attachments.some(item => item.id === record.id)) {
      state.attachments.push({ id: record.id, filename: record.filename, kind: record.kind })
    }
    renderAllChips()
    return record
  }

  function bindComposer(buttonId, inputId) {
    const button = byId(buttonId)
    const input = byId(inputId)
    if (!button || button.dataset.bound) return
    button.dataset.bound = 'true'
    button.onclick = () => input?.click()
    input?.addEventListener('change', async () => {
      const file = input.files?.[0]
      if (!file) return
      try {
        await attachFile(file)
        message(`Attached ${file.name}.`)
      } catch (error) {
        message(error.message, true)
      }
      input.value = ''
    })
  }

  function renderExplorer(host) {
    if (!host) return
    host.replaceChildren()
    const toolbar = document.createElement('div')
    toolbar.className = 'files-toolbar'
    const uploadButton = document.createElement('button')
    uploadButton.type = 'button'
    uploadButton.id = 'files-upload-button'
    uploadButton.textContent = 'Upload file'
    const input = document.createElement('input')
    input.type = 'file'
    input.id = 'files-upload-input'
    input.hidden = true
    uploadButton.onclick = () => input.click()
    input.onchange = async () => {
      const file = input.files?.[0]
      if (!file) return
      try {
        await upload(file)
        renderExplorer(host)
        message(`Uploaded ${file.name}.`)
      } catch (error) {
        message(error.message, true)
      }
      input.value = ''
    }
    toolbar.append(uploadButton, input)
    host.append(toolbar)
    const drop = document.createElement('div')
    drop.className = 'files-dropzone'
    drop.id = 'files-dropzone'
    drop.textContent = 'Drop a PDF, CSV, JSON, Markdown, or image here.'
    drop.addEventListener('dragover', event => {
      event.preventDefault()
      drop.dataset.drop = 'true'
    })
    drop.addEventListener('dragleave', () => {
      drop.dataset.drop = 'false'
    })
    drop.addEventListener('drop', async event => {
      event.preventDefault()
      drop.dataset.drop = 'false'
      const file = event.dataTransfer?.files?.[0]
      if (!file) return
      try {
        await upload(file)
        renderExplorer(host)
        message(`Uploaded ${file.name}.`)
      } catch (error) {
        message(error.message, true)
      }
    })
    host.append(drop)
    if (!state.files.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No workspace files yet.'
      host.append(empty)
    }
    for (const item of state.files) {
      const row = document.createElement('article')
      row.className = 'explorer-item files-item'
      row.dataset.kind = item.kind
      const title = document.createElement('strong')
      title.textContent = item.filename
      const meta = document.createElement('p')
      meta.textContent = `${item.kind} · ${item.size_bytes} bytes · ${item.id}`
      const preview = document.createElement('pre')
      preview.textContent = item.preview || ''
      const actions = document.createElement('div')
      actions.className = 'chat-actions'
      const copy = document.createElement('button')
      copy.type = 'button'
      copy.textContent = 'Copy file_id'
      copy.onclick = async () => {
        try { await navigator.clipboard.writeText(item.id) } catch { /* clipboard may be unavailable */ }
        message(`Copied ${item.id}.`)
      }
      const open = document.createElement('button')
      open.type = 'button'
      open.textContent = 'Preview'
      open.onclick = async () => {
        const detail = await inspect(item.id)
        preview.textContent = detail.extracted_text || detail.preview || ''
        if (detail.base64_data_uri) {
          const image = document.createElement('img')
          image.src = detail.base64_data_uri
          image.alt = detail.filename
          image.className = 'files-thumb'
          row.append(image)
        }
      }
      const del = document.createElement('button')
      del.type = 'button'
      del.textContent = 'Delete'
      del.onclick = async () => {
        await remove(item.id)
        renderExplorer(host)
      }
      actions.append(copy, open, del)
      row.append(title, badge(item.kind, item.kind), meta, preview, actions)
      host.append(row)
    }
  }

  async function openExplorer() {
    await refresh()
  }

  return {
    refresh,
    list,
    upload,
    inspect,
    remove,
    attachFile,
    attachmentIds,
    renderExplorer,
    renderAllChips,
    bindComposer,
    openExplorer,
    attachments: () => state.attachments,
  }
}
