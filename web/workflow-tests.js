function pillText(latest) {
  if (!latest) return 'Tests'
  if (latest.failed > 0) return `${latest.failed} FAIL`
  return `${latest.passed}/${latest.total} PASS`
}

export function workflowTests({
  request,
  scoped = path => path,
  message,
  getWorkflow,
  saveWorkflow,
  watchRun,
  openReplay,
}) {
  const panel = document.getElementById('workflow-tests')
  const status = document.getElementById('workflow-tests-status')
  const list = document.getElementById('workflow-tests-list')
  const results = document.getElementById('workflow-tests-results')
  const history = document.getElementById('workflow-tests-history')
  const pill = document.getElementById('workflow-tests-pill')
  const state = { tests: [], latest: null, runs: [], editing: null, report: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function workflowId() {
    return getWorkflow?.()?.id
  }

  function updatePill() {
    if (!pill) return
    pill.textContent = pillText(state.latest)
    pill.dataset.fail = String(Boolean(state.latest?.failed))
    pill.hidden = !workflowId()
  }

  function readAssertions() {
    return [...document.querySelectorAll('#workflow-test-assertions .workflow-test-assertion')].map(row => {
      const type = row.querySelector('[data-field="type"]').value
      const target = row.querySelector('[data-field="target"]').value.trim()
      const raw = row.querySelector('[data-field="value"]').value.trim()
      const assertion = { type }
      if (target) assertion.target = target
      if (raw) {
        if (type === 'max_latency_ms') assertion.value = Number(raw)
        else if (type === 'equals_path') {
          try { assertion.value = JSON.parse(raw) } catch { assertion.value = raw }
        } else assertion.value = raw
      }
      return assertion
    })
  }

  function addAssertionRow(assertion = { type: 'status_ok' }) {
    const host = document.getElementById('workflow-test-assertions')
    if (!host) return
    const row = document.createElement('div')
    row.className = 'workflow-test-assertion'
    row.innerHTML = `
      <select data-field="type">
        <option value="status_ok">status_ok</option>
        <option value="contains">contains</option>
        <option value="not_contains">not_contains</option>
        <option value="equals_path">equals_path</option>
        <option value="max_latency_ms">max_latency_ms</option>
      </select>
      <input data-field="target" maxlength="160" spellcheck="false" placeholder="path">
      <input data-field="value" maxlength="512" spellcheck="false" placeholder="value">
      <button type="button" data-remove>Remove</button>
    `
    row.querySelector('[data-field="type"]').value = assertion.type ?? 'status_ok'
    row.querySelector('[data-field="target"]').value = assertion.target ?? ''
    const value = assertion.value
    row.querySelector('[data-field="value"]').value = value == null ? '' : (typeof value === 'string' ? value : JSON.stringify(value))
    row.querySelector('[data-remove]').onclick = () => row.remove()
    host.append(row)
  }

  function fillForm(test) {
    document.getElementById('workflow-test-name').value = test?.name ?? ''
    document.getElementById('workflow-test-description').value = test?.description ?? ''
    document.getElementById('workflow-test-input').value = JSON.stringify(test?.input_payload ?? { prompt: 'hello' }, null, 2)
    const host = document.getElementById('workflow-test-assertions')
    host.replaceChildren()
    const assertions = test?.assertions?.length ? test.assertions : [{ type: 'status_ok' }, { type: 'contains', value: 'hello' }]
    assertions.forEach(addAssertionRow)
    state.editing = test?.id ?? null
    document.getElementById('workflow-test-save').textContent = test ? 'Update test' : 'Save test'
  }

  function renderTests() {
    if (!list) return
    list.replaceChildren()
    if (!state.tests.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No saved test cases for this workflow yet.'
      list.append(empty)
      return
    }
    for (const test of state.tests) {
      const row = document.createElement('div')
      row.className = 'workflow-test-row'
      const title = document.createElement('strong')
      title.textContent = test.name
      const meta = document.createElement('span')
      meta.textContent = `${test.assertions.length} assertions`
      const actions = document.createElement('div')
      actions.className = 'chat-actions'
      const edit = document.createElement('button')
      edit.type = 'button'
      edit.textContent = 'Edit'
      edit.onclick = () => fillForm(test)
      const run = document.createElement('button')
      run.type = 'button'
      run.textContent = 'Run'
      run.onclick = () => runTests([test.id]).catch(error => setStatus(error.message, true))
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Delete'
      remove.onclick = () => removeTest(test.id).catch(error => setStatus(error.message, true))
      actions.append(edit, run, remove)
      row.append(title, meta, actions)
      list.append(row)
    }
  }

  function renderReport(report) {
    if (!results) return
    results.replaceChildren()
    state.report = report
    if (!report) return
    const summary = document.createElement('p')
    summary.className = 'workflow-tests-summary'
    summary.dataset.fail = String(report.failed > 0)
    summary.textContent = `${report.passed}/${report.total} passed · ${report.failed} failed · ${report.duration_ms} ms`
    results.append(summary)
    for (const item of report.results ?? []) {
      const card = document.createElement('article')
      card.className = 'workflow-test-result'
      card.dataset.passed = String(item.passed)
      const title = document.createElement('h3')
      title.textContent = `${item.passed ? 'PASS' : 'FAIL'} · ${item.name}`
      card.append(title)
      for (const assertion of item.assertions ?? []) {
        const line = document.createElement('p')
        line.className = assertion.passed ? 'workflow-assert-pass' : 'workflow-assert-fail'
        line.textContent = `${assertion.passed ? 'PASS' : 'FAIL'} · ${assertion.type}${assertion.detail ? ` · ${assertion.detail}` : ''}`
        card.append(line)
      }
      if (!item.passed && item.run_id) {
        const inspect = document.createElement('button')
        inspect.type = 'button'
        inspect.textContent = 'Inspect in Canvas Replay'
        inspect.onclick = () => inspectRun(item.run_id).catch(error => setStatus(error.message, true))
        card.append(inspect)
      }
      results.append(card)
    }
  }

  function renderHistory() {
    if (!history) return
    history.replaceChildren()
    if (!state.runs.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No regression runs yet.'
      history.append(empty)
      return
    }
    for (const run of state.runs) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'workflow-test-history-row'
      button.dataset.fail = String(run.failed > 0)
      button.textContent = `${run.passed}/${run.total} passed · ${run.failed} failed · ${run.duration_ms} ms`
      button.onclick = () => renderReport(run)
      history.append(button)
    }
  }

  async function refresh() {
    const id = workflowId()
    if (state.workflow !== id) {
      state.workflow = id
      if (state.editing) fillForm(null)
    }
    updatePill()
    if (!id) {
      state.tests = []
      state.latest = null
      renderTests()
      return
    }
    const payload = await request(scoped(`/api/workflows/${id}/tests`), undefined, 'GET')
    state.tests = payload.tests ?? []
    state.latest = payload.latest_run ?? null
    const runs = await request(scoped(`/api/workflows/${id}/test-runs?limit=20`), undefined, 'GET')
    state.runs = runs.runs ?? []
    renderTests()
    renderHistory()
    updatePill()
    if (state.latest) renderReport(state.latest)
  }

  async function saveTest(event) {
    event?.preventDefault()
    const id = workflowId()
    if (!id) throw new Error('Open a saved workflow before creating tests.')
    if (saveWorkflow) await saveWorkflow()
    let input
    try {
      input = JSON.parse(document.getElementById('workflow-test-input').value || '{}')
    } catch {
      throw new Error('Input payload must be valid JSON.')
    }
    const body = {
      name: document.getElementById('workflow-test-name').value.trim(),
      description: document.getElementById('workflow-test-description').value.trim(),
      input_payload: input,
      assertions: readAssertions(),
    }
    if (state.editing) {
      await request(scoped(`/api/workflows/${id}/tests/${state.editing}`), body, 'PATCH')
    } else {
      await request(scoped(`/api/workflows/${id}/tests`), body, 'POST')
    }
    fillForm(null)
    await refresh()
    setStatus('Test case saved.')
  }

  async function removeTest(testId) {
    const id = workflowId()
    await request(scoped(`/api/workflows/${id}/tests/${testId}`), undefined, 'DELETE')
    if (state.editing === testId) fillForm(null)
    await refresh()
    setStatus('Test case deleted.')
  }

  async function runTests(testIds) {
    const id = workflowId()
    if (!id) throw new Error('Open a saved workflow before running tests.')
    if (saveWorkflow) await saveWorkflow()
    setStatus('Running workflow tests…')
    const report = await request(scoped(`/api/workflows/${id}/tests/run`), {
      test_ids: testIds ?? [],
    })
    renderReport(report)
    await refresh()
    setStatus(report.failed ? `${report.failed} test(s) failed.` : `${report.passed}/${report.total} PASS`)
    return report
  }

  async function inspectRun(runId) {
    if (watchRun) await watchRun(runId)
    if (openReplay) await openReplay(runId)
  }

  async function exportReport() {
    const id = workflowId()
    if (!id) throw new Error('Open a workflow before exporting tests.')
    const report = await request(scoped(`/api/workflows/${id}/test-runs?format=json`), undefined, 'GET')
    const blob = new Blob([JSON.stringify(report, null, 2)], { type: 'application/json' })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = `${id}-test-report.json`
    link.click()
    URL.revokeObjectURL(url)
    setStatus('Exported JSON test report.')
  }

  function renderExplorer(host) {
    if (!host) return
    host.replaceChildren()
    const open = document.createElement('button')
    open.type = 'button'
    open.className = 'primary'
    open.textContent = 'Open Workflow Tests'
    open.onclick = () => openPanel().catch(error => setStatus(error.message, true))
    const hint = document.createElement('p')
    hint.className = 'explorer-empty'
    hint.textContent = state.latest
      ? `Latest regression: ${pillText(state.latest)}.`
      : 'Create test cases, run the suite, and inspect failures on the canvas.'
    host.append(open, hint)
  }

  async function openPanel() {
    if (panel) panel.hidden = false
    if (!document.getElementById('workflow-test-assertions')?.children.length) fillForm(null)
    await refresh()
  }

  function close() {
    if (panel) panel.hidden = true
  }

  document.getElementById('workflow-tests-open')?.addEventListener('click', () => openPanel().catch(error => setStatus(error.message, true)))
  document.getElementById('workflow-tests-close')?.addEventListener('click', close)
  document.getElementById('workflow-tests-pill')?.addEventListener('click', () => openPanel().catch(error => setStatus(error.message, true)))
  document.getElementById('workflow-tests-run-all')?.addEventListener('click', () => runTests([]).catch(error => setStatus(error.message, true)))
  document.getElementById('workflow-tests-export')?.addEventListener('click', () => exportReport().catch(error => setStatus(error.message, true)))
  document.getElementById('workflow-test-add-assertion')?.addEventListener('click', () => addAssertionRow())
  document.getElementById('workflow-test-form')?.addEventListener('submit', event => saveTest(event).catch(error => setStatus(error.message, true)))

  return { open: openPanel, close, refresh, renderExplorer, updatePill }
}
