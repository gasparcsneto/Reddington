const states = {
  started: 'In progress',
  acknowledged: 'Reply received',
  indeterminate: 'Requires reconciliation',
  not_sent: 'Not sent',
}

function workspaceId() {
  return document.getElementById('workspace-switcher')?.value || 'default'
}

export function dispatchReceipts(request, runId, nodeId) {
  if (!runId || document.body.dataset.role !== 'owner') return null
  const workspace = workspaceId()
  const panel = document.createElement('details')
  panel.dataset.dispatchReceipts = String(runId)
  const caption = document.createElement('summary')
  caption.textContent = 'Effect receipts'
  const items = document.createElement('ul')
  const status = document.createElement('p')
  status.setAttribute('role', 'status')
  const older = document.createElement('button')
  older.textContent = 'Load earlier receipts'
  older.type = 'button'
  older.hidden = true
  panel.append(caption, items, status, older)
  let before = null
  let generation = 0

  function current(ticket) {
    return ticket === generation && panel.open && panel.isConnected &&
      workspaceId() === workspace && document.body.dataset.role === 'owner'
  }

  async function load(reset) {
    if (reset) {
      items.replaceChildren()
      before = null
    }
    const ticket = ++generation
    if (!current(ticket)) return
    const params = new URLSearchParams({ workspace_id: workspace })
    if (nodeId) params.set('node_id', nodeId)
    if (before != null) params.set('before', String(before))
    status.textContent = 'Loading receipts…'
    older.disabled = true
    try {
      const page = await request(`/api/runs/${encodeURIComponent(runId)}/dispatch-receipts?${params}`, undefined, 'GET')
      if (!current(ticket)) return
      for (const receipt of page.receipts) {
        const row = document.createElement('li')
        const id = document.createElement('code')
        id.textContent = receipt.operation_id
        const label = [receipt.kind === 'http_request' ? 'HTTP' : 'MCP', receipt.connector,
          receipt.target, states[receipt.state] ?? receipt.state].filter(Boolean).join(' · ')
        row.append(`${label} · ${receipt.node_id} · Attempt ${receipt.attempt}, dispatch ${receipt.position} · `, id)
        items.append(row)
      }
      before = page.next_before
      older.hidden = before == null
      status.textContent = items.childElementCount ? '' : 'No recorded effects.'
    } catch (error) {
      if (current(ticket)) status.textContent = error.message
    } finally {
      if (current(ticket)) older.disabled = false
    }
  }

  panel.addEventListener('toggle', () => {
    if (panel.open) void load(true)
    else generation += 1
  })
  older.onclick = () => { if (before != null) void load(false) }
  return panel
}
