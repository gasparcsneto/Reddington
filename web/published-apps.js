function copyText(value) {
  return navigator.clipboard?.writeText(value).catch(() => {})
}

function slugFromTitle(title) {
  return String(title ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 64) || 'workflow'
}

// An entry for a client of the Model Context Protocol that reads a URL and
// headers. The key is named by its variable, never written out.
export function mcpClientEntry(origin, slug, authEnv) {
  const server = { type: 'http', url: `${origin}/mcp/${slug}` }
  if (authEnv) server.headers = { Authorization: `Bearer \${${authEnv}}` }
  return JSON.stringify({ mcpServers: { [slug]: server } }, null, 2)
}

function curlExamples(origin, slug, authEnv) {
  const auth = authEnv ? ` \\\n  -H "Authorization: Bearer $${authEnv}"` : ''
  return {
    mcp: mcpClientEntry(origin, slug, authEnv),
    run: `curl -sS ${origin}/api/run/${slug} \\\n  -H "Content-Type: application/json"${auth} \\\n  -H "Idempotency-Key: $(uuidgen)" \\\n  -d '{"prompt":"Hello from Reddington"}'`,
    responses: `curl -sS ${origin}/v1/responses \\\n  -H "Content-Type: application/json"${auth} \\\n  -d '{"model":"reddington/${slug}","input":"Hello from Reddington"}'`,
    chat: `curl -sS ${origin}/v1/chat/completions \\\n  -H "Content-Type: application/json"${auth} \\\n  -d '{"model":"reddington/${slug}","messages":[{"role":"user","content":"Hello from Reddington"}]}'`,
  }
}

