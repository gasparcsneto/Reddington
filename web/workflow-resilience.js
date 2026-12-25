const STATUS_LABEL = {
  ok: 'ok',
  retried: 'retried',
  error: 'error',
  skipped: 'skipped',
  planned: 'planned',
}

export function workflowResilience({ request }) {
  const state = { telemetry: null, visible: true }

  function nodeRecord(nodeId) {
    return state.telemetry?.nodes?.find(node => node.node_id === nodeId) ?? null
  }

  function paint(graph) {
    if (!graph) return
    for (const element of graph.children) {
      element.classList.remove('run-ok', 'run-retried', 'run-error', 'run-skipped', 'run-planned')
      element.querySelector('.run-telemetry')?.remove()
      if (!state.visible || !state.telemetry) continue
      const record = nodeRecord(element.dataset.node)
      if (!record) continue
      element.classList.add(`run-${record.status}`)
      const pill = document.createElement('span')
      pill.className = 'run-telemetry'
      const retry = record.retry_count ? ` · retry ${record.retry_count}` : ''
      pill.textContent = `${STATUS_LABEL[record.status] ?? record.status} · ${record.duration_ms}ms${retry}${record.pinned ? ' · Pinned' : ''}`
      element.append(pill)
    }
  }

  function renderInspector(nodeId) {
    const panel = document.getElementById('node-telemetry')
    if (!panel) return
    const record = nodeId ? nodeRecord(nodeId) : null
    if (!record) {
      panel.textContent = state.telemetry
        ? 'No telemetry for this node in the last run.'
        : 'Run or plan a workflow to inspect node telemetry.'
      return
    }
    const route = record.routed_port ? ` · routed ${record.routed_port}` : ''
    const decision = record.permission_decision ? ` · ${record.permission_decision}` : ''
    const provider = record.provider_id ? ` · ${record.provider_id}` : ''
    const klass = record.model_class ? ` · ${record.model_class}` : ''
    const error = record.error_summary ? `\n${record.error_summary}` : ''
    panel.textContent = `${record.status} · ${record.duration_ms}ms · attempts ${record.attempts}${route}${decision}${provider}${klass}${record.pinned ? ' · Pinned' : ''}${error}`
  }

  function renderTimeline() {
    const list = document.getElementById('run-telemetry-list')
    if (!list) return
    list.replaceChildren()
    if (!state.telemetry?.nodes?.length) {
      const empty = document.createElement('li')
      empty.textContent = 'Node telemetry appears here after a plan or run.'
      list.append(empty)
      return
    }
    for (const record of state.telemetry.nodes) {
      const item = document.createElement('li')
      item.dataset.status = record.status
      const route = record.routed_port ? ` · ${record.routed_port}` : ''
      const retry = record.retry_count ? ` · retry ${record.retry_count}` : ''
      item.textContent = `${record.node_id} · ${record.status} · ${record.duration_ms}ms${retry}${route}${record.pinned ? ' · Pinned' : ''}`
      list.append(item)
    }
  }

  async function load(runId, graph) {
    if (!runId) return null
    state.telemetry = await request(`/api/runs/${runId}/telemetry`, undefined, 'GET')
    paint(graph)
    renderTimeline()
    return state.telemetry
  }

  function showPlan(plan, graph) {
    state.telemetry = {
      run_id: null,
      nodes: (plan.nodes ?? []).map(node => ({
        node_id: node.id,
        kind: node.kind,
        status: 'planned',
        attempts: 0,
        retry_count: 0,
        duration_ms: 0,
        provider_id: node.provider_id,
        model_class: node.classification,
        permission_decision: 'plan',
        pinned: Boolean(node.pinned),
      })),
    }
    paint(graph)
    renderTimeline()
  }

  function clear(graph) {
    state.telemetry = null
    paint(graph)
    renderTimeline()
    renderInspector(null)
  }

  function toggle(graph) {
    state.visible = !state.visible
    paint(graph)
    return state.visible
  }

  return {
    load,
    showPlan,
    clear,
    toggle,
    paint: () => paint(document.getElementById('nodes')),
    renderInspector,
    telemetry: () => state.telemetry,
    visible: () => state.visible,
  }
}
