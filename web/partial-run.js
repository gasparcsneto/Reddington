async function requestKey(workspace, source, revision, target) {
  const bytes = new TextEncoder().encode(JSON.stringify([workspace, source, revision, target]))
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))
  return btoa(String.fromCharCode(...hash)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

export function partialRunButton({ request, getContext, onStarted, onViewRun, message }) {
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = 'Use saved inputs'
  button.onclick = async () => {
    try {
      if (document.getElementById('partial-run-dialog')) return
      const context = getContext()
      if (!context) throw new Error('Open a succeeded run of the saved workflow first.')
      const { source, workspace, target, revision, isCurrent } = context
      const run = context.run ?? await request(`/api/runs/${source}`, undefined, 'GET')
      if (isCurrent && !isCurrent()) return
      if (run.state !== 'succeeded') throw new Error('Saved inputs require a succeeded original run.')

      const dialog = document.createElement('dialog')
      dialog.id = 'partial-run-dialog'
      const title = document.createElement('h2')
      title.id = 'partial-run-title'
      title.textContent = `Use inputs from run #${source}`
      dialog.setAttribute('aria-labelledby', title.id)
      const options = document.createElement('select')
      options.setAttribute('aria-label', 'Step')
      for (const step of run.steps) {
        const entry = document.createElement('option')
        entry.value = entry.textContent = step.node_id
        options.append(entry)
      }
      if (target && ![...options.options].some(entry => entry.value === target)) {
        const entry = document.createElement('option')
        entry.value = entry.textContent = target
        options.append(entry)
      }
      if (target) options.value = target
      const details = document.createElement('p')
      details.setAttribute('role', 'status')
      const execute = document.createElement('button')
      execute.type = 'button'
      execute.textContent = 'Execute step with saved inputs'
      const close = document.createElement('button')
      close.type = 'button'
      close.textContent = 'Close'
      close.onclick = () => dialog.close()
      dialog.addEventListener('close', () => dialog.remove(), { once: true })
      const view = document.createElement('button')
      view.type = 'button'
      view.textContent = 'View execution'
      view.hidden = true
      dialog.append(title, options, details, execute, view, close)
      document.body.append(dialog)
      dialog.showModal()
      const path = `/api/runs/${source}/partial-`
      const query = `?workspace_id=${encodeURIComponent(workspace)}`
      const version = revision ?? run.revision
      let inspected
      let current = 0

      async function inspect() {
        const mutation = ++current
        const selected = options.value
        execute.disabled = true
        view.hidden = true
        inspected = null
        details.textContent = 'Checking saved inputs…'
        try {
          const plan = await request(path + 'preview' + query, { revision: version, target: selected })
          if (mutation !== current || !dialog.open || (isCurrent && !isCurrent())) return
          const lines = [
            plan.reusable.length ? `Reuse: ${plan.reusable.join(', ')}.` : 'No inputs can be reused.',
            plan.recompute.length ? `Recalculate: ${plan.recompute.join(', ')}.` : '',
            plan.skipped?.length ? `Skipped by the saved route: ${plan.skipped.join(', ')}.` : '',
            plan.blocked.length ? `Unavailable for partial execution: ${plan.blocked.join(', ')}.` : '',
          ]
          details.textContent = lines.filter(Boolean).join(' ')
          if (plan.reusable.length && !plan.blocked.length) {
            inspected = selected
            execute.disabled = false
          }
        } catch (error) {
          if (mutation === current && dialog.open) details.textContent = error.message
        }
      }

      options.onchange = inspect
      execute.onclick = async () => {
        if (!inspected || (isCurrent && !isCurrent())) return
        const selected = inspected
        execute.disabled = options.disabled = true
        try {
          const idempotency_key = await requestKey(workspace, source, version, selected)
          if (!dialog.open || (isCurrent && !isCurrent())) return
          const result = await request(path + 'run' + query, { revision: version, target: selected, idempotency_key })
          if (!dialog.open || (isCurrent && !isCurrent())) return
          details.textContent = `Run #${result.run_id} accepted.`
          if (onViewRun) {
            view.hidden = false
            view.onclick = () => {
              if (isCurrent && !isCurrent()) return
              dialog.close()
              onViewRun(result.run_id, run.workflow_id).catch(error => message?.(error.message, true))
            }
          }
          onStarted?.(result.run_id)
        } catch (error) {
          if (dialog.open) details.textContent = error.message
          execute.disabled = false
        } finally {
          options.disabled = false
        }
      }
      await inspect()
    } catch (error) {
      message?.(error.message, true)
    }
  }
  return button
}
