// Run ceilings of the open workflow: model tokens, estimated model cost,
// step executions and time. A run that reaches one is stopped, and says which.

const FIELDS = [
  { key: 'max_tokens', id: 'run-limit-tokens', whole: true, label: 'Max tokens' },
  { key: 'max_cost_usd', id: 'run-limit-cost', whole: false, label: 'Max cost' },
  { key: 'max_steps', id: 'run-limit-steps', whole: true, label: 'Max steps' },
  { key: 'max_seconds', id: 'run-limit-seconds', whole: true, label: 'Max seconds' },
]
// How long a run keeps what it carried, where the workflow asks for less
// than the instance keeps: minutes after the run ended, and how many of
// its newest runs keep it.
export const MAX_KEEP_MINUTES = 5256000
export const MAX_KEEP_COUNT = 100000
const KEEP_FIELDS = [
  { key: 'success_minutes', id: 'run-keep-success', label: 'Keep run data after success' },
  { key: 'failure_minutes', id: 'run-keep-failure', label: 'Keep run data after failure' },
  { key: 'success_count', id: 'run-keep-success-count', label: 'Successful runs that keep their data', count: true },
  { key: 'failure_count', id: 'run-keep-failure-count', label: 'Failed runs that keep their data', count: true },
]
// The zone the workflow's clock is read in; the server says whether it knows the name.
const ZONE_ID = 'workflow-time-zone'
const REPORT_BASELINE = 'run-report-baseline'
const REPORT_PATHS = 'run-report-paths'
const ZONE_SHAPE = /^(?:[A-Za-z][A-Za-z0-9_+-]*(?:\/[A-Za-z0-9_+-]+)*|[+-]\d{2}(?::?\d{2})?)$/
const STOPPED = {
  run_limit_tokens: 'token ceiling',
  run_limit_cost: 'cost ceiling',
  run_limit_steps: 'step ceiling',
  run_limit_time: 'time ceiling',
  run_limit_month_budget: 'workspace monthly budget',
  run_limit_month_runs: 'workspace monthly number of runs',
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
    const keep = getWorkflow?.()?.run_keep ?? {}
    for (const field of KEEP_FIELDS) {
      const element = input(field)
      if (!element) continue
      element.value = keep[field.key] ?? ''
      element.setCustomValidity('')
    }
    const zone = document.getElementById(ZONE_ID)
    if (zone) {
      zone.value = getWorkflow?.()?.time_zone ?? ''
      zone.setCustomValidity('')
    }
    const report = getWorkflow?.()?.run_reporting ?? {}
    const duration = document.getElementById(REPORT_BASELINE)
    const paths = document.getElementById(REPORT_PATHS)
    if (duration) duration.value = report.manual_baseline_ms ? String(report.manual_baseline_ms / 1000) : ''
    if (paths) paths.value = report.metadata_paths ? JSON.stringify(report.metadata_paths, null, 2) : ''
  }

  function readReporting() {
    const duration = document.getElementById(REPORT_BASELINE)
    const paths = document.getElementById(REPORT_PATHS)
    if (!duration || !paths) return undefined
    for (const field of [duration, paths]) field.setCustomValidity('')
    const report = {}
    if (duration.value) {
      const value = duration.valueAsNumber
      if (!Number.isFinite(value) || value < 0.001 || value > 604800) {
        const problem = 'Give a positive manual duration up to seven days.'
        duration.setCustomValidity(problem)
        throw new Error(problem)
      }
      report.manual_baseline_ms = Math.round(value * 1000)
    }
    if (paths.value.trim()) {
      try {
        const fields = JSON.parse(paths.value)
        if (!fields || typeof fields !== 'object' || Array.isArray(fields) ||
            Object.values(fields).some(path => !Array.isArray(path) || path.length < 2 ||
              path.some(part => typeof part !== 'string'))) throw new Error()
        if (Object.keys(fields).length) report.metadata_paths = fields
      } catch {
        const problem = 'Use a JSON object of output paths that start with a node ID.'
        paths.setCustomValidity(problem)
        throw new Error(problem)
      }
    }
    return report
  }

  // Reads the time zone. An empty input is UTC, and is not written into the workflow.
  function readZone() {
    const element = document.getElementById(ZONE_ID)
    if (!element) return undefined
    const text = element.value.trim()
    element.setCustomValidity('')
    if (text && !ZONE_SHAPE.test(text)) {
      const problem = 'Time zone must be a zone name such as America/Sao_Paulo or an offset such as -03:00, or empty for UTC.'
      element.setCustomValidity(problem)
      throw new Error(problem)
    }
    return text
  }

  // Copies the time zone into the workflow document; an unchanged setting is not an edit.
  function storeZone(workflow, zone) {
    if (zone === undefined || zone === (workflow.time_zone ?? '')) return
    if (zone) workflow.time_zone = zone
    else delete workflow.time_zone
    markDirty?.()
  }

  // Reads the two keep times and the two counts. An empty input leaves those runs to the instance.
  function readKeep() {
    const keep = {}
    for (const field of KEEP_FIELDS) {
      const element = input(field)
      if (!element) continue
      const text = element.value.trim()
      element.setCustomValidity('')
      if (!text) continue
      const value = Number(text)
      const most = field.count ? MAX_KEEP_COUNT : MAX_KEEP_MINUTES
      if (!Number.isInteger(value) || value < 1 || value > most) {
        const problem = field.count
          ? field.label + ' must be a whole number from 1 to ' + MAX_KEEP_COUNT + ', or empty for no count of its own.'
          : field.label + ' must be whole minutes from 1 to ' + MAX_KEEP_MINUTES + ', or empty to keep it as long as the instance does.'
        element.setCustomValidity(problem)
        throw new Error(problem)
      }
      keep[field.key] = value
    }
    return keep
  }

  // Copies the keep times into the workflow document; an unchanged setting is not an edit.
  function storeKeep(workflow, keep) {
    if (!KEEP_FIELDS.some(field => input(field))) return
    if (JSON.stringify(keep) === JSON.stringify(workflow.run_keep ?? {})) return
    if (Object.keys(keep).length) workflow.run_keep = keep
    else delete workflow.run_keep
    markDirty?.()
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
    // Every group is read before any is stored: an invalid input stops the save with nothing changed.
    const keep = readKeep()
    const report = readReporting()
    storeZone(workflow, readZone())
    storeKeep(workflow, keep)
    if (report && JSON.stringify(report) !== JSON.stringify(workflow.run_reporting ?? {})) {
      if (Object.keys(report).length) {
        workflow.run_reporting = report
        workflow.schema_version = Math.max(32, workflow.schema_version)
      } else delete workflow.run_reporting
      markDirty?.()
    }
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

  for (const field of [...FIELDS, ...KEEP_FIELDS]) {
    input(field)?.addEventListener('change', () => {
      try {
        store()
      } catch {
        input(field)?.reportValidity()
      }
    })
  }

  document.getElementById(ZONE_ID)?.addEventListener('change', event => {
    try {
      store()
    } catch {
      event.target.reportValidity()
    }
  })
  for (const id of [REPORT_BASELINE, REPORT_PATHS]) {
    document.getElementById(id)?.addEventListener('change', event => {
      try {
        store()
      } catch {
        event.target?.reportValidity()
      }
    })
  }

  return { fill, store, renderRun }
}
