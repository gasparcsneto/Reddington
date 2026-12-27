// Run ceilings of the open workflow: model tokens, estimated model cost,
// step executions and time. A run that reaches one is stopped, and says which.

const FIELDS = [
  { key: 'max_tokens', id: 'run-limit-tokens', whole: true, label: 'Max tokens' },
  { key: 'max_cost_usd', id: 'run-limit-cost', whole: false, label: 'Max cost' },
  { key: 'max_steps', id: 'run-limit-steps', whole: true, label: 'Max steps' },
  { key: 'max_seconds', id: 'run-limit-seconds', whole: true, label: 'Max seconds' },
]
const STOPPED = {
  run_limit_tokens: 'token ceiling',
  run_limit_cost: 'cost ceiling',
  run_limit_steps: 'step ceiling',
  run_limit_time: 'time ceiling',
}

export function ceilingOf(run) {
  const step = (run?.steps ?? []).find(item => STOPPED[item.failure])
  return step ? STOPPED[step.failure] : null
}

// How long a run has taken, in whole seconds: until it ended, or until now.
export function secondsOf(run, now = Date.now()) {
  if (!Number.isFinite(run?.created_ms)) return null
  const end = Number.isFinite(run.finished_ms) ? run.finished_ms : now
  return Math.max(0, Math.round((end - run.created_ms) / 1000))
}

export function describeSpend(view, run) {
  const spent = view?.spent ?? {}
  const limits = view?.limits ?? {}
  const of = (used, max) => (max === undefined || max === null ? String(used) : used + ' of ' + max)
  return [
    of(spent.tokens ?? 0, limits.max_tokens) + ' tokens',
    '$' + of((spent.cost_usd ?? 0).toFixed(4), limits.max_cost_usd),
    of(spent.steps ?? 0, limits.max_steps) + ' steps',
    (spent.model_calls ?? 0) + ' model calls',
    ...(secondsOf(run) === null ? [] : [of(secondsOf(run), limits.max_seconds) + ' s']),
  ].join(' · ')
}

export function runLimits({ request, getWorkflow, markDirty }) {
  const input = field => document.getElementById(field.id)

  function fill() {
    const limits = getWorkflow?.()?.limits ?? {}
    for (const field of FIELDS) {
      const element = input(field)
      if (!element) continue
      element.value = limits[field.key] ?? ''
      element.setCustomValidity('')
    }
  }

  // Reads the four inputs. An empty input is no ceiling; anything else must be a valid one.
  function read() {
    const limits = {}
    for (const field of FIELDS) {
      const element = input(field)
      if (!element) continue
      const text = element.value.trim()
      element.setCustomValidity('')
      if (!text) continue
      const value = Number(text)
      const valid = Number.isFinite(value) && value > 0 && (!field.whole || Number.isInteger(value))
      if (!valid) {
        const kind = field.whole ? 'a whole number' : 'a number'
        const problem = field.label + ' must be ' + kind + ' above 0, or empty for no ceiling.'
        element.setCustomValidity(problem)
        throw new Error(problem)
      }
      limits[field.key] = value
    }
    return limits
  }

  // Copies the inputs into the workflow document. Throws on an invalid input, so a save stops.
  function store() {
    const workflow = getWorkflow?.()
    if (!workflow || !FIELDS.some(field => input(field))) return
    const limits = read()
    const before = JSON.stringify(workflow.limits ?? {})
    if (JSON.stringify(limits) === before) return
    if (Object.keys(limits).length) workflow.limits = limits
    else delete workflow.limits
    markDirty?.()
  }

  // Marks a run stopped by a ceiling on the run pill, with what it spent.
  async function renderRun(run, pill) {
    if (!pill || !run) return
    const ceiling = ceilingOf(run)
    pill.removeAttribute('title')
    if (ceiling) pill.textContent = pill.textContent + ' · stopped at ' + ceiling
    const limited = Object.keys(getWorkflow?.()?.limits ?? {}).length > 0
    if (!ceiling && !limited) return
    try {
      const view = await request('/api/runs/' + encodeURIComponent(run.id) + '/limits', undefined, 'GET')
      if (pill.textContent.startsWith('#' + run.id + ' ')) pill.title = describeSpend(view, run)
    } catch {
      // The pill already names the ceiling; the spend is a detail.
    }
  }

  for (const field of FIELDS) {
    input(field)?.addEventListener('change', () => {
      try {
        store()
      } catch {
        input(field)?.reportValidity()
      }
    })
  }

  return { fill, store, renderRun }
}
