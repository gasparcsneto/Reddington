const byId = (id) => document.getElementById(id)

export function runDiff({ request, message, highlightNodes }) {
  const state = { selected: [], report: null }

  function toggle(runId, checked) {
    const id = Number(runId)
    state.selected = state.selected.filter(item => item !== id)
    if (checked) state.selected.push(id)
    if (state.selected.length > 2) state.selected.shift()
    const button = byId('compare-runs')
    if (button) button.disabled = state.selected.length !== 2
  }

  function selected() {
    return [...state.selected]
  }

  function render(report) {
    const summary = byId('run-diff-summary')
    const list = byId('run-diff-nodes')
    if (summary) {
      summary.replaceChildren()
      const delta = document.createElement('p')
      delta.textContent = `Status ${report.summary.status_a} → ${report.summary.status_b} · latency Δ ${report.summary.duration_delta_ms} ms · cost Δ $${Number(report.summary.cost_delta_usd ?? 0).toFixed(4)} · ${report.summary.changed_nodes_count} changed / ${report.summary.same_nodes_count} unchanged`
      summary.append(delta)
    }
    if (!list) return
    list.replaceChildren()
    for (const node of report.nodes ?? []) {
      const row = document.createElement('article')
      row.className = 'run-diff-node'
      row.dataset.diff = node.diff_status
      const title = document.createElement('strong')
      title.textContent = `${node.node_id} · ${node.node_kind}`
      const badge = document.createElement('span')
      badge.className = `diff-badge diff-${node.diff_status}`
      badge.textContent = String(node.diff_status || 'changed').toUpperCase()
      const meta = document.createElement('span')
      meta.textContent = `A ${node.status_a ?? '—'} · B ${node.status_b ?? '—'} · Δ ${node.duration_delta_ms} ms`
      const columns = document.createElement('div')
      columns.className = 'run-diff-columns'
      const left = document.createElement('pre')
      left.textContent = JSON.stringify(node.output_a ?? null, null, 2)
      const right = document.createElement('pre')
      right.textContent = JSON.stringify(node.output_b ?? null, null, 2)
      columns.append(left, right)
      row.append(title, badge, meta, columns)
      if (node.diff_snippet) {
        const snippet = document.createElement('pre')
        snippet.className = 'run-diff-snippet'
        snippet.textContent = node.diff_snippet
        row.append(snippet)
      }
      list.append(row)
    }
  }

  async function compare(runA, runB) {
    const a = runA ?? state.selected[0]
    const b = runB ?? state.selected[1]
    if (!a || !b) throw new Error('Select two runs to compare.')
    const report = await request(`/api/runs/compare?run_a=${encodeURIComponent(a)}&run_b=${encodeURIComponent(b)}`, undefined, 'GET')
    state.report = report
    const modal = byId('run-diff-modal')
    if (modal) modal.hidden = false
    render(report)
    return report
  }

  function close() {
    const modal = byId('run-diff-modal')
    if (modal) modal.hidden = true
  }

  function highlightChanged() {
    const ids = (state.report?.nodes ?? [])
      .filter(node => node.diff_status !== 'unchanged')
      .map(node => node.node_id)
    highlightNodes?.(ids)
    message?.(`Highlighted ${ids.length} changed node${ids.length === 1 ? '' : 's'} on the canvas.`)
  }

  function bind() {
    byId('compare-runs')?.addEventListener('click', async () => {
      try {
        await compare()
      } catch (error) {
        message?.(error.message, true)
      }
    })
    byId('run-diff-close')?.addEventListener('click', () => close())
    byId('run-diff-highlight')?.addEventListener('click', () => highlightChanged())
  }

  bind()

  return { toggle, selected, compare, close, highlightChanged, state: () => state }
}
