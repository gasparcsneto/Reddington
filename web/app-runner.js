const body = document.body
const slug = body.dataset.slug
const mode = body.dataset.mode === 'form' ? 'form' : 'chat'
const authRequired = body.dataset.auth === 'true'
const messages = []
const attachments = []

const MAX_FILE_BYTES = 256 * 1024
let sending = false

function renderChips() {
  const host = document.getElementById('runner-file-chips')
  if (!host) return
  host.replaceChildren()
  for (const item of attachments) {
    const chip = document.createElement('span')
    chip.className = 'file-chip'
    chip.textContent = item.name
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = '×'
    remove.onclick = () => {
      if (sending) return
      const index = attachments.indexOf(item)
      if (index >= 0) attachments.splice(index, 1)
      renderChips()
    }
    chip.append(remove)
    host.append(chip)
  }
  host.hidden = attachments.length === 0
}

function queueAttachment(file) {
  if (!authRequired || sending) return
  if (attachments.length >= 4) throw new Error('Up to four files per message')
  if (!file.size || file.size > MAX_FILE_BYTES || !/\.(txt|md|log)$/i.test(file.name)) {
    throw new Error('Choose a UTF-8 .txt, .md or .log file up to 256 KiB')
  }
  attachments.push(file)
  renderChips()
}

function schemaFields() {
  try {
    const schema = JSON.parse(body.dataset.schema || '{}')
    if (Array.isArray(schema.fields)) return schema.fields
    if (Array.isArray(schema)) return schema
    if (schema.properties && typeof schema.properties === 'object') {
      // A JSON Schema: `format` and `enum` say more than `type`, and `required` lists what must be filled.
      const needed = Array.isArray(schema.required) ? schema.required : null
      return Object.entries(schema.properties).map(([name, spec]) => ({
        name,
        label: spec?.title || name,
        type: Array.isArray(spec?.enum) ? 'select'
          : ['date', 'email'].includes(spec?.format) ? spec.format
          : spec?.type || 'string',
        ...(Array.isArray(spec?.enum) ? { options: spec.enum } : {}),
        ...(needed ? { required: needed.includes(name) } : {}),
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
async function invoke(payload, onText, files = []) {
  setStatus('Running published workflow…')
  const headers = authHeaders()
  if (onText) headers.Accept = 'text/event-stream'
  let endpoint = `/api/run/${encodeURIComponent(slug)}`
  let requestBody = JSON.stringify(payload)
  if (files.length) {
    endpoint += '/with-files'
    requestBody = new FormData()
    requestBody.append('payload', JSON.stringify(payload))
    for (const file of files) requestBody.append('files', file)
    delete headers['Content-Type']
  }
  const response = await fetch(endpoint, {
    method: 'POST',
    headers,
    body: requestBody,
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
  const attach = document.getElementById('runner-attach')
  const picker = document.getElementById('runner-file-input')
  attach.disabled = !authRequired
  attach.title = authRequired ? 'Attach UTF-8 text (.txt, .md, .log; 256 KiB each)' : 'Attachments require a token-protected publication'
  picker.accept = '.txt,.md,.log'
  attach.addEventListener('click', () => picker.click())
  document.getElementById('runner-file-input')?.addEventListener('change', async event => {
    const file = event.target.files?.[0]
    if (!file) return
    try {
      queueAttachment(file)
    } catch (error) {
      setStatus(error.message, true)
    }
    event.target.value = ''
  })
  document.getElementById('runner-chat-form').addEventListener('submit', async event => {
    event.preventDefault()
    if (sending) return
    const prompt = document.getElementById('runner-prompt').value.trim()
    if (!prompt) return
    if (attachments.length && !document.getElementById('runner-token')?.value.trim()) {
      setStatus('Enter the publication token before sending files', true)
      return
    }
    sending = true
    attach.disabled = true
    const submit = event.currentTarget.querySelector('button[type="submit"]')
    if (submit) submit.disabled = true
    const files = [...attachments]
    messages.push({ role: 'user', content: prompt })
    renderMessages()
    document.getElementById('runner-prompt').value = ''
    // The answer is shown while it is written; what the run stored replaces it at the end.
    const reply = { role: 'assistant', content: '' }
    try {
      const payload = { prompt, input: prompt, messages }
      const { output } = await invoke(payload, text => {
        if (!messages.includes(reply)) messages.push(reply)
        reply.content = text
        renderMessages()
      }, files)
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
    } finally {
      sending = false
      attach.disabled = !authRequired
      if (submit) submit.disabled = false
    }
  })
}

function setupForm() {
  document.getElementById('runner-form').hidden = false
  const form = document.getElementById('runner-form-fields')
  for (const field of schemaFields()) {
    const label = document.createElement('label')
    label.textContent = field.label || field.name
    // What the browser has a field of its own for gets it; any other type is a text box.
    const kinds = new Map([['boolean', 'checkbox'], ['number', 'number'], ['integer', 'number'], ['date', 'date'], ['email', 'email']])
    const choices = field.type === 'select' && Array.isArray(field.options) ? field.options : null
    const input = document.createElement(choices ? 'select' : kinds.has(field.type) ? 'input' : 'textarea')
    if (input.tagName === 'INPUT') input.type = kinds.get(field.type)
    if (field.type === 'number') input.step = 'any'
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
      // A number left empty is no number, not zero.
      payload[field.name] = field.type === 'boolean' ? Boolean(input.checked)
        : field.type === 'number' || field.type === 'integer' ? (input.value === '' ? null : Number(input.value))
        : input.value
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
