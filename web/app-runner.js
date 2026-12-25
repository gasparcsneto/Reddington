const body = document.body
const slug = body.dataset.slug
const mode = body.dataset.mode === 'form' ? 'form' : 'chat'
const authRequired = body.dataset.auth === 'true'
const messages = []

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
  document.getElementById('runner-chat-form').addEventListener('submit', async event => {
    event.preventDefault()
    const prompt = document.getElementById('runner-prompt').value.trim()
    if (!prompt) return
    messages.push({ role: 'user', content: prompt })
    renderMessages()
    document.getElementById('runner-prompt').value = ''
    try {
      const { output } = await invoke({ prompt, input: prompt, messages })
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
