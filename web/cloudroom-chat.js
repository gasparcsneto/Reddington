const byId = (id) => document.getElementById(id)

export function cloudroomChat({ request, scoped, message, getWorkflowId, getProviders, onTraceNode, onOpenWorkflow, streams }) {
  const state = {
    sessions: [],
    activeId: null,
    detail: null,
    query: '',
    collapsed: false,
    streaming: null,
  }

  function sessions() {
    return state.sessions
  }

  function active() {
    return state.detail
  }

  function currentSession() {
    return state.detail?.session ?? state.detail
  }

  async function refresh() {
    const query = state.query ? `&q=${encodeURIComponent(state.query)}` : ''
    const listed = await request(scoped(`/api/chat/sessions?x=1${query}`), undefined, 'GET')
    state.sessions = listed.sessions ?? []
    if (state.activeId && !state.sessions.some(item => item.id === state.activeId)) {
      state.activeId = state.sessions[0]?.id ?? null
    }
    if (!state.activeId && state.sessions[0]) state.activeId = state.sessions[0].id
    if (state.activeId) {
      state.detail = await request(`/api/chat/sessions/${state.activeId}`, undefined, 'GET')
    } else {
      state.detail = null
    }
    render()
    return state.detail
  }

  async function ensureSession() {
    if (state.activeId) return state.detail
    const workflowId = getWorkflowId?.()
    const created = await request(scoped('/api/chat/sessions'), {
      title: 'Untitled thread',
      mode: workflowId ? 'workflow' : 'direct_model',
      workflow_id: workflowId || undefined,
      provider_id: workflowId ? undefined : 'llama-local',
    })
    state.activeId = created.id
    await refresh()
    return state.detail
  }

  async function createThread() {
    const workflowId = getWorkflowId?.()
    const created = await request(scoped('/api/chat/sessions'), {
      title: 'Untitled thread',
      mode: workflowId ? 'workflow' : 'direct_model',
      workflow_id: workflowId || undefined,
      provider_id: workflowId ? undefined : (getProviders?.()?.[0]?.id ?? 'llama-local'),
    })
    state.activeId = created.id
    await refresh()
    message(`Opened thread ${created.title}.`)
  }

  async function selectThread(id) {
    state.activeId = id
    await refresh()
  }

  async function renameThread(id, title) {
    await request(`/api/chat/sessions/${id}`, { title }, 'PATCH')
    await refresh()
  }

  async function togglePin(session) {
    await request(`/api/chat/sessions/${session.id}`, { pinned: !session.pinned }, 'PATCH')
    await refresh()
  }

  async function deleteThread(id) {
    await request(`/api/chat/sessions/${id}`, undefined, 'DELETE')
    if (state.activeId === id) state.activeId = null
    await refresh()
  }

  async function patchActive(update) {
    if (!state.activeId) await ensureSession()
    await request(`/api/chat/sessions/${state.activeId}`, update, 'PATCH')
    await refresh()
  }

  function syncSendButton() {
    const button = byId('cloudroom-send')
    if (!button) return
    button.textContent = state.streaming ? 'Stop' : 'Send Thread'
    button.dataset.streaming = String(Boolean(state.streaming))
  }

  function appendLive(role, content) {
    const host = byId('cloudroom-messages')
    if (!host) return null
    host.querySelector('.explorer-empty')?.remove()
    const article = document.createElement('article')
    article.className = `cloudroom-message cloudroom-message-${role}`
    const heading = document.createElement('strong')
    heading.textContent = role
    const body = document.createElement('p')
    body.textContent = content
    article.append(heading, body)
    host.append(article)
    host.scrollTop = host.scrollHeight
    return body
  }

  async function send(content, attachments = []) {
    const text = String(content ?? '').trim()
    if (!text) throw new Error('Enter a chat message.')
    await ensureSession()
    const path = `/api/chat/sessions/${state.activeId}/messages`
    if (!streams) {
      const result = await request(path, { content: text, attachments })
      await refresh()
      return result
    }
    const turn = streams.session()
    state.streaming = turn
    syncSendButton()
    let live = null
    let result = null
    let failure = null
    try {
      await streams.events(`${path}/stream`, {
        payload: { content: text, attachments },
        signal: turn.signal,
        onEvent(name, data) {
          if (name === 'start') {
            turn.started(data.stream_id)
            appendLive('user', data.user.content)
            live = appendLive('assistant', '')
            live?.parentElement.setAttribute('data-streaming', 'true')
          }
          if (name === 'token' && live) {
            live.textContent += data.delta
            const host = byId('cloudroom-messages')
            if (host) host.scrollTop = host.scrollHeight
          }
          if (name === 'done') result = data
          if (name === 'error') failure = new Error(data.message)
        },
      })
    } catch (error) {
      if (!turn.stopped) failure = error
    } finally {
      state.streaming = null
      syncSendButton()
      await refresh()
    }
    if (failure) throw failure
    if (result?.cancelled) message('Chat reply stopped.')
    return result
  }

  async function forkFrom(messageId) {
    if (!state.activeId) return
    const forked = await request(`/api/chat/sessions/${state.activeId}/fork`, { from_message_id: messageId })
    state.activeId = forked.session.id
    await refresh()
    message(`Forked thread from ${messageId}.`)
  }

  function exportThread(format) {
    if (!state.activeId) return
    window.open(`/api/chat/sessions/${state.activeId}/export?format=${format}`, '_blank')
  }

  function renderThreadButton(session) {
    const row = document.createElement('div')
    row.className = 'cloudroom-thread'
    row.dataset.session = session.id
    row.setAttribute('aria-pressed', String(session.id === state.activeId))
    const title = document.createElement('button')
    title.type = 'button'
    title.className = 'cloudroom-thread-title'
    title.textContent = session.title
    title.onclick = () => selectThread(session.id).catch(error => message(error.message, true))
    const meta = document.createElement('span')
    meta.textContent = `${session.mode}${session.pinned ? ' · pinned' : ''}`
    const actions = document.createElement('div')
    actions.className = 'cloudroom-thread-actions'
    const rename = document.createElement('button')
    rename.type = 'button'
    rename.textContent = 'Rename'
    rename.onclick = () => {
      const next = window.prompt('Rename thread', session.title)
      if (next) renameThread(session.id, next).catch(error => message(error.message, true))
    }
    const pin = document.createElement('button')
    pin.type = 'button'
    pin.textContent = session.pinned ? 'Unpin' : 'Pin'
    pin.onclick = () => togglePin(session).catch(error => message(error.message, true))
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = 'Delete'
    remove.onclick = () => deleteThread(session.id).catch(error => message(error.message, true))
    const persona = document.createElement('button')
    persona.type = 'button'
    persona.textContent = session.system_prompt ? 'Persona ✓' : 'Persona'
    persona.title = session.system_prompt || 'Set a system prompt for direct-model replies'
    persona.onclick = () => {
      const next = window.prompt('System prompt / persona for this thread (empty clears it)', session.system_prompt ?? '')
      if (next === null) return
      request(`/api/chat/sessions/${session.id}`, { system_prompt: next }, 'PATCH')
        .then(refresh)
        .catch(error => message(error.message, true))
    }
    actions.append(rename, pin, persona, remove)
    row.append(title, meta, actions)
    return row
  }

  function renderThreads() {
    const host = byId('cloudroom-thread-list')
    if (!host) return
    host.replaceChildren()
    const pinned = state.sessions.filter(item => item.pinned)
    const rest = state.sessions.filter(item => !item.pinned)
    if (pinned.length) {
      const heading = document.createElement('p')
      heading.className = 'cloudroom-thread-heading'
      heading.textContent = 'Pinned'
      host.append(heading)
      for (const session of pinned) host.append(renderThreadButton(session))
    }
    const heading = document.createElement('p')
    heading.className = 'cloudroom-thread-heading'
    heading.textContent = 'Threads'
    host.append(heading)
    if (!rest.length && !pinned.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No threads yet. Create one to persist Chat history.'
      host.append(empty)
      return
    }
    for (const session of rest) host.append(renderThreadButton(session))
  }

  function fillModeControls() {
    const session = currentSession()
    const mode = byId('cloudroom-mode')
    const workflow = byId('cloudroom-workflow')
    const provider = byId('cloudroom-provider')
    const model = byId('cloudroom-model')
    if (!mode) return
    mode.value = session?.mode ?? 'workflow'
    if (workflow) {
      const current = getWorkflowId?.() ?? ''
      if (![...workflow.options].some(option => option.value === current) && current) {
        const option = document.createElement('option')
        option.value = current
        option.textContent = current
        workflow.append(option)
      }
      workflow.value = session?.workflow_id ?? current
      workflow.hidden = mode.value !== 'workflow'
    }
    const providers = getProviders?.() ?? []
    if (provider) {
      provider.replaceChildren()
      for (const item of providers) {
        const option = document.createElement('option')
        option.value = item.id
        option.textContent = `${item.name} · ${item.classification} · ${item.locality}`
        provider.append(option)
      }
      provider.value = session?.provider_id ?? providers[0]?.id ?? 'llama-local'
      provider.hidden = mode.value !== 'direct_model'
    }
    if (model) {
      const selected = providers.find(item => item.id === (provider?.value || session?.provider_id))
      model.value = session?.model_id ?? selected?.model_id ?? ''
      model.hidden = mode.value !== 'direct_model'
    }
  }

  function renderMessages() {
    const host = byId('cloudroom-messages')
    if (!host) return
    host.replaceChildren()
    const messages = state.detail?.messages ?? []
    if (!messages.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Send a message to run the linked workflow or a direct model.'
      host.append(empty)
      return
    }
    for (const item of messages) {
      const article = document.createElement('article')
      article.className = `cloudroom-message cloudroom-message-${item.role}`
      article.dataset.message = item.id
      const heading = document.createElement('strong')
      heading.textContent = item.role
      const body = document.createElement('p')
      body.textContent = item.content
      article.append(heading, body)
      if (item.trace_nodes?.length) {
        const traces = document.createElement('div')
        traces.className = 'cloudroom-trace-pills'
        traces.setAttribute('aria-label', 'Canvas node trace')
        for (const node of item.trace_nodes) {
          const pill = document.createElement('button')
          pill.type = 'button'
          pill.className = 'cloudroom-trace-pill'
          pill.dataset.node = node.node_id
          const ok = ['succeeded', 'ok', 'success'].includes(node.status)
          const failed = ['failed', 'error', 'dead_letter'].includes(node.status)
          const mark = ok ? '✓' : failed ? '✕' : '•'
          pill.textContent = `${mark} ${node.label || node.node_id} • ${node.duration_ms ?? 0}ms`
          pill.onclick = () => onTraceNode?.(node.node_id)
          traces.append(pill)
        }
        article.append(traces)
      }
      const fork = document.createElement('button')
      fork.type = 'button'
      fork.className = 'cloudroom-fork'
      fork.textContent = 'Fork from here'
      fork.onclick = () => forkFrom(item.id).catch(error => message(error.message, true))
      article.append(fork)
      host.append(article)
    }
    host.scrollTop = host.scrollHeight
  }

  function render() {
    const sidebar = byId('cloudroom-threads')
    if (sidebar) sidebar.hidden = state.collapsed
    const toggle = byId('cloudroom-threads-toggle')
    if (toggle) toggle.setAttribute('aria-pressed', String(!state.collapsed))
    renderThreads()
    fillModeControls()
    renderMessages()
    const title = byId('cloudroom-thread-title')
    if (title) title.textContent = currentSession()?.title ?? 'No thread selected'
  }

  function bind() {
    byId('cloudroom-new-thread')?.addEventListener('click', () => {
      createThread().catch(error => message(error.message, true))
    })
    byId('cloudroom-thread-search')?.addEventListener('input', event => {
      state.query = event.target.value.trim()
      refresh().catch(error => message(error.message, true))
    })
    byId('cloudroom-threads-toggle')?.addEventListener('click', () => {
      state.collapsed = !state.collapsed
      render()
    })
    byId('cloudroom-export-md')?.addEventListener('click', () => exportThread('markdown'))
    byId('cloudroom-export-json')?.addEventListener('click', () => exportThread('json'))
    byId('cloudroom-mode')?.addEventListener('change', () => {
      const mode = byId('cloudroom-mode').value
      const update = { mode }
      if (mode === 'workflow') update.workflow_id = byId('cloudroom-workflow')?.value || getWorkflowId?.()
      if (mode === 'direct_model') {
        update.provider_id = byId('cloudroom-provider')?.value || getProviders?.()?.[0]?.id || 'llama-local'
        update.model_id = byId('cloudroom-model')?.value || undefined
      }
      patchActive(update).catch(error => message(error.message, true))
    })
    byId('cloudroom-workflow')?.addEventListener('change', () => {
      const workflowId = byId('cloudroom-workflow').value
      patchActive({ mode: 'workflow', workflow_id: workflowId }).catch(error => message(error.message, true))
      if (workflowId) onOpenWorkflow?.(workflowId)
    })
    byId('cloudroom-provider')?.addEventListener('change', () => {
      const providerId = byId('cloudroom-provider').value
      const selected = (getProviders?.() ?? []).find(item => item.id === providerId)
      patchActive({
        mode: 'direct_model',
        provider_id: providerId,
        model_id: selected?.model_id,
      }).catch(error => message(error.message, true))
    })
    byId('cloudroom-model')?.addEventListener('change', () => {
      patchActive({
        mode: 'direct_model',
        provider_id: byId('cloudroom-provider')?.value,
        model_id: byId('cloudroom-model').value,
      }).catch(error => message(error.message, true))
    })
    byId('cloudroom-send')?.addEventListener('click', async () => {
      if (state.streaming) {
        state.streaming.stop()
        return
      }
      try {
        const prompt = byId('cloudroom-prompt')?.value ?? ''
        if (prompt.trim() && byId('cloudroom-prompt')) byId('cloudroom-prompt').value = ''
        await send(prompt)
      } catch (error) {
        message(error.message, true)
      }
    })
  }

  bind()

  return {
    refresh,
    send,
    sessions,
    active,
    ensureSession,
    selectThread,
  }
}
