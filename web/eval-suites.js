function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function pct(value) {
  return `${Math.round((value ?? 0) * 1000) / 10}%`
}

function ms(value) {
  return `${Math.round(value ?? 0)} ms`
}

export function evalSuites({ request, scoped = path => path, providers, promptLibrary, message }) {
  const panel = document.getElementById('eval-suites')
  const status = document.getElementById('eval-suites-status')
  const suiteSelect = document.getElementById('eval-suite-select')
  const providerHost = document.getElementById('eval-provider-list')
  const matrix = document.getElementById('eval-matrix')
  const detail = document.getElementById('eval-case-detail')
  const state = { suites: [], runs: [], selected: null, run: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function liveProviders() {
    return (providers.providers?.() ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
  }

  function selectedSuite() {
    return state.suites.find(item => item.id === (suiteSelect?.value || state.selected)) ?? null
  }

  function renderProviders(selectedIds = []) {
    if (!providerHost) return
    providerHost.replaceChildren()
    const chosen = new Set(selectedIds)
    for (const provider of liveProviders()) {
      const label = document.createElement('label')
      label.className = 'eval-provider-option'
      const input = document.createElement('input')
      input.type = 'checkbox'
      input.value = provider.id
      input.checked = chosen.size ? chosen.has(provider.id) : true
      label.append(input, document.createTextNode(` ${provider.name} · ${provider.model_id} `))
      label.append(
        badge(provider.classification ?? 'standard', provider.classification ?? 'standard'),
        badge(provider.locality ?? 'local', provider.locality ?? 'local'),
      )
      label.dataset.classification = provider.classification ?? 'standard'
      label.dataset.abliterated = String((provider.classification ?? 'standard') === 'abliterated')
      providerHost.append(label)
    }
    if (!liveProviders().length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Register a local or cloud provider before running a suite.'
      providerHost.append(empty)
    }
  }

  function selectedProviderIds() {
    return [...(providerHost?.querySelectorAll('input[type="checkbox"]:checked') ?? [])].map(input => input.value)
  }

  function renderSuites() {
    if (!suiteSelect) return
    const current = suiteSelect.value || state.selected
    suiteSelect.replaceChildren(new Option('Select a suite', ''))
    for (const suite of state.suites) {
      suiteSelect.add(new Option(suite.name, suite.id))
    }
    if ([...suiteSelect.options].some(option => option.value === current)) suiteSelect.value = current
    const suite = selectedSuite()
    renderProviders(suite?.target_provider_ids ?? [])
  }

  function renderMatrix(run) {
    if (!matrix) return
    matrix.replaceChildren()
    if (!run) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Run a suite to compare providers side by side.'
      matrix.append(empty)
      return
    }
    const providersInRun = run.summary?.providers ?? []
    const cases = [...new Map((run.results ?? []).map(item => [item.case_id, item.case_name])).entries()]
    const table = document.createElement('table')
    table.className = 'eval-matrix-table'
    const head = document.createElement('thead')
    const headRow = document.createElement('tr')
    headRow.append(Object.assign(document.createElement('th'), { textContent: 'Case' }))
    for (const provider of providersInRun) {
      const th = document.createElement('th')
      th.append(
        document.createTextNode(`${provider.provider_id} `),
        badge(provider.classification, provider.classification),
        badge(provider.locality, provider.locality),
      )
      const meta = document.createElement('div')
      meta.className = 'eval-matrix-meta'
      meta.textContent = `${pct(provider.pass_rate)} · ${ms(provider.average_latency_ms)}`
      th.append(meta)
      headRow.append(th)
    }
    head.append(headRow)
    table.append(head)
    const body = document.createElement('tbody')
    for (const [caseId, caseName] of cases) {
      const row = document.createElement('tr')
      const label = document.createElement('th')
      label.textContent = caseName
      row.append(label)
      for (const provider of providersInRun) {
        const cell = document.createElement('td')
        const result = (run.results ?? []).find(item => item.case_id === caseId && item.provider_id === provider.provider_id)
        const button = document.createElement('button')
        button.type = 'button'
        button.className = `eval-cell ${result?.passed ? 'eval-cell-pass' : 'eval-cell-fail'}`
        button.textContent = result ? (result.passed ? 'pass' : 'fail') : '—'
        button.onclick = () => inspect(result)
        cell.append(button)
        row.append(cell)
      }
      body.append(row)
    }
    table.append(body)
    matrix.append(table)
  }

  function inspect(result) {
    if (!detail) return
    if (!result) {
      detail.textContent = 'Select a matrix cell to inspect output and assertions.'
      return
    }
    const failed = (result.assertions ?? []).filter(item => !item.passed)
    detail.textContent = [
      `${result.provider_id} · ${result.case_name} · ${result.passed ? 'passed' : 'failed'} · ${ms(result.latency_ms)}`,
      failed.length ? `Failed assertions: ${failed.map(item => `${item.kind}${item.detail ? ` (${item.detail})` : ''}`).join('; ')}` : 'All assertions passed.',
      '',
      result.output || '(empty output)',
    ].join('\n')
  }

  async function refresh() {
    try {
      state.suites = await request(scoped('/api/evals/suites'), undefined, 'GET')
      renderSuites()
      const suite = selectedSuite()
      if (suite) {
        state.runs = await request(scoped(`/api/evals/runs?suite_id=${encodeURIComponent(suite.id)}`), undefined, 'GET')
        state.run = state.runs[0] ?? null
        renderMatrix(state.run)
      } else {
        renderMatrix(null)
      }
      setStatus(`${state.suites.length} evaluation suites in this workspace.`)
    } catch (error) {
      setStatus(error.message, true)
    }
  }

  async function open() {
    if (panel) panel.hidden = false
    await promptLibrary?.refresh?.()
    await refresh()
    panel?.scrollTo({ top: 0 })
  }

  function close() {
    if (panel) panel.hidden = true
  }

  function parseJson(text, label) {
    try {
      return JSON.parse(text)
    } catch {
      throw new Error(`${label} must be valid JSON.`)
    }
  }

  async function saveSuite(event) {
    event?.preventDefault()
    const id = document.getElementById('eval-suite-id').value.trim()
    const name = document.getElementById('eval-suite-name').value.trim()
    const description = document.getElementById('eval-suite-description').value.trim()
    const promptTemplate = document.getElementById('eval-suite-prompt').value
    const cases = parseJson(document.getElementById('eval-suite-cases').value, 'Cases')
    const target = selectedProviderIds()
    if (!id || !name) throw new Error('Suite ID and name are required.')
    if (!target.length) throw new Error('Select at least one target provider.')
    await request(scoped('/api/evals/suites'), {
      id,
      name,
      description,
      prompt_template_id: promptTemplate || undefined,
      cases,
      target_provider_ids: target,
    }, 'POST')
    state.selected = id
    await refresh()
    if (suiteSelect) suiteSelect.value = id
    message?.(`Saved evaluation suite ${name}.`)
  }

  async function runSelected() {
    const suite = selectedSuite()
    if (!suite) throw new Error('Select an evaluation suite to run.')
    const providerIds = selectedProviderIds()
    if (!providerIds.length) throw new Error('Select at least one target provider.')
    setStatus(`Running ${suite.name}…`)
    const run = await request(scoped(`/api/evals/suites/${encodeURIComponent(suite.id)}/run`), {
      provider_ids: providerIds,
    }, 'POST')
    state.run = run
    renderMatrix(run)
    inspect(run.results?.[0])
    setStatus(`Completed ${suite.name}: ${run.summary.passed}/${run.summary.cases} checks passed.`)
    message?.(`Evaluation suite ${suite.name} finished.`)
    return run
  }

  async function removeSelected() {
    const suite = selectedSuite()
    if (!suite) throw new Error('Select an evaluation suite to delete.')
    await request(scoped(`/api/evals/suites/${encodeURIComponent(suite.id)}`), undefined, 'DELETE')
    state.selected = null
    state.run = null
    await refresh()
    message?.(`Deleted evaluation suite ${suite.name}.`)
  }

  function fillPromptSelect() {
    const select = document.getElementById('eval-suite-prompt')
    if (!select) return
    const current = select.value
    select.replaceChildren(new Option('No prompt template (use case input)', ''))
    for (const template of promptLibrary?.templates?.() ?? []) {
      select.add(new Option(template.name, template.id))
    }
    if ([...select.options].some(option => option.value === current)) select.value = current
  }

  suiteSelect?.addEventListener('change', () => {
    state.selected = suiteSelect.value
    refresh().catch(error => setStatus(error.message, true))
  })
  document.getElementById('eval-suites-open')?.addEventListener('click', () => open().catch(error => setStatus(error.message, true)))
  document.getElementById('eval-suites-close')?.addEventListener('click', close)
  document.getElementById('eval-suites-refresh')?.addEventListener('click', () => refresh().catch(error => setStatus(error.message, true)))
  document.getElementById('eval-suite-form')?.addEventListener('submit', event => {
    saveSuite(event).catch(error => setStatus(error.message, true))
  })
  document.getElementById('eval-suite-run')?.addEventListener('click', () => {
    runSelected().catch(error => setStatus(error.message, true))
  })
  document.getElementById('eval-suite-delete')?.addEventListener('click', () => {
    removeSelected().catch(error => setStatus(error.message, true))
  })
  document.getElementById('eval-suite-form')?.addEventListener('focusin', fillPromptSelect)

  return { open, close, refresh, suites: () => state.suites, run: () => state.run }
}
