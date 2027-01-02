const replayReasons = {
  owner_required: 'Only an owner can request this replay.',
  supervision_required: 'This replay requires a supervised session.',
  run_open: 'This execution is still open.',
  source_unavailable: 'There is no retained execution to replay.',
  effects_need_reconciliation: 'Reconcile the recorded effects before requesting a replay.',
  unsupported_workflow: 'Safe replay requires a supported local workflow without external effects.',
}

function button(text, action) {
  const control = document.createElement('button')
  control.type = 'button'
  control.textContent = text
  control.onclick = action
  return control
}

// One intent per source run in this tab. Closing the panel, switching surface,
// or reloading after a lost response still sends the same key.
const intents = new Map()

function replayKey(workspace, run) {
  const slot = `reddington.replay.${encodeURIComponent(workspace)}.${run}`
  if (!intents.has(slot)) {
    let saved
    try { saved = sessionStorage.getItem(slot) } catch { /* in-memory fallback */ }
    const key = saved || crypto.randomUUID()
    intents.set(slot, key)
    try { sessionStorage.setItem(slot, key) } catch { /* in-memory fallback */ }
  }
  return intents.get(slot)
}

export function closeRunDiagnostics() {
  document.getElementById('run-diagnostics-dialog')?.close()
}

export function runDiagnosticButton({ apiFetch, runId, workspaceId, isCurrent, onInspect, onObserve }) {
  const control = button('Run diagnostics', async () => {
    if (!isCurrent() || document.getElementById('run-diagnostics-dialog')) return
    const path = `/api/runs/${runId}/diagnostics`
    const scope = `?workspace_id=${encodeURIComponent(workspaceId)}`
    const dialog = document.createElement('dialog')
    dialog.id = 'run-diagnostics-dialog'
    dialog.dataset.runId = String(runId)
    const title = document.createElement('h2')
    title.id = 'run-diagnostics-title'
    title.textContent = `Run #${runId} diagnostics`
    dialog.setAttribute('aria-labelledby', title.id)
    const summary = document.createElement('p')
    summary.dataset.runDiagnosticSummary = ''
    const status = document.createElement('p')
    status.setAttribute('role', 'status')
    const actions = document.createElement('div')
    actions.className = 'run-diagnostics-actions'
    const controller = new AbortController()
    let run
    let busy = false
    let admitted = null
    const current = () => dialog.open && isCurrent()

    const refresh = button('Refresh status', () => load())
    const inspect = button('Inspect timeline', () => navigate(onInspect))
    const observe = button('Observe execution', () => navigate(onObserve))
    const replay = button('Replay failed run', () => mutate('replay'))
    const cancel = button('Cancel execution', () => mutate('cancel'))
    const viewReplay = button('View replay execution', () => navigate(onObserve, admitted))
    const close = button('Close', () => dialog.close())
    close.autofocus = true

    function draw() {
      refresh.disabled = busy
      inspect.hidden = !run || !onInspect
      observe.hidden = !run || !onObserve
      observe.textContent = run?.waiting
        ? (canOpenWait(run) ? 'Resume waiting step…' : 'Observe waiting execution') : 'Observe execution'
      replay.hidden = !run || admitted !== null
      replay.textContent = ['failed', 'dead_letter'].includes(run?.state) ? 'Replay failed run' : 'Replay execution'
      replay.disabled = busy || run?.replay?.eligible !== true
      cancel.hidden = run?.can_cancel !== true
      cancel.disabled = busy
      viewReplay.hidden = admitted === null || !onObserve
      inspect.disabled = observe.disabled = viewReplay.disabled = busy
      if (!run) {
        summary.textContent = ''
        return
      }
      const state = run.waiting ? `waiting (${run.state.replaceAll('_', ' ')})` : run.state.replaceAll('_', ' ')
      summary.textContent = [
        `Workflow ${run.workflow_id}`,
        `Workspace ${workspaceId}`,
        `Revision ${run.revision}`,
        run.source.replaceAll('_', ' '),
        state,
        run.attempt == null ? '' : `attempt ${run.attempt}`,
      ].filter(Boolean).join(' · ')
    }

    function canOpenWait(view) {
      return view.waiting && view.state === 'running' && view.can_cancel === true
    }

    async function navigate(open, id = runId) {
      if (!current() || busy || !run || !open) return
      const { workflow_id } = run
      busy = true
      draw()
      try {
        await open(id, workflow_id, workspaceId, id === runId && canOpenWait(run), current)
        if (current()) dialog.close()
      } catch {
        if (current()) status.textContent = 'Execution view is unavailable. Refresh its status and try again.'
      } finally {
        busy = false
        if (current()) draw()
      }
    }

    async function load(notice = '') {
      if (!current() || busy) return
      busy = true
      draw()
      status.textContent = 'Checking saved execution…'
      try {
        const response = await apiFetch(path + scope, { signal: controller.signal })
        if (!response.ok) throw new Error('Diagnostics unavailable')
        const view = await response.json()
        if (!current()) return
        if (String(view.run_id) !== String(runId) || view.workspace_id !== workspaceId) throw new Error('Run scope changed')
        run = view
        const reason = run.replay?.eligible ? '' : (replayReasons[run.replay?.reason] || 'Replay is unavailable for this execution.')
        status.textContent = [notice, reason].filter(Boolean).join(' ')
      } catch {
        if (!current()) return
        run = null
        status.textContent = 'Run diagnostics are unavailable in this workspace.'
      } finally {
        busy = false
        if (current()) draw()
      }
    }

    async function mutate(operation) {
      if (!current() || busy || !run) return
      if (operation === 'replay' && (!run.replay?.eligible || admitted !== null)) return
      if (operation === 'cancel' && !run.can_cancel) return
      const verb = operation === 'replay' ? 'Replay' : 'Cancel'
      if (!window.confirm(`${verb} run #${runId}?`)) return
      busy = true
      draw()
      let notice
      try {
        const headers = operation === 'replay' ? { 'Idempotency-Key': replayKey(workspaceId, runId) } : {}
        const response = await apiFetch(`${path}/${operation}${scope}`, {
          method: 'POST', headers, signal: controller.signal,
        })
        if (!current()) return
        if (!response.ok) {
          notice = `${verb} was refused. Review the current execution state.`
        } else if (operation === 'replay') {
          const result = await response.json()
          if (!current()) return
          admitted = result.run_id
          notice = `Replay accepted as run #${admitted}.`
        } else {
          notice = 'Cancellation requested.'
        }
      } catch {
        notice = operation === 'replay'
          ? 'Replay response was lost. Retrying here uses the same request key.'
          : 'Cancellation response was lost. Check the saved state.'
      } finally {
        busy = false
      }
      if (current()) await load(notice)
    }

    actions.append(refresh, inspect, observe, replay, cancel, viewReplay, close)
    dialog.append(title, summary, status, actions)
    dialog.addEventListener('close', () => {
      controller.abort()
      dialog.remove()
    }, { once: true })
    draw()
    document.body.append(dialog)
    dialog.showModal()
    await load()
  })
  control.dataset.runDiagnosticsFor = String(runId)
  return control
}
