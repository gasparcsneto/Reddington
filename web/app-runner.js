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

function appSchema() {
  try {
    return JSON.parse(body.dataset.schema || '{}') || {}
  } catch {
    return {}
  }
}

function schemaFields(schema) {
  if (Array.isArray(schema.fields)) return schema.fields
  if (Array.isArray(schema)) return schema
  if (schema.properties && typeof schema.properties === 'object') {
    // A JSON Schema: `format` and `enum` say more than `type`, and `required` lists what must be filled.
    const needed = Array.isArray(schema.required) ? schema.required
      : Array.isArray(schema['x-reddington-pages']) ? [] : null
    return Object.entries(schema.properties).map(([name, spec]) => ({
      name,
      label: spec?.title || name,
      type: Array.isArray(spec?.enum) ? 'select'
        : ['date', 'email', 'time'].includes(spec?.format) ? spec.format
        : spec?.type || 'string',
      ...(Array.isArray(spec?.enum) ? { options: spec.enum } : {}),
      ...(needed ? { required: needed.includes(name) } : {}),
    }))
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

// Reads a server-sent-event body, calling `handle(event, data)` for each event.
async function readEvents(response, handle) {
  const reader = response.body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  for (;;) {
    const { value, done } = await reader.read()
    buffer += decoder.decode(value ?? new Uint8Array(), { stream: !done })
    buffer = buffer.replaceAll('\r\n', '\n')
    let cut = buffer.indexOf('\n\n')
    while (cut >= 0) {
      const block = buffer.slice(0, cut)
      buffer = buffer.slice(cut + 2)
      let event = 'message'
      const data = []
      for (const line of block.split('\n')) {
        if (line.startsWith('event:')) event = line.slice(6).trim()
        else if (line.startsWith('data:')) data.push(line.slice(5).replace(/^ /, ''))
      }
      if (data.length) handle(event, data.join('\n'))
      cut = buffer.indexOf('\n\n')
    }
    if (done) return
  }
}

// With `onText`, the answer is asked for as a stream and `onText` is given
// the text so far each time more of it arrives.
async function invoke(payload, onText, idempotencyKey) {
  setStatus('Running published workflow…')
  const headers = authHeaders()
  if (onText) headers.Accept = 'text/event-stream'
  if (idempotencyKey) headers['Idempotency-Key'] = idempotencyKey
  const response = await fetch(`/api/run/${encodeURIComponent(slug)}`, {
    method: 'POST',
    headers,
    body: JSON.stringify(payload),
  })
  let data
  const streamed = (response.headers.get('content-type') || '').startsWith('text/event-stream')
  if (onText && response.ok && streamed && response.body) {
    let text = ''
    let failure = null
    await readEvents(response, (event, body) => {
      let parsed
      try {
        parsed = JSON.parse(body)
      } catch {
        return
      }
      if (event === 'text' && typeof parsed.text === 'string') {
        text += parsed.text
        onText(text)
      } else if (event === 'done') {
        data = parsed
      } else if (event === 'error') {
        failure = parsed.error?.message || 'The run gave no answer'
      }
    })
    if (failure) throw new Error(failure)
    if (!data) throw new Error('The answer stopped before the run ended')
  } else {
    data = await response.json().catch(() => ({}))
    if (!response.ok) {
      throw new Error(data.message || `Request failed (${response.status})`)
    }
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
    // The answer is shown while it is written; what the run stored replaces it at the end.
    const reply = { role: 'assistant', content: '' }
    try {
      const payload = { prompt, input: prompt, messages }
      if (attachments.length) payload.attachments = attachments.map(item => ({ file_id: item.id }))
      const { output } = await invoke(payload, text => {
        if (!messages.includes(reply)) messages.push(reply)
        reply.content = text
        renderMessages()
      })
      attachments.splice(0, attachments.length)
      renderChips()
      if (!messages.includes(reply)) messages.push(reply)
      reply.content = output
      renderMessages()
    } catch (error) {
      // Text of an answer that did not arrive whole is not kept as one.
      const at = messages.indexOf(reply)
      if (at >= 0) messages.splice(at, 1)
      renderMessages()
      setStatus(error.message, true)
    }
  })
}

function renderFormField(field, paged) {
  const label = document.createElement('label')
  label.textContent = field.label || field.name
  const kinds = new Map([['boolean', 'checkbox'], ['number', 'number'], ['integer', 'number'], ['date', 'date'], ['email', 'email'], ['time', 'time']])
  const choices = field.type === 'select' && Array.isArray(field.options) ? field.options : null
  const input = document.createElement(choices ? 'select' : kinds.has(field.type) ? 'input' : 'textarea')
  if (input.tagName === 'INPUT') input.type = kinds.get(field.type)
  if (field.type === 'number') input.step = 'any'
  if (paged && field.type === 'integer') {
    input.min = String(Number.MIN_SAFE_INTEGER)
    input.max = String(Number.MAX_SAFE_INTEGER)
  }
  if (field.type === 'time') input.step = '1'
  if (input.tagName === 'TEXTAREA') input.rows = 3
  if (choices && field.required === false) input.append(document.createElement('option'))
  for (const choice of choices ?? []) {
    const option = document.createElement('option')
    option.value = String(choice)
    option.textContent = String(choice)
    input.append(option)
  }
  input.name = field.name
  input.required = field.required !== false && field.type !== 'boolean'
  label.append(input)
  return { label, input }
}

function setupForm() {
  document.getElementById('runner-form').hidden = false
  const form = document.getElementById('runner-form-fields')
  const schema = appSchema()
  const fields = schemaFields(schema)
  const pages = schema['x-reddington-pages']
  const paged = Array.isArray(pages) && pages.length > 1
  const panels = []
  const layout = document.createDocumentFragment()
  const inputs = new Map()
  for (const field of fields) {
    const rendered = renderFormField(field, paged)
    if (!inputs.has(field.name)) inputs.set(field.name, rendered)
    if (!paged) layout.append(rendered.label)
  }
  const controls = document.createElement('div')
  controls.className = 'form-page-actions'
  const previous = document.createElement('button')
  previous.type = 'button'
  previous.textContent = 'Previous'
  const submit = document.createElement('button')
  submit.className = 'primary'
  submit.type = 'submit'
  const progress = document.createElement('p')
  progress.setAttribute('role', 'status')
  let page = 0
  let dispatch

  if (paged) {
    layout.append(progress)
    for (const group of pages) {
      const panel = document.createElement('fieldset')
      const legend = document.createElement('legend')
      legend.textContent = group.title
      panel.append(legend)
      for (const key of group.fields) panel.append(inputs.get(key).label)
      layout.append(panel)
      panels.push(panel)
    }
  }
  controls.append(previous, submit)
  layout.append(controls)

  function showPage() {
    panels.forEach((panel, index) => { panel.disabled = panel.hidden = index !== page })
    previous.hidden = !paged || page === 0
    if (paged) progress.textContent = `Page ${page + 1} of ${pages.length}`
    submit.textContent = paged && page < pages.length - 1 ? 'Next' : 'Run workflow'
  }

  previous.onclick = () => {
    page--
    showPage()
  }
  showPage()
  form.addEventListener('submit', async event => {
    event.preventDefault()
    if (paged && page < pages.length - 1) {
      page++
      showPage()
      panels[page].querySelector('input, select, textarea')?.focus()
      return
    }
    if (submit.disabled) return
    const payload = Object.create(null)
    for (const field of fields) {
      const { input } = inputs.get(field.name)
      payload[field.name] = field.type === 'boolean' ? Boolean(input.checked)
        : field.type === 'number' || field.type === 'integer' ? (input.value === '' ? null : Number(input.value))
        : input.value
    }
    if (!paged && payload.prompt && !payload.input) payload.input = payload.prompt
    if (paged) {
      const signature = JSON.stringify(payload)
      if (dispatch?.signature !== signature) {
        dispatch = {
          signature,
          key: Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join(''),
        }
      }
    }
    submit.disabled = previous.disabled = true
    try {
      await invoke(payload, undefined, dispatch?.key)
    } catch (error) {
      setStatus(error.message, true)
    } finally {
      submit.disabled = previous.disabled = false
    }
  })
  form.append(layout)
}

if (authRequired) document.getElementById('runner-token-wrap').hidden = false
if (mode === 'form') setupForm()
else setupChat()
