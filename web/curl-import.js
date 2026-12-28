// "Import cURL" in the parameters of an HTTP node: a pasted command becomes
// the node's fields. The command is sent to the server once and is not kept
// in the page afterwards. A credential in it is never imported: the answer
// names it, and the node gets it from a Credential Profile or an env var.
const byId = (id) => document.getElementById(id)

const CREDENTIAL_ADVICE = {
  bearer: () => 'Set "Auth env var" (sent as Authorization: Bearer) or pick a bearer Credential Profile.',
  basic: () => 'Pick a basic-auth Credential Profile for the user and password.',
  header: (name) => `Pick an API-key-header Credential Profile${name ? ` for ${name}` : ''}.`,
  query: (name) => `The key${name ? ` (${name})` : ''} was in the query. No Credential Profile sends a key in the query: check whether the API takes it in a header.`,
}

// The lines shown after an import, in the order a person needs them.
export function curlSummary(read) {
  const lines = [`Imported: ${read.http.method} ${read.http.url}`]
  const credentials = read.left_out.filter((item) => item.reason === 'credential')
  const others = read.left_out.filter((item) => item.reason !== 'credential')
  if (credentials.length) {
    lines.push(`Not imported, because a workflow never stores a credential: ${credentials.map((item) => item.name).join(', ')}.`)
    const advice = CREDENTIAL_ADVICE[read.credential?.kind]
    if (advice) lines.push(advice(read.credential.name))
  }
  for (const item of others) lines.push(`Not imported: ${item.name} (${item.reason}).`)
  lines.push(...read.notes)
  if (read.ignored.length) lines.push(`Options that do not change the request were ignored: ${read.ignored.join(', ')}.`)
  return lines
}

export function curlImport({ request, commit, message }) {
  const box = byId('http-curl-command')
  const result = byId('http-curl-result')
  const button = byId('http-curl-import')
  if (!box || !result || !button) return { reset() {} }
  let shownFor = null

  function say(lines, state) {
    result.replaceChildren(...lines.map((text) => {
      const line = document.createElement('p')
      line.textContent = text
      return line
    }))
    result.dataset.state = state
    result.hidden = lines.length === 0
  }

  // The request only: which credential the node uses and whether it may call
  // private hosts are choices of the node, and stay as they are.
  function fill(http) {
    byId('http-method').value = http.method
    byId('http-url').value = http.url
    byId('http-headers').value = JSON.stringify(http.headers ?? {}, null, 2)
    byId('http-query').value = JSON.stringify(http.query_params ?? {}, null, 2)
    byId('http-body-json').value = http.body_json === undefined ? '' : JSON.stringify(http.body_json, null, 2)
    byId('http-body-text').value = http.body_text ?? ''
    const parts = http.body_multipart ?? []
    byId('http-body-form').value = ''
    byId('http-body-multipart').value = parts.length ? JSON.stringify(parts, null, 2) : ''
    byId('http-forms').open = parts.length > 0
    byId('http-keep-file').checked = false
    byId('http-keep-name').value = ''
    byId('http-response-file').open = false
    byId('http-timeout').value = http.timeout_ms
  }

  button.addEventListener('click', async () => {
    const command = box.value
    if (!command.trim()) {
      say(['Paste a curl command first.'], 'missing')
      return
    }
    button.disabled = true
    try {
      const read = await request('/api/integrations/curl/import', { command })
      fill(read.http)
      commit()
      // The pasted text may hold a credential: it does not stay in the page.
      box.value = ''
      say(curlSummary(read), read.left_out.length ? 'missing' : 'set')
      message?.('The curl command was imported into this HTTP node. Save the workflow to keep it.')
    } catch (error) {
      say([error.message], 'missing')
    } finally {
      button.disabled = false
    }
  })

  return {
    // Called when the form is filled for a node: what was said about another node goes.
    reset(nodeId) {
      if (nodeId === shownFor) return
      shownFor = nodeId
      box.value = ''
      say([], 'set')
      byId('http-curl').open = false
    },
  }
}
