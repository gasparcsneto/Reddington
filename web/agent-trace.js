function preview(value) {
  if (value == null) return '—'
  if (typeof value === 'string') return value
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

function labelFor(stepType) {
  return {
    thought: 'THOUGHT',
    tool_call: 'TOOL',
    skill_call: 'SKILL',
    mcp_call: 'MCP',
    handoff: 'HANDOFF',
    final_answer: 'FINAL',
    error: 'ERROR',
  }[stepType] ?? String(stepType ?? 'STEP').toUpperCase()
}

export function renderAgentStepTrace(host, payload) {
  if (!host) return
  host.replaceChildren()
  const steps = payload?.steps ?? []
  if (!steps.length) {
    const empty = document.createElement('p')
    empty.className = 'agent-step-empty'
    empty.textContent = 'No agent steps recorded for this node yet.'
    host.append(empty)
    host.hidden = false
    return
  }
  const summary = document.createElement('p')
  summary.className = 'agent-step-summary'
  summary.textContent = `${payload.total_steps ?? steps.length} steps · ${payload.total_duration_ms ?? 0} ms`
  host.append(summary)
  const list = document.createElement('ol')
  list.className = 'agent-step-list'
  for (const step of steps) {
    const card = document.createElement('li')
    card.className = `agent-step-card agent-step-${step.status === 'error' ? 'error' : 'ok'}`
    const head = document.createElement('div')
    head.className = 'agent-step-head'
    const index = document.createElement('span')
    index.className = 'agent-step-index'
    index.textContent = `#${(step.step_index ?? 0) + 1}`
    const kind = document.createElement('span')
    kind.className = `agent-step-kind agent-step-kind-${step.step_type}`
    kind.textContent = labelFor(step.step_type)
    const actor = document.createElement('span')
    actor.className = 'agent-step-actor'
    actor.textContent = step.actor_name ?? 'agent'
    const duration = document.createElement('span')
    duration.className = 'agent-step-duration'
    duration.textContent = `${step.duration_ms ?? 0} ms`
    const status = document.createElement('span')
    status.className = `agent-step-status agent-step-status-${step.status ?? 'ok'}`
    status.textContent = step.status ?? 'ok'
    head.append(index, kind, actor, duration, status)
    if (step.tool_name) {
      const tool = document.createElement('span')
      tool.className = 'agent-step-tool'
      tool.textContent = step.tool_name
      head.append(tool)
    }
    const details = document.createElement('details')
    const caption = document.createElement('summary')
    caption.textContent = 'Input / output'
    const body = document.createElement('pre')
    body.textContent = `in ${preview(step.input_summary_json)}\nout ${preview(step.output_summary_json)}`
    details.append(caption, body)
    card.append(head, details)
    list.append(card)
  }
  host.append(list)
  host.hidden = false
}

export function agentTrace({ request }) {
  async function load(runId, nodeId) {
    if (!runId) return { steps: [], total_steps: 0, total_duration_ms: 0 }
    const query = nodeId ? `?node_id=${encodeURIComponent(nodeId)}` : ''
    return request(`/api/runs/${runId}/agent-steps${query}`, undefined, 'GET')
  }

  async function renderInspector(selected, runId) {
    const agentHost = document.getElementById('agent-step-trace-inspector')
    const crewHost = document.getElementById('crew-step-trace-inspector')
    const host = selected?.kind === 'crew' ? crewHost : agentHost
    for (const panel of [agentHost, crewHost]) {
      if (panel && panel !== host) {
        panel.hidden = true
        panel.replaceChildren()
      }
    }
    if (!host) return
    const show = selected && (selected.kind === 'agent' || selected.kind === 'crew') && runId
    host.hidden = !show
    if (!show) {
      host.replaceChildren()
      return
    }
    try {
      renderAgentStepTrace(host, await load(runId, selected.id))
    } catch (error) {
      host.hidden = false
      host.textContent = error.message
    }
  }

  async function renderReplay(step, runId) {
    const host = document.getElementById('agent-step-trace-replay')
    if (!host) return
    const show = runId && step && (step.node_kind === 'agent' || step.node_kind === 'crew')
    host.hidden = !show
    if (!show) {
      host.replaceChildren()
      return
    }
    try {
      renderAgentStepTrace(host, await load(runId, step.node_id))
    } catch (error) {
      host.hidden = false
      host.textContent = error.message
    }
  }

  return { load, renderInspector, renderReplay }
}
