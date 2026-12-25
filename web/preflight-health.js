const byId = (id) => document.getElementById(id)

export function preflightHealth({ request, scoped, getGraph, getWorkspaceId, jumpToNode, message }) {
  const dialog = byId('preflight-health')
  const status = byId('preflight-status')
  const summary = byId('preflight-summary')
  const list = byId('preflight-check-list')

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = error ? 'true' : 'false'
  }

  function close() {
    dialog?.close()
  }

  async function open() {
    if (!dialog) return
    dialog.showModal()
    const source = document.getElementById('error-workflow-id')
    const target = document.getElementById('preflight-error-workflow')
    if (source && target) {
      target.replaceChildren(...[...source.options].map(option => option.cloneNode(true)))
      target.value = source.value
    }
    await run()
  }

  async function run() {
    const graph = getGraph?.()
    if (!graph) {
      setStatus('Open a workflow before running preflight.', true)
      return
    }
    setStatus('Running preflight…')
    try {
      const report = await request('/api/workflows/preflight', {
        workspace_id: getWorkspaceId?.() ?? 'default',
        graph,
      })
      render(report)
      setStatus(report.ok ? 'Preflight passed.' : 'Preflight found issues.')
    } catch (error) {
      setStatus(error.message, true)
      message?.(error.message, true)
    }
  }

  function render(report) {
    if (summary) {
      summary.replaceChildren()
      for (const [label, value, kind] of [
        ['Pass', report.summary?.pass ?? 0, 'pass'],
        ['Warn', report.summary?.warn ?? 0, 'warn'],
        ['Fail', report.summary?.fail ?? 0, 'fail'],
      ]) {
        const badge = document.createElement('span')
        badge.className = `preflight-badge preflight-badge-${kind}`
        badge.textContent = `${label} ${value}`
        summary.append(badge)
      }
    }
    if (!list) return
    list.replaceChildren()
    const order = { fail: 0, warn: 1, pass: 2 }
    const checks = [...(report.checks ?? [])].sort((left, right) => (order[left.severity] ?? 9) - (order[right.severity] ?? 9))
    for (const check of checks) {
      const item = document.createElement('li')
      item.className = 'preflight-check'
      item.dataset.severity = check.severity
      const heading = document.createElement('strong')
      heading.textContent = `${check.severity.toUpperCase()} · ${check.code}`
      const body = document.createElement('p')
      body.textContent = check.message
      const hint = document.createElement('p')
      hint.className = 'preflight-remediation'
      hint.textContent = check.remediation
      item.append(heading, body, hint)
      if (check.node_id) {
        const jump = document.createElement('button')
        jump.type = 'button'
        jump.textContent = 'Jump to Node'
        jump.onclick = () => {
          close()
          jumpToNode?.(check.node_id)
        }
        item.append(jump)
      }
      list.append(item)
    }
  }

  byId('preflight-close')?.addEventListener('click', close)
  byId('preflight-open')?.addEventListener('click', () => open())
  byId('preflight-rerun')?.addEventListener('click', () => run())
  dialog?.addEventListener('click', (event) => {
    if (event.target === dialog) close()
  })

  return { open, close, run }
}