export function publishedApps({ request, scoped = path => path, message, getWorkflow, saveWorkflow }) {
  const dialog = document.getElementById('publish-workflow')
  const form = document.getElementById('publish-workflow-form')
  const status = document.getElementById('publish-status')
  const explorerStatus = document.getElementById('published-status')
  const state = { apps: [], current: null }

  function setStatus(text, error = false) {
    if (status) {
      status.textContent = text
      status.dataset.error = String(error)
    }
  }

  function origin() {
    return window.location.origin
  }

  function fillExamples() {
    const slug = document.getElementById('publish-slug')?.value.trim() || 'workflow'
    const authEnv = document.getElementById('publish-auth-env')?.value.trim()
    const examples = curlExamples(origin(), slug, authEnv)
    const run = document.getElementById('publish-curl-run')
    const chat = document.getElementById('publish-curl-chat')
    const mcp = document.getElementById('publish-mcp-entry')
    if (mcp) mcp.textContent = examples.mcp
    const link = document.getElementById('publish-runner-link')
    if (run) run.textContent = examples.run
    if (chat) chat.textContent = examples.chat
    const responses = document.getElementById('publish-curl-responses')
    if (responses) responses.textContent = examples.responses
    if (link) {
      link.href = `/app/${encodeURIComponent(slug)}`
      link.textContent = `Open Runner App · /app/${slug}`
    }
  }

  async function refresh() {
    state.apps = await request(scoped('/api/published'), undefined, 'GET')
    return state.apps
  }

  async function loadCurrent() {
    const workflow = getWorkflow?.()
    if (!workflow?.id) {
      state.current = null
      return null
    }
    try {
      state.current = await request(scoped(`/api/workflows/${encodeURIComponent(workflow.id)}/publish`), undefined, 'GET')
    } catch {
      state.current = null
    }
    return state.current
  }

  // Says which revision a published call runs, and why a newer one is held back.
  function gateLine(gate) {
    if (!gate) return ''
    const tests = gate.tests + (gate.tests === 1 ? ' test' : ' tests')
    const tested = gate.tested_revision
      ? 'revision ' + gate.tested_revision + ' passed them'
      : 'no revision has passed them'
    const served = gate.served_revision
      ? 'calls run revision ' + gate.served_revision
      : 'calls are refused until the tests pass'
    const held = gate.require_tests && gate.reason ? ' (' + gate.reason + ')' : ''
    const mode = gate.require_tests ? 'on' : 'off'
    return tests + '; ' + tested + '. Newest revision: ' + gate.latest_revision +
      '. With the gate ' + mode + ', ' + served + held + '.'
  }

  async function showGate() {
    const line = document.getElementById('publish-gate-status')
    const workflow = getWorkflow?.()
    if (!line || !workflow?.id) return
    try {
      const path = '/api/workflows/' + encodeURIComponent(workflow.id) + '/release-gate'
      line.textContent = gateLine(await request(scoped(path), undefined, 'GET'))
    } catch {
      line.textContent = ''
    }
  }

  function fillForm(workflow, app) {
    document.getElementById('publish-slug').value = app?.slug || slugFromTitle(workflow?.name || workflow?.id)
    document.getElementById('publish-title').value = app?.title || workflow?.name || workflow?.id || ''
    document.getElementById('publish-description').value = app?.description || ''
    document.getElementById('publish-mode').value = app?.mode || 'chat'
    document.getElementById('publish-auth-env').value = app?.auth_env_var || ''
    const gate = document.getElementById('publish-require-tests')
    if (gate) gate.checked = Boolean(app?.require_tests)
    document.getElementById('publish-schema').value = app?.input_schema && Object.keys(app.input_schema).length
      ? JSON.stringify(app.input_schema, null, 2)
      : ''
    fillExamples()
  }

  async function open() {
    const workflow = getWorkflow?.()
    if (!workflow?.id) throw new Error('Save the workflow before publishing.')
    if (saveWorkflow) await saveWorkflow()
    const current = await loadCurrent()
    fillForm(getWorkflow?.() ?? workflow, current)
    await showGate()
    setStatus(current ? `Published as /app/${current.slug}` : 'Publish this saved workflow as a chat or form app.')
    dialog?.showModal()
  }

  function close() {
    dialog?.close()
  }

  async function publish(event) {
    event.preventDefault()
    const workflow = getWorkflow?.()
    if (!workflow?.id) throw new Error('Save the workflow before publishing.')
    const authEnv = document.getElementById('publish-auth-env').value.trim()
    if (authEnv && (!/^[A-Z_][A-Z0-9_]*$/.test(authEnv) || /sk-|Bearer |api_key=/i.test(authEnv))) {
      throw new Error('auth_env_var must be an environment variable name, not a raw token.')
    }
    let inputSchema
    const schemaText = document.getElementById('publish-schema').value.trim()
    if (schemaText) inputSchema = JSON.parse(schemaText)
    const payload = {
      slug: document.getElementById('publish-slug').value.trim(),
      title: document.getElementById('publish-title').value.trim(),
      description: document.getElementById('publish-description').value.trim(),
      mode: document.getElementById('publish-mode').value,
      auth_env_var: authEnv || null,
      enabled: true,
      require_tests: Boolean(document.getElementById('publish-require-tests')?.checked),
    }
    if (inputSchema) payload.input_schema = inputSchema
    const saved = await request(
      scoped(`/api/workflows/${encodeURIComponent(workflow.id)}/publish`),
      payload,
      'POST',
    )
    state.current = saved
    fillExamples()
    await showGate()
    setStatus(`Published ${saved.title} at /app/${saved.slug}`)
    message?.(`Published ${saved.title} as /app/${saved.slug}.`)
    await refresh()
    // The list of published workflows, if it is the one on screen, shows the new one.
    if (state.host?.isConnected && state.intro?.isConnected) paintExplorer(state.host)
    return saved
  }

  async function unpublish(workflowId) {
    await request(scoped(`/api/workflows/${encodeURIComponent(workflowId)}/publish`), undefined, 'DELETE')
    if (state.current?.workflow_id === workflowId) state.current = null
    await refresh()
    message?.('Workflow unpublished.')
  }

  function paintExplorer(host) {
    host.replaceChildren()
    const intro = document.createElement('p')
    intro.className = 'explorer-empty'
    intro.textContent = 'Published workflows expose /api/run/{slug}, /v1/chat/completions, /v1/responses, /app/{slug}, and are MCP tools at /mcp/{slug} (all of a workspace at /mcp).'
    host.append(intro)
    state.host = host
    state.intro = intro
    if (!state.apps.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No published workflows in this workspace.'
      host.append(empty)
    }
    for (const app of state.apps) {
      const card = document.createElement('article')
      card.className = 'explorer-item'
      card.dataset.kind = 'published'
      card.dataset.tab = 'published'
      card.dataset.id = app.slug
      const title = document.createElement('strong')
      title.textContent = app.title
      const meta = document.createElement('span')
      meta.textContent = `${app.slug} · ${app.invocation_count} invocations`
      const badge = document.createElement('span')
      badge.className = `explorer-badge explorer-badge-${app.mode === 'form' ? 'skill' : 'workflow'}`
      badge.textContent = app.mode
      card.append(title, meta, badge)
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const openRunner = document.createElement('button')
      openRunner.type = 'button'
      openRunner.textContent = 'Open Runner'
      openRunner.onclick = event => {
        event.stopPropagation()
        window.open(`/app/${encodeURIComponent(app.slug)}`, '_blank', 'noopener')
      }
      const copyApi = document.createElement('button')
      copyApi.type = 'button'
      copyApi.textContent = 'Copy API'
      copyApi.onclick = async event => {
        event.stopPropagation()
        const examples = curlExamples(origin(), app.slug, app.auth_env_var)
        await copyText(`${examples.run}\n\n${examples.chat}`)
        message?.(`Copied API examples for ${app.slug}.`)
      }
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Unpublish'
      remove.onclick = async event => {
        event.stopPropagation()
        try {
          await unpublish(app.workflow_id)
          renderExplorer(host)
        } catch (error) {
          // There is no status line in this list: the reason used to be shown nowhere.
          if (explorerStatus) {
            explorerStatus.textContent = error.message
            explorerStatus.dataset.error = 'true'
          } else {
            message?.(error.message, true)
          }
        }
      }
      actions.append(openRunner, copyApi, remove)
      card.append(actions)
      host.append(card)
    }
  }

  function renderExplorer(host) {
    paintExplorer(host)
    const token = (state.renderToken = (state.renderToken ?? 0) + 1)
    refresh().then(() => {
      if (token === state.renderToken) paintExplorer(host)
    }).catch(() => {})
  }

  document.getElementById('publish-open')?.addEventListener('click', () => open().catch(error => setStatus(error.message, true)))
  document.getElementById('chat-open-publish')?.addEventListener('click', () => open().catch(error => setStatus(error.message, true)))
  document.getElementById('publish-close')?.addEventListener('click', close)
  document.getElementById('publish-copy-run')?.addEventListener('click', () => copyText(document.getElementById('publish-curl-run').textContent))
  document.getElementById('publish-copy-chat')?.addEventListener('click', () => copyText(document.getElementById('publish-curl-chat').textContent))
  document.getElementById('publish-copy-responses')?.addEventListener('click', () => copyText(document.getElementById('publish-curl-responses').textContent))
  document.getElementById('publish-copy-mcp')?.addEventListener('click', () => copyText(document.getElementById('publish-mcp-entry').textContent))
  // The description of the API, fetched with the caller's own session so it also works with sign-in on.
  document.getElementById('publish-download-openapi')?.addEventListener('click', () => {
    request('/api/openapi.json', undefined, 'GET').then(described => {
      const link = document.createElement('a')
      link.href = URL.createObjectURL(new Blob([JSON.stringify(described, null, 2)], { type: 'application/json' }))
      link.download = 'reddington-openapi.json'
      link.click()
      setTimeout(() => URL.revokeObjectURL(link.href), 1000)
      setStatus(`OpenAPI document saved: ${Object.keys(described.paths).length} paths.`)
    }).catch(error => setStatus(error.message, true))
  })
  form?.addEventListener('submit', event => publish(event).catch(error => setStatus(error.message, true)))
  for (const id of ['publish-slug', 'publish-auth-env']) {
    document.getElementById(id)?.addEventListener('input', fillExamples)
  }

  return { open, close, refresh, renderExplorer, unpublish, apps: () => state.apps }
}
