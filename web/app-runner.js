const body = document.body
const slug = body.dataset.slug
const mode = body.dataset.mode === 'form' ? 'form' : 'chat'
const authRequired = body.dataset.auth === 'true'
const messages = []
const attachments = []

async function fileToBase64(file) {
  const buffer = await file.arrayBuffer()
  const bytes = new Uint8Array(buffer)
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return btoa(binary)
}

function renderChips() {
  const host = document.getElementById('runner-file-chips')
  if (!host) return
  host.replaceChildren()
  for (const item of attachments) {
    const chip = document.createElement('span')
    chip.className = 'file-chip'
    chip.textContent = item.filename
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = '×'
    remove.onclick = () => {
      const index = attachments.findIndex(entry => entry.id === item.id)
      if (index >= 0) attachments.splice(index, 1)
      renderChips()
    }
    chip.append(remove)
    host.append(chip)
  }
  host.hidden = attachments.length === 0
}

async function uploadAttachment(file) {
  const response = await fetch('/api/files/upload', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      filename: file.name,
      mime_type: file.type || undefined,
      content_base64: await fileToBase64(file),
    }),
  })
  const data = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(data.message || `Upload failed (${response.status})`)
  const record = data.file ?? data
  attachments.push({ id: record.id, filename: record.filename })
  renderChips()
}

function schemaFields() {
  try {
    const schema = JSON.parse(body.dataset.schema || '{}')
    if (Array.isArray(schema.fields)) return schema.fields
    if (Array.isArray(schema)) return schema
    if (schema.properties && typeof schema.properties === 'object') {
      return Object.entries(schema.properties).map(([name, spec]) => ({
        name,
        label: spec?.title || name,
        type: spec?.type || 'string',
      }))
    }
  } catch {
    /* schema is optional */
  }
  return [{ name: 'prompt', label: 'Input', type: 'string' }]
}

function setStatus(text, error = false) {
  const status = document.getElementById('runner-status')
  status.textContent = text
  status.dataset.error = String(error)
}

function authHeaders() {
  const headers = { 'Content-Type': 'application/json' }
  const token = document.getElementById('runner-token')?.value.trim()
  if (token) headers.Authorization = `Bearer ${token}`
  headers['X-Reddington-Source'] = 'app'
  return headers
}

function renderMessages() {
  const list = document.getElementById('runner-messages')
  list.replaceChildren()
  for (const item of messages) {
    const row = document.createElement('li')
    row.dataset.role = item.role
    row.textContent = `${item.role}: ${item.content}`
    list.append(row)
  }
}

async function invoke(payload) {
  setStatus('Running published workflow…')
  const response = await fetch(`/api/run/${encodeURIComponent(slug)}`, {
    method: 'POST',
    headers: authHeaders(),
    body: JSON.stringify(payload),
  })
  const data = await response.json().catch(() => ({}))
  if (!response.ok) {
    throw new Error(data.message || `Request failed (${response.status})`)
  }
  const output = typeof data.output === 'string' ? data.output : JSON.stringify(data.output, null, 2)
  document.getElementById('runner-output').textContent = output
  setStatus(`Run ${data.run_id} · ${data.status} · ${data.duration_ms} ms`)
  return { data, output }
}

function setupChat() {
  document.getElementById('runner-chat').hidden = false
  document.getElementById('runner-attach')?.addEventListener('click', () => {
    document.getElementById('runner-file-input')?.click()
  })
  document.getElementById('runner-file-input')?.addEventListener('change', async event => {
    const file = event.target.files?.[0]
    if (!file) return
    try {
      await uploadAttachment(file)
    } catch (error) {
      setStatus(error.message, true)
    }
    event.target.value = ''
  })
  document.getElementById('runner-chat-form').addEventListener('submit', async event => {
    event.preventDefault()
    const prompt = document.getElementById('runner-prompt').value.trim()
    if (!prompt) return
    messages.push({ role: 'user', content: prompt })
    renderMessages()
    document.getElementById('runner-prompt').value = ''
    try {
      const payload = { prompt, input: prompt, messages }
      if (attachments.length) payload.attachments = attachments.map(item => ({ file_id: item.id }))
      const { output } = await invoke(payload)
      attachments.splice(0, attachments.length)
      renderChips()
      messages.push({ role: 'assistant', content: output })
      renderMessages()
    } catch (error) {
      setStatus(error.message, true)
    }
  })
}

function setupForm() {
  document.getElementById('runner-form').hidden = false
  const form = document.getElementById('runner-form-fields')
  for (const field of schemaFields()) {
    const label = document.createElement('label')
    label.textContent = field.label || field.name
    const input = field.type === 'boolean' ? document.createElement('input') : document.createElement(field.type === 'number' ? 'input' : 'textarea')
    if (input.tagName === 'INPUT') input.type = field.type === 'boolean' ? 'checkbox' : field.type === 'number' ? 'number' : 'text'
    if (input.tagName === 'TEXTAREA') input.rows = 3
    input.name = field.name
    input.required = field.required !== false && field.type !== 'boolean'
    label.append(input)
    form.append(label)
  }
  const submit = document.createElement('button')
  submit.className = 'primary'
  submit.type = 'submit'
  submit.textContent = 'Run workflow'
  form.append(submit)
  form.addEventListener('submit', async event => {
    event.preventDefault()
    const payload = {}
    for (const field of schemaFields()) {
      const input = form.elements[field.name]
      payload[field.name] = field.type === 'boolean' ? Boolean(input.checked) : field.type === 'number' ? Number(input.value) : input.value
    }
    if (payload.prompt && !payload.input) payload.input = payload.prompt
    try {
      await invoke(payload)
    } catch (error) {
      setStatus(error.message, true)
    }
  })
}

if (authRequired) document.getElementById('runner-token-wrap').hidden = false
if (mode === 'form') setupForm()
else setupChat()
