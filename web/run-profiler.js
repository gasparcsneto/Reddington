const byId = (id) => document.getElementById(id)

function formatCost(value) {
  const amount = Number(value ?? 0)
  if (!amount) return '$0'
  return `$${amount.toFixed(4).replace(/0+$/, '').replace(/\.$/, '')}`
}

export function runProfiler({ request, message, getRunId, jumpToNode }) {
  const state = { active: false, profile: null }

  function summaryBar() {
    return byId('profiler-summary-bar')
  }

  function clearPaint(graph) {
    for (const element of graph?.querySelectorAll?.('.graph-node') ?? []) {
      element.classList.remove('heat-fast', 'heat-moderate', 'heat-bottleneck')
      element.querySelectorAll('.profiler-pill').forEach(pill => pill.remove())
    }
    const bar = summaryBar()
    if (bar) {
      bar.hidden = true
      bar.replaceChildren()
    }
  }

  function paint(graph = byId('nodes')) {
    if (!state.active || !state.profile || !graph) {
      if (!state.active) clearPaint(graph)
      return
    }
    const byNode = new Map(state.profile.nodes.map(node => [node.node_id, node]))
    for (const element of graph.querySelectorAll('.graph-node')) {
      element.classList.remove('heat-fast', 'heat-moderate', 'heat-bottleneck')
      element.querySelectorAll('.profiler-pill').forEach(pill => pill.remove())
      const profile = byNode.get(element.dataset.node)
      if (!profile) continue
      element.classList.add(`heat-${profile.heat}`)
      const duration = document.createElement('span')
      duration.className = 'profiler-pill node-badge'
      duration.textContent = `${profile.duration_ms}ms • ${Math.round(profile.duration_pct)}%`
      element.append(duration)
      if (profile.cache_status === 'hit') {
        const cache = document.createElement('span')
        cache.className = 'profiler-pill node-badge cache-hit-pill'
        cache.textContent = 'CACHE HIT • $0'
        element.append(cache)
      } else if (profile.cost_usd > 0) {
        const cost = document.createElement('span')
        cost.className = 'profiler-pill node-badge'
        cost.textContent = formatCost(profile.cost_usd)
        element.append(cost)
      }
    }
    renderSummary()
  }

  function renderSummary() {
    const bar = summaryBar()
    if (!bar || !state.profile) return
    bar.hidden = false
    bar.replaceChildren()
    const stats = document.createElement('div')
    stats.className = 'profiler-stats'
    stats.textContent = `⏱ ${state.profile.total_duration_ms}ms · ${formatCost(state.profile.total_cost_usd)} · cache hits ${state.profile.cache_hits} · misses ${state.profile.cache_misses}`
    bar.append(stats)
    const chips = document.createElement('div')
    chips.className = 'profiler-bottlenecks'
    chips.setAttribute('aria-label', 'Top bottlenecks')
    for (const node of state.profile.top_bottlenecks ?? []) {
      const chip = document.createElement('button')
      chip.type = 'button'
      chip.className = `profiler-chip heat-${node.heat}`
      chip.dataset.node = node.node_id
      chip.textContent = `${node.label} · ${node.duration_ms}ms`
      chip.addEventListener('click', () => jumpToNode?.(node.node_id))
      chips.append(chip)
    }
    bar.append(chips)
  }

  async function load(runId = getRunId?.()) {
    if (!runId) {
      message('Run a workflow before opening the profiler.', true)
      return null
    }
    state.profile = await request(`/api/runs/${runId}/profile`, undefined, 'GET')
    state.active = true
    byId('toggle-profiler')?.setAttribute('aria-pressed', 'true')
    paint()
    return state.profile
  }

  async function toggle() {
    if (state.active) {
      state.active = false
      byId('toggle-profiler')?.setAttribute('aria-pressed', 'false')
      clearPaint()
      return
    }
    await load()
  }

  function bind() {
    byId('toggle-profiler')?.addEventListener('click', () => toggle().catch(error => message(error.message, true)))
  }

  bind()

  return {
    toggle,
    load,
    paint,
    active: () => state.active,
    profile: () => state.profile,
  }
}
