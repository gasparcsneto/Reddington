const durationUnits = [86_400_000n, 3_600_000n, 60_000n, 1000n, 1n]
const maxDuration = (1n << 63n) - 1n

const numericText = (value) => String(value?.rawJSON ?? value)

export function workflowRunRetention(request, apiFetch, decode, afterApply) {
  const byId = (id) => document.getElementById(id)
  const panel = byId('workflow-retention')
  const form = byId('retention-policy-form')
  const mode = byId('retention-mode')
  const duration = byId('retention-duration')
  const durationUnit = byId('retention-unit')
  const save = byId('retention-policy-save')
  const refresh = byId('retention-policy-refresh')
  const preview = byId('retention-preview')
  const next = byId('retention-next')
  const review = byId('retention-review')
  const confirm = byId('retention-confirm')
  const cancel = byId('retention-cancel')
  const candidates = byId('retention-candidates')
  const status = byId('retention-status')
  const empty = byId('retention-no-workflow')
  let active = false
  let workflow
  let policy
  let dirty = false
  let page
  let pending

  const base = () => `/api/workflows/${encodeURIComponent(workflow)}/retention`

  function controls() {
    const waiting = Boolean(pending)
    const enabled = mode.value === 'after'
    form.hidden = !policy
    byId('retention-age-fields').hidden = !enabled
    duration.disabled = waiting || !enabled
    durationUnit.disabled = waiting || !enabled
    mode.disabled = waiting
    save.disabled = waiting
    refresh.disabled = waiting || !workflow
    preview.disabled = waiting || dirty
    preview.hidden = !policy || policy.age_ms === null
    next.hidden = !page?.next
    next.disabled = waiting
    confirm.hidden = !page?.plan.candidates.length
    confirm.disabled = waiting
    cancel.disabled = waiting
  }

  function clearReview() {
    page = undefined
    review.hidden = true
    candidates.replaceChildren()
  }

  function configureFields(current) {
    policy = current
    dirty = false
    mode.value = current.age_ms === null ? 'disabled' : 'after'
    if (current.age_ms === null) {
      duration.value = ''
      durationUnit.value = String(durationUnits[0])
    } else {
      const exact = BigInt(numericText(current.age_ms))
      const unit = durationUnits.find(value => exact % value === 0n)
      duration.value = String(exact / unit)
      durationUnit.value = String(unit)
    }
  }

  function durationMs() {
    if (!/^[1-9][0-9]*$/.test(duration.value)) throw new Error('Enter a positive whole duration.')
    const exact = BigInt(duration.value) * BigInt(durationUnit.value)
    if (exact > maxDuration) throw new Error('The retention duration exceeds the supported limit.')
    if (exact <= BigInt(Number.MAX_SAFE_INTEGER)) return Number(exact)
    if (typeof JSON.rawJSON !== 'function') throw new Error('Use a smaller duration in this browser.')
    return JSON.rawJSON(String(exact))
  }

  async function run(operation, fallback) {
    if (pending || !workflow || !active || !panel.open) return
    const controller = new AbortController()
    pending = controller
    status.textContent = ''
    controls()
    let focus = fallback
    try {
      focus = await operation(controller.signal) ?? focus
    } catch (error) {
      if (!controller.signal.aborted) status.textContent = error.message
    } finally {
      if (pending === controller) {
        pending = undefined
        controls()
        focus?.focus()
      }
    }
  }

  function invalidate(id) {
    pending?.abort()
    pending = undefined
    workflow = id
    policy = undefined
    clearReview()
    status.textContent = ''
    empty.hidden = Boolean(id)
    controls()
  }

  function load(focus) {
    return run(async (signal) => {
      const current = await request(base(), undefined, 'GET', signal, decode)
      if (!signal.aborted) {
        clearReview()
        configureFields(current)
      }
    }, focus)
  }

  panel.ontoggle = () => {
    if (panel.open && !policy) void load()
  }

  refresh.onclick = () => load(refresh)

  function editPolicy() {
    dirty = true
    clearReview()
    status.textContent = ''
    controls()
  }

  mode.onchange = editPolicy
  duration.oninput = editPolicy
  durationUnit.onchange = editPolicy

  form.onsubmit = (event) => {
    event.preventDefault()
    void run(async (signal) => {
      clearReview()
      const retention = mode.value === 'after' ? { mode: 'after', age_ms: durationMs() } : { mode: 'disabled' }
      const current = await request(base(), { expected_revision: policy.revision, retention }, 'PUT', signal, decode)
      if (signal.aborted) return
      configureFields(current)
      status.textContent = current.age_ms === null ? 'Retention disabled.' : 'Retention policy saved.'
    }, save)
  }

  function showReview(nextPage) {
    page = nextPage
    byId('retention-workflow').textContent = nextPage.plan.workflow_id
    const cutoff = new Date(Number(numericText(nextPage.plan.cutoff_ms)))
    byId('retention-cutoff').textContent = Number.isNaN(cutoff.valueOf()) ? 'Before supported timestamps' : cutoff.toISOString()
    byId('retention-protected').textContent = `${nextPage.protected} protected runs on this page.`
    byId('retention-no-candidates').hidden = Boolean(nextPage.plan.candidates.length)
    for (const run of nextPage.plan.candidates) {
      const row = document.createElement('li')
      row.textContent = `#${numericText(run.run_id)} · r${run.revision} · ${run.state.replaceAll('_', ' ')}`
      candidates.append(row)
    }
    review.hidden = false
  }

  function reviewPage(cursor) {
    void run(async (signal) => {
      clearReview()
      const found = await request(`${base()}/preview`, { after: cursor }, 'POST', signal, decode)
      if (signal.aborted) return
      showReview(found)
      return byId('retention-review-heading')
    }, preview)
  }

  preview.onclick = () => reviewPage(null)
  next.onclick = () => reviewPage(page?.next)
  cancel.onclick = () => {
    clearReview()
    status.textContent = 'Review closed.'
    controls()
    preview.focus()
  }

  confirm.onclick = () => {
    void run(async (signal) => {
      const reviewed = page
      const response = await apiFetch(`${base()}/apply`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'If-Match': `"${reviewed.confirmation}"` },
        body: JSON.stringify(reviewed.plan),
        signal,
      })
      const result = decode(await response.text())
      if (signal.aborted) return
      if (!response.ok) {
        if (response.status === 409) clearReview()
        throw new Error(result?.message ?? `Request failed (${response.status}).`)
      }
      clearReview()
      const summary = result.reused
        ? 'This batch was already applied.'
        : `Compacted details for ${result.run_ids.length} runs.`
      status.textContent = summary
      try {
        await afterApply(result.run_ids, signal)
      } catch {
        if (!signal.aborted) status.textContent = `${summary} Run history could not be refreshed.`
      }
    }, preview)
  }

  return {
    attach() {
      active = true
      panel.hidden = false
      if (panel.open && !policy) void load()
    },
    reset() {
      active = false
      panel.open = false
      panel.hidden = true
      invalidate(undefined)
    },
    publication(id, revision) {
      const selected = revision ? id : undefined
      if (workflow === selected) return
      invalidate(selected)
      if (panel.open && selected) void load()
    },
  }
}
