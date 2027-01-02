const LIVE_TYPES = new Set([
  'run_started',
  'node_started',
  'node_retried',
  'approval_required',
  'approval_resolved',
  'node_completed',
  'node_not_run',
  'node_failed',
  'run_completed',
])

function scoped(path, workspaceId) {
  const join = path.includes('?') ? '&' : '?'
  return `${path}${join}workspace_id=${encodeURIComponent(workspaceId || 'default')}`
}

export function studioLive({ request, apiFetch, graph, onWorkspaceChanging, onWorkspaceChange, onApprovalsChange }) {
  const state = {
    workspaceId: localStorage.getItem('reddington.workspace') || 'default',
    workspaces: [],
    approvals: [],
    live: {},
    stream: null,
  }

  function workspaceId() {
    return state.workspaceId
  }

  function withWorkspace(path) {
    return scoped(path, state.workspaceId)
  }

  async function refreshWorkspaces() {
    state.workspaces = await request('/api/workspaces', undefined, 'GET')
    if (!state.workspaces.some(item => item.id === state.workspaceId)) {
      state.workspaceId = 'default'
    }
    renderSwitcher()
    return state.workspaces
  }

  async function refreshApprovals() {
    state.approvals = await request(withWorkspace('/api/approvals'), undefined, 'GET')
    renderInbox()
    onApprovalsChange?.(pendingApprovals())
    return state.approvals
  }

  function pendingApprovals() {
    return state.approvals.filter(item => item.state === 'awaiting_approval')
  }

  function renderSwitcher() {
    const select = document.getElementById('workspace-switcher')
    if (!select) return
    select.replaceChildren()
    for (const workspace of state.workspaces) {
      const option = document.createElement('option')
      option.value = workspace.id
      option.textContent = workspace.name
      option.selected = workspace.id === state.workspaceId
      select.append(option)
    }
  }

  function renderInbox() {
    const badge = document.getElementById('approvals-badge')
    const list = document.getElementById('approvals-inbox-list')
    const pending = pendingApprovals()
    if (badge) {
      badge.hidden = pending.length === 0
      badge.textContent = String(pending.length)
    }
    if (!list) return
    list.replaceChildren()
    const items = state.approvals.length ? state.approvals : []
    if (!items.length) {
      const empty = document.createElement('li')
      empty.className = 'approvals-empty'
      empty.textContent = 'No approval gates in this workspace.'
      list.append(empty)
      return
    }
    for (const item of items) {
      const row = document.createElement('li')
      row.className = 'approvals-item'
      row.dataset.state = item.state
      const title = document.createElement('strong')
      title.textContent = `${item.workflow_id} · run #${item.run_id} · ${item.node_id}`
      const meta = document.createElement('p')
      meta.textContent = `${item.node_kind} · ${item.permission_mode.replaceAll('_', ' ')} · ${item.action_preview}`
      const badges = document.createElement('div')
      badges.className = 'approvals-badges'
      if (item.provider_id) {
        const provider = document.createElement('span')
        provider.className = 'explorer-badge'
        provider.textContent = item.provider_id
        badges.append(provider)
      }
      if (item.model_class) {
        const model = document.createElement('span')
        model.className = `explorer-badge explorer-badge-${item.model_class}`
        model.textContent = item.model_class
        badges.append(model)
      }
      const stamp = document.createElement('time')
      stamp.dateTime = new Date(item.created_at).toISOString()
      stamp.textContent = new Date(item.created_at).toLocaleString()
      row.append(title, meta, badges, stamp)
      if (item.state === 'awaiting_approval') {
        const note = document.createElement('input')
        note.maxLength = 512
        note.placeholder = 'Optional reviewer note'
        note.setAttribute('aria-label', `Reviewer note for ${item.node_id}`)
        const actions = document.createElement('div')
        actions.className = 'approvals-actions'
        const approve = document.createElement('button')
        approve.type = 'button'
        approve.className = 'primary'
        approve.textContent = 'Approve & Resume'
        approve.onclick = () => decide(item, 'approve', note.value)
        const deny = document.createElement('button')
        deny.type = 'button'
        deny.textContent = 'Deny'
        deny.onclick = () => decide(item, 'deny', note.value)
        actions.append(approve, deny)
        row.append(note, actions)
      } else {
        const outcome = document.createElement('p')
        outcome.textContent = `${item.state}${item.reviewer ? ` · ${item.reviewer}` : ''}`
        row.append(outcome)
        if (item.reviewer_note) {
          const note = document.createElement('p')
          note.textContent = item.reviewer_note
          row.append(note)
        }
      }
      list.append(row)
    }
  }

  async function decide(item, action, note) {
    await request(`/api/approvals/${item.run_id}/${encodeURIComponent(item.node_id)}/${action}`, {
      note: note?.trim() || undefined,
    })
    await refreshApprovals()
    onApprovalsChange?.(pendingApprovals(), item, action)
  }

  async function switchWorkspace(id) {
    const next = id || 'default'
    if (next !== state.workspaceId) {
      if (state.stream?.workspace) stopLive()
      onWorkspaceChanging?.()
    }
    state.workspaceId = next
    localStorage.setItem('reddington.workspace', state.workspaceId)
    renderSwitcher()
    for (const panel of document.querySelectorAll('[data-dispatch-receipts]')) panel.remove()
    await refreshApprovals()
    const current = state.workspaces.find(item => item.id === state.workspaceId)
    await onWorkspaceChange?.(state.workspaceId, current)
  }

  async function createWorkspace(draft) {
    const created = await request('/api/workspaces', draft)
    await refreshWorkspaces()
    await switchWorkspace(created.id)
    return created
  }

  function paintLive(graphRoot) {
    const root = graphRoot || graph?.()
    if (!root) return
    for (const element of root.children) {
      element.classList.remove('run-running', 'run-awaiting', 'run-live-ok', 'run-live-error', 'run-live-retried')
      const status = state.live[element.dataset.node]
      if (!status) continue
      if (status === 'running' || status === 'approved') element.classList.add('run-running')
      if (status === 'awaiting_approval' || status === 'waiting_human') element.classList.add('run-awaiting')
      if (status === 'ok' || status === 'completed') element.classList.add('run-live-ok')
      if (status === 'retried') element.classList.add('run-live-retried')
      if (status === 'error') element.classList.add('run-live-error')
    }
  }

  function statusFromKind(kind) {
    if (kind === 'step.claimed') return 'running'
    if (kind === 'step.retry_scheduled') return 'retried'
    if (kind === 'step.approval_required') return 'awaiting_approval'
    if (kind === 'step.waiting_human') return 'waiting_human'
    if (kind === 'step.permission_approved' || kind === 'step.mcp_approved') return 'approved'
    if (kind === 'step.permission_denied' || kind === 'step.dead_letter') return 'error'
    if (kind === 'step.succeeded' || kind === 'step.planned' || kind === 'step.continued' || kind === 'step.error_routed' || kind === 'step.skipped') return 'ok'
    return null
  }

  function applyLiveEvent(event, { refresh = true } = {}) {
    // `run.stop_after` names the node a run stops after: nothing happened at it yet.
    const status = event.kind === 'run.stop_after' ? null : event.status || statusFromKind(event.kind)
    // A node the run did not run stays unmarked, whatever its step records next.
    if (event.node_id && status && state.live[event.node_id] !== 'not_run') state.live[event.node_id] = status
    paintLive()
    if (refresh && (event.type === 'approval_required' || event.type === 'approval_resolved' || event.type === 'run_completed' || event.kind === 'step.permission_approved' || event.kind === 'step.approval_required')) {
      refreshApprovals().catch(() => {})
    }
  }

  function stopLive() {
    state.stream?.close()
    state.stream = null
  }

  async function watchRun(runId, onEvent) {
    stopLive()
    state.live = {}
    paintLive()
    const path = `/api/runs/${runId}/events`
    if (apiFetch) {
      const controller = new AbortController()
      const source = { close: () => controller.abort() }
      state.stream = source
      const response = await apiFetch(path, {
        signal: controller.signal,
        headers: { Accept: 'text/event-stream' },
      })
      if (!response.ok || !response.body) throw new Error('Live updates are unavailable.')
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader()
      ;(async () => {
        let buffer = ''
        try {
          for (;;) {
            const chunk = await reader.read()
            if (chunk.done) break
            buffer += chunk.value
            const frames = buffer.split('\n\n')
            buffer = frames.pop()
            for (const frame of frames) {
              const data = frame.split('\n').find(line => line.startsWith('data: '))
              if (!data) continue
              const event = JSON.parse(data.slice(6))
              applyLiveEvent(event)
              await onEvent?.(event)
            }
          }
        } catch (error) {
          if (!controller.signal.aborted) throw error
        }
      })()
      return source
    }
    const source = new EventSource(path)
    state.stream = source
    const handle = event => {
      const payload = JSON.parse(event.data)
      applyLiveEvent(payload)
      onEvent?.(payload)
    }
    for (const type of LIVE_TYPES) source.addEventListener(type, handle)
    source.addEventListener('run_event', handle)
    source.addEventListener('store_error', () => stopLive())
    return source
  }

  // The diagnostic observer reconnects to persisted run events, keeping
  // its cursor for this run and workspace across a broken connection.
  async function watchScopedRun(runId, workspace, onEvent, onGap) {
    stopLive()
    state.live = {}
    paintLive()
    const controller = new AbortController()
    const source = { workspace, close: () => controller.abort() }
    state.stream = source
    const { signal } = controller
    const path = scoped(`/api/runs/${runId}/events/stream`, workspace)
    let cursor = 0n
    for (let attempt = 0; attempt < 2 && !signal.aborted; attempt++) {
      const headers = { Accept: 'text/event-stream' }
      if (cursor > 0n) headers['Last-Event-ID'] = String(cursor)
      const response = await apiFetch(path, { signal, headers }).catch(error => {
        if (signal.aborted || attempt === 1) throw error
        return null
      })
      if (!response) continue
      if (!response.ok || !response.body) throw new Error('Live updates are unavailable.')
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader()
      try {
        let buffer = ''
        for (;;) {
          const chunk = await reader.read()
          if (chunk.done) break
          buffer += chunk.value
          const frames = buffer.split('\n\n')
          buffer = frames.pop()
          for (const frame of frames) {
            if (signal.aborted || state.stream !== source || state.workspaceId !== workspace) return
            const lines = frame.split('\n')
            if (lines.includes('event: cursor_gap')) {
              cursor = 0n
              state.live = {}
              paintLive()
              onGap()
              continue
            }
            if (lines.includes('event: store_error')) throw new Error('Live updates are unavailable.')
            const id = lines.find(line => line.startsWith('id: '))?.slice(4)
            const data = lines.find(line => line.startsWith('data: '))?.slice(6)
            if (!data || !id || !/^\d+$/.test(id)) continue
            const sequence = BigInt(id)
            if (sequence <= cursor) continue
            const event = JSON.parse(data)
            cursor = sequence
            await onEvent(event)
          }
        }
      } catch (error) {
        if (signal.aborted || state.stream !== source) return
        if (attempt === 1) throw error
      } finally {
        await reader.cancel().catch(() => {})
      }
    }
    if (!signal.aborted && state.stream === source) {
      throw new Error('Live updates paused. Open run diagnostics to reconnect.')
    }
  }

  function bindChrome() {
    const select = document.getElementById('workspace-switcher')
    if (select) {
      select.onchange = () => switchWorkspace(select.value)
    }
    const create = document.getElementById('workspace-create')
    const dialog = document.getElementById('workspace-dialog')
    const form = document.getElementById('workspace-form')
    if (create && dialog) {
      create.onclick = () => dialog.showModal()
    }
    if (form && dialog) {
      form.onsubmit = async event => {
        event.preventDefault()
        await createWorkspace({
          id: document.getElementById('workspace-create-id').value.trim(),
          name: document.getElementById('workspace-create-name').value.trim(),
          description: document.getElementById('workspace-create-description').value.trim(),
          default_permission_mode: document.getElementById('workspace-create-mode').value,
        })
        form.reset()
        dialog.close()
      }
      document.getElementById('workspace-dialog-cancel')?.addEventListener('click', () => dialog.close())
    }
    const inbox = document.getElementById('approvals-inbox')
    const toggle = document.getElementById('toggle-approvals')
    if (toggle && inbox) {
      toggle.onclick = () => {
        inbox.hidden = !inbox.hidden
        toggle.setAttribute('aria-pressed', String(!inbox.hidden))
      }
    }
    document.getElementById('approvals-close')?.addEventListener('click', () => {
      if (inbox) inbox.hidden = true
      toggle?.setAttribute('aria-pressed', 'false')
    })
  }

  async function openInbox() {
    const inbox = document.getElementById('approvals-inbox')
    const toggle = document.getElementById('toggle-approvals')
    if (inbox) inbox.hidden = false
    toggle?.setAttribute('aria-pressed', 'true')
    await refreshApprovals()
  }

  bindChrome()

  return {
    workspaceId,
    withWorkspace,
    refreshWorkspaces,
    refreshApprovals,
    openInbox,
    switchWorkspace,
    createWorkspace,
    watchRun,
    watchScopedRun,
    stopLive,
    paintLive,
    applyLiveEvent,
    pendingApprovals,
    workspaces: () => state.workspaces,
    currentWorkspace: () => state.workspaces.find(item => item.id === state.workspaceId) ?? null,
    clearLive: () => {
      state.live = {}
      paintLive()
    },
  }
}
