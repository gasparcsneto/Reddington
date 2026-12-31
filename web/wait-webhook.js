const GRANT_TTL_MS = 15 * 60 * 1000
let modeRequest

function enabled(request) {
  modeRequest ??= request('/api/workflow-webhook-mode', undefined, 'GET')
    .then(mode => mode.enabled)
    .catch(() => {
      modeRequest = undefined
      return false
    })
  return modeRequest
}

function field(label, fieldValue) {
  const wrapper = document.createElement('label')
  wrapper.append(label)
  const input = document.createElement('input')
  input.readOnly = true
  input.autocomplete = 'off'
  input.spellcheck = false
  input.value = fieldValue
  wrapper.append(input)
  return wrapper
}

async function makeToken() {
  const bytes = crypto.getRandomValues(new Uint8Array(32))
  const token = btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))
  bytes.fill(0)
  const verifier = [...hash].map(byte => byte.toString(16).padStart(2, '0')).join('')
  return { token, verifier }
}

function option(value) {
  const item = document.createElement('option')
  item.value = item.textContent = value
  return item
}

export function waitWebhookButton({ request, runId, workspaceId, knownNode, isCurrent = () => true }) {
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = 'Wait webhook'
  button.hidden = true
  enabled(request).then(on => { button.hidden = !on })
  button.onclick = async () => {
    if (!isCurrent() || document.getElementById('wait-webhook-dialog')) return
    const dialog = document.createElement('dialog')
    dialog.id = 'wait-webhook-dialog'
    const title = document.createElement('h2')
    title.id = 'wait-webhook-title'
    title.textContent = `Run #${runId} wait webhook`
    dialog.setAttribute('aria-labelledby', title.id)
    const node = document.createElement('select')
    node.setAttribute('aria-label', 'Waiting step')
    const response = document.createElement('select')
    const responseLabel = document.createElement('label')
    responseLabel.append('Callback response ', response)
    for (const [code, name] of [['204', '204 · No content'], ['200', '200 · JSON'], ['202', '202 · JSON']]) {
      const item = option(code)
      item.textContent = name
      response.append(item)
    }
    const responseBody = document.createElement('textarea')
    responseBody.rows = 2
    responseBody.maxLength = 4096
    responseBody.value = '{}'
    const bodyLabel = document.createElement('label')
    bodyLabel.append('Response JSON ', responseBody)
    bodyLabel.hidden = true
    response.onchange = () => { bodyLabel.hidden = response.value === '204' }
    const grant = document.createElement('button')
    grant.type = 'button'
    grant.textContent = 'Create one-time webhook'
    const revoke = document.createElement('button')
    revoke.type = 'button'
    revoke.textContent = 'Revoke webhook'
    const close = document.createElement('button')
    close.type = 'button'
    close.textContent = 'Close'
    close.onclick = () => dialog.close()
    const output = document.createElement('div')
    const status = document.createElement('p')
    status.setAttribute('role', 'status')
    dialog.append(title, node, responseLabel, bodyLabel, grant, revoke, output, status, close)
    dialog.addEventListener('close', () => dialog.remove(), { once: true })
    node.onchange = () => output.replaceChildren()

    function busy(value) {
      node.disabled = value
      response.disabled = responseBody.disabled = value
      grant.disabled = revoke.disabled = value || !node.value
    }

    function manage(method) {
      return async () => {
        if (!isCurrent() || !node.value) return
        const selection = node.value
        const path = `/api/runs/${runId}/waits/${encodeURIComponent(selection)}/webhook-grant`
        busy(true)
        output.replaceChildren()
        try {
          if (method === 'DELETE') {
            await request(path, { workspace_id: workspaceId }, method)
            if (dialog.open && isCurrent()) status.textContent = 'Webhook revoked.'
          } else {
            let reply
            if (response.value !== '204') {
              const body = JSON.parse(responseBody.value)
              if (!body || Array.isArray(body) || typeof body !== 'object') {
                throw new Error('Response JSON must be an object.')
              }
              reply = { status: Number(response.value), body }
            }
            const { token, verifier } = await makeToken()
            if (!dialog.open || !isCurrent()) return
            const saved = await request(path, { workspace_id: workspaceId, verifier, ttl_ms: GRANT_TTL_MS, response: reply }, method)
            if (!dialog.open || !isCurrent()) return
            output.append(
              field('POST address', `${location.origin}/api/webhooks/local/v1/waits/${runId}/${encodeURIComponent(selection)}`),
              field('Authorization header', `Bearer ${token}`),
            )
            status.textContent = `Expires at ${new Date(saved.expires_ms).toLocaleTimeString()}. Copy the authorization before closing.`
          }
        } catch (error) {
          if (dialog.open && isCurrent()) status.textContent = error.message
        } finally {
          busy(false)
        }
      }
    }

    grant.onclick = manage('PUT')
    revoke.onclick = manage('DELETE')
    document.body.append(dialog)
    dialog.showModal()
    busy(true)
    status.textContent = 'Loading waiting steps…'
    try {
      const run = knownNode
        ? { steps: [{ node_id: knownNode, state: 'sleeping', wait_for_signal: true }] }
        : await request(`/api/runs/${runId}`, undefined, 'GET')
      if (!dialog.open || !isCurrent()) return
      for (const step of run.steps) {
        if (step.state === 'sleeping' && step.wait_for_signal) node.append(option(step.node_id))
      }
      status.textContent = node.options.length ? '' : 'No step is waiting for an external signal.'
    } catch (error) {
      if (dialog.open && isCurrent()) status.textContent = error.message
    } finally {
      busy(false)
    }
  }
  return button
}
