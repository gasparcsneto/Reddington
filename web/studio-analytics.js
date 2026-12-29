function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function kpi(label, value) {
  const card = document.createElement('article')
  card.className = 'analytics-kpi'
  const title = document.createElement('span')
  title.textContent = label
  const strong = document.createElement('strong')
  strong.textContent = value
  card.append(title, strong)
  return card
}

function pct(value) {
  return `${Math.round((value ?? 0) * 1000) / 10}%`
}

function ms(value) {
  return `${Math.round(value ?? 0)} ms`
}

export function studioAnalytics({ request, scoped = path => path, onInspectRun }) {
  const panel = document.getElementById('analytics-dashboard')
  const kpis = document.getElementById('analytics-kpis')
  const providers = document.getElementById('analytics-providers')
  const kinds = document.getElementById('analytics-node-kinds')
  const recent = document.getElementById('analytics-recent-runs')
  const status = document.getElementById('analytics-status')
  const budgetStatus = document.getElementById('analytics-budget-status')
  const budgetFill = document.getElementById('analytics-budget-fill')
  const costBreakdown = document.getElementById('analytics-cost-breakdown')
  const state = { summary: null, costs: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function render() {
    const summary = state.summary
    if (!summary || !kpis) return
    kpis.replaceChildren(
      kpi('Total runs', String(summary.total_runs ?? 0)),
      kpi('Success rate', pct(summary.success_rate)),
      kpi('Succeeded', String(summary.succeeded ?? 0)),
      kpi('Failed', String(summary.failed ?? 0)),
      kpi('Awaiting approval', String(summary.awaiting_approval ?? 0)),
      kpi('Average duration', ms(summary.average_duration_ms)),
      kpi('p95 duration', ms(summary.p95_duration_ms)),
      kpi('Pending approvals', String(summary.approvals?.pending ?? 0)),
    )
    providers.replaceChildren()
    const maxInvocations = Math.max(1, ...(summary.providers ?? []).map(item => item.invocations ?? 0))
    if (!(summary.providers ?? []).length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Provider usage appears after LLM, agent, or compare runs.'
      providers.append(empty)
    }
    for (const item of summary.providers ?? []) {
      const row = document.createElement('div')
      row.className = 'analytics-bar-row'
      const title = document.createElement('strong')
      title.textContent = `${item.provider_id}${item.model_id ? ` · ${item.model_id}` : ''}`
      const bar = document.createElement('div')
      bar.className = 'analytics-bar'
      const fill = document.createElement('span')
      fill.style.width = `${Math.max(6, Math.round(((item.invocations ?? 0) / maxInvocations) * 100))}%`
      bar.append(fill)
      const meta = document.createElement('span')
      meta.textContent = `${item.invocations} calls · ${pct(item.success_rate)} · ${ms(item.average_latency_ms)} · ${item.prompt_tokens ?? 0}/${item.completion_tokens ?? 0} tokens · ${item.arena_wins ?? 0} arena wins`
      row.append(title, bar, meta)
      if (item.standard) row.append(badge(`standard ${item.standard}`, 'standard'))
      if (item.abliterated) row.append(badge(`abliterated ${item.abliterated}`, 'abliterated'))
      providers.append(row)
    }
    kinds.replaceChildren()
    for (const item of summary.node_kinds ?? []) {
      const row = document.createElement('div')
      row.className = 'analytics-kind-row'
      row.textContent = `${item.kind} · ${item.invocations} · ${item.successes} ok · ${item.failures} failed · ${ms(item.average_latency_ms)}`
      kinds.append(row)
    }
    recent.replaceChildren()
    for (const run of summary.recent_runs ?? []) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'analytics-run'
      button.textContent = `#${run.run_id} · ${run.workflow_name} · ${String(run.state).replaceAll('_', ' ')} · ${run.duration_ms == null ? 'in progress' : ms(run.duration_ms)}`
      button.onclick = () => onInspectRun?.(run)
      recent.append(button)
    }
    if (!(summary.recent_runs ?? []).length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Recent runs appear here after you execute a workflow.'
      recent.append(empty)
    }
    renderCosts()
  }

  function money(value) {
    return `$${Number(value ?? 0).toFixed(4)}`
  }

  function renderCosts() {
    const costs = state.costs
    if (!costs) return
    if (budgetStatus) {
      // With a limit that stops calls, say what it is held against and whether it holds now.
      const held = costs.budget?.enforce
        ? ` · metered this month ${money(costs.month_metered_cost_usd ?? 0)}${costs.budget_blocked ? ' · model calls stopped until the limit is raised or the month ends' : ''}`
        : ''
      budgetStatus.textContent = `Spend ${money(costs.estimated_cost_usd)} (this month ${money(costs.month_cost_usd ?? 0)}) · ${costs.total_tokens ?? 0} tokens · local $0 runs ${costs.local_zero_cost_runs ?? 0} · budget ${costs.budget_status ?? 'ok'}${held}`
      budgetStatus.dataset.status = costs.budget_status ?? 'ok'
    }
    const runCount = document.getElementById('analytics-run-count')
    if (runCount) {
      const most = costs.budget?.monthly_run_limit ?? 0
      runCount.textContent = `Runs this month ${costs.month_runs ?? 0}${most ? ` of ${most}` : ''}`
        + (costs.month_runs_refused ? ` · ${costs.month_runs_refused} refused` : '')
        + (costs.runs_blocked ? ' · new runs fail until the limit is raised or the month ends' : '')
      runCount.dataset.status = costs.runs_blocked ? 'exceeded' : 'ok'
    }
    if (budgetFill) {
      const pct = Math.max(0, Math.min(100, Number(costs.budget_used_pct ?? 0)))
      budgetFill.style.width = `${pct}%`
      budgetFill.dataset.status = costs.budget_status ?? 'ok'
    }
    const limit = document.getElementById('analytics-budget-limit')
    const warn = document.getElementById('analytics-budget-warn')
    if (limit) limit.value = costs.budget?.monthly_limit_usd ?? 0
    if (warn) warn.value = costs.budget?.warn_at_pct ?? 80
    const enforce = document.getElementById('analytics-budget-enforce')
    if (enforce) enforce.checked = costs.budget?.enforce === true
    const runLimit = document.getElementById('analytics-run-limit')
    if (runLimit) runLimit.value = costs.budget?.monthly_run_limit ?? 0
    if (!costBreakdown) return
    costBreakdown.replaceChildren()
    const rows = [
      ...(costs.by_locality ?? []).map(item => ({ ...item, label: `Locality · ${item.key}` })),
      ...(costs.by_model_class ?? []).map(item => ({ ...item, label: `Class · ${item.key}` })),
      ...(costs.by_provider ?? []).map(item => ({ ...item, label: `Provider · ${item.key}` })),
    ]
    if (!rows.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Cost accounting appears after workflow runs. Local providers stay at $0.00.'
      costBreakdown.append(empty)
      return
    }
    for (const item of rows) {
      const row = document.createElement('div')
      row.className = 'analytics-bar-row'
      const title = document.createElement('strong')
      title.textContent = item.label
      const meta = document.createElement('span')
      meta.textContent = `${item.prompt_tokens ?? 0}/${item.completion_tokens ?? 0} tokens · ${money(item.estimated_cost_usd)} · ${item.runs ?? 0} runs`
      row.append(title, meta)
      costBreakdown.append(row)
    }
  }

  async function refresh() {
    try {
      state.summary = await request(scoped('/api/analytics/summary'), undefined, 'GET')
      state.costs = await request(scoped('/api/analytics/costs'), undefined, 'GET')
      setStatus(`Analytics for workspace ${state.summary.workspace_id}.`)
      render()
    } catch (error) {
      setStatus(error.message, true)
    }
  }

  document.getElementById('analytics-budget-form')?.addEventListener('submit', async (event) => {
    event.preventDefault()
    const workspaceId = state.costs?.workspace_id ?? state.summary?.workspace_id ?? 'default'
    try {
      await request(`/api/workspaces/${encodeURIComponent(workspaceId)}/budget`, {
        monthly_limit_usd: Number(document.getElementById('analytics-budget-limit')?.value || 0),
        warn_at_pct: Number(document.getElementById('analytics-budget-warn')?.value || 80),
        enforce: document.getElementById('analytics-budget-enforce')?.checked === true,
        monthly_run_limit: Number(document.getElementById('analytics-run-limit')?.value || 0),
      }, 'PUT')
      await refresh()
    } catch (error) {
      setStatus(error.message, true)
    }
  })

  async function open() {
    if (panel) panel.hidden = false
    await refresh()
    panel?.scrollTo({ top: 0 })
  }

  function close() {
    if (panel) panel.hidden = true
  }

  document.getElementById('analytics-refresh')?.addEventListener('click', () => refresh())
  document.getElementById('analytics-close')?.addEventListener('click', close)

  return { open, close, refresh, summary: () => state.summary }
}
