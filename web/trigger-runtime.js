import { runAnnotationButton, savedTimeCaption } from './run-annotations.js'
import { historyOperations } from './run-history-ops.js'
import { runDiagnosticButton } from './run-diagnostics.js'

const byId = (id) => document.getElementById(id)

function formatTime(ms) {
  if (!ms) return 'never'
  try {
    return new Date(ms).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC')
  } catch {
    return String(ms)
  }
}

function webhookUrl(path) {
  if (!path) return ''
  return `${window.location.origin}/api/webhooks/${path.replace(/^\/+/, '')}`
}

// What the status line under the test URL says for each state of the listening.
export function listenLine(shown, now = Date.now()) {
  if (shown.state === 'listening') {
    const left = Math.max(0, Math.ceil((shown.expires_ms - now) / 1000))
    return `Listening for one call · ${left}s left`
  }
  if (shown.state === 'received') {
    const call = shown.received
    const run = call.run_id ? ` · run #${call.run_id}` : ''
    const answered = call.answered ? ` · answered ${call.answered}` : ' · running'
    return `Received ${call.method} at ${formatTime(call.at_ms)}${run}${answered}`
  }
  if (shown.state === 'expired') return 'No call arrived in two minutes.'
  return ''
}

function curlSnippet(path, method, authEnv, auth, signatureHeader, signatureTime) {
  const url = webhookUrl(path)
  const verb = method || 'POST'
  if (authEnv && auth === 'signature' && signatureTime) {
    // The caller signs the time with the bytes it sends; a call caught on its way is refused once the time has passed.
    const body = verb === 'GET' ? '' : '{"prompt":"triage this inbound event"}'
    const signed = signatureTime === 'slack' ? `printf 'v0:%s:%s' "$T" "$BODY"` : `printf '%s.%s' "$T" "$BODY"`
    const sign = `T=$(date +%s)\nSIG=$(${signed} | openssl dgst -sha256 -hmac "$${authEnv}" | sed 's/^.* //')`
    const headers = signatureTime === 'slack'
      ? `  -H "X-Slack-Request-Timestamp: $T" \\\n  -H "X-Slack-Signature: v0=$SIG"`
      : `  -H "Stripe-Signature: t=$T,v1=$SIG"`
    const send = verb === 'GET'
      ? `curl -X GET "${url}" \\\n${headers}`
      : `curl -X ${verb} "${url}" \\\n  -H "Content-Type: application/json" \\\n${headers} \\\n  -d "$BODY"`
    return `BODY='${body}'\n${sign}\n${send}`
  }
  if (authEnv && auth === 'signature') {
    // The caller signs the bytes it sends; the secret itself is not sent.
    const header = signatureHeader || 'X-Hub-Signature-256'
    const body = verb === 'GET' ? '' : '{"prompt":"triage this inbound event"}'
    const sign = `SIG=$(printf '%s' "$BODY" | openssl dgst -sha256 -hmac "$${authEnv}" | sed 's/^.* //')`
    const send = verb === 'GET'
      ? `curl -X GET "${url}" \\\n  -H "${header}: sha256=$SIG"`
      : `curl -X ${verb} "${url}" \\\n  -H "Content-Type: application/json" \\\n  -H "${header}: sha256=$SIG" \\\n  -d "$BODY"`
    return `BODY='${body}'\n${sign}\n${send}`
  }
  // How the caller signs in follows the trigger: the secret itself, a
  // user:password pair, or a token the caller signs with the secret.
  const secret = !authEnv ? ''
    : auth === 'basic' ? ` \\\n  -u "$${authEnv}"`
    : auth === 'jwt' ? ` \\\n  -H "Authorization: Bearer $TOKEN_SIGNED_WITH_${authEnv}"`
    : ` \\\n  -H "X-Reddington-Secret: $${authEnv}"`
  if (verb === 'GET') return `curl -X GET "${url}"${secret}`
  return `curl -X ${verb} "${url}" \\\n  -H "Content-Type: application/json"${secret} \\\n  -d '{"prompt":"triage this inbound event"}'`
}

function compactSchedule(expr) {
  if (!expr) return 'CRON'
  // "0 9 * * * jitter:5m": the line's own label, and how much later it may run.
  const jitter = /\s+jitter:(\S+)$/.exec(expr)
  if (jitter) return `${compactSchedule(expr.slice(0, jitter.index))} +≤${jitter[1]}`
  if (expr.startsWith('@every ')) return `CRON • ${expr.slice(7)}`
  if (expr.startsWith('interval:')) return `CRON • ${expr.slice(9)}s`
  const once = /^(?:(?:CRON_)?TZ=\S+\s+)?at:\s*(\S+)/.exec(expr)
  if (once) return `ONCE • ${once[1].replace('T', ' ')}`
  if (expr.startsWith('in:')) return `ONCE • in ${expr.slice(3).trim()}`
  if (/^in\s+/i.test(expr)) return `ONCE • ${expr}`
  const absolute = /^(?:(?:CRON_)?TZ=\S+\s+)?(\d{4}-\d{2}-\d{2}[Tt ].+)/.exec(expr)
  if (absolute) return `ONCE • ${absolute[1].replace(/[Tt]/, ' ')}`
  if (expr === '*/5 * * * *') return 'CRON • 5m'
  if (expr === '0 * * * *') return 'CRON • 1h'
  if (expr === '0 9 * * *') return 'CRON • 09:00'
  return `CRON • ${expr}`
}

export function triggerRuntime({
  request,
  apiFetch,
  scoped,
  message,
  getDoc,
  getRevision,
  saveWorkflow,
  watchRun,
  openReplay,
  observeRun,
  getRole,
  draw,
  onCompareToggle,
}) {
  const PAGE = 40
  // The most runs one call replays; the server refuses more.
  const REPLAY_AT_ONCE = 50
  // A call to replay several runs is on its way. A second one would start every run again.
  let replaying = false
  const state = {
    triggers: [], history: [], filter: 'all', selected: null, inspected: null, listening: null,
    // The other filters of the run history, and whether older runs than those shown may exist.
    status: 'all', from: '', to: '', vote: 'all', tag: '', thisWorkflow: false, older: false,
    metadataKey: '', metadataValue: '', presetWorkflow: null, fromMs: null, toMs: null,
  }
  let historyVersion = 0
  let historyScope = null

  // A time typed on this computer's clock, as the instant the server compares with.
  function instant(value) {
    const millis = value ? new Date(value).getTime() : NaN
    return Number.isFinite(millis) && millis >= 0 ? millis : null
  }

  // The list of runs that the filters ask for; `before` is the last run of the page already shown.
  function historyFilters() {
    const query = new URLSearchParams()
    if (state.filter !== 'all') query.set('trigger_type', state.filter)
    if (state.status !== 'all') query.set('status', state.status)
    if (state.vote !== 'all') query.set('vote', state.vote)
    if (state.tag.trim()) query.set('tag', state.tag.trim())
    const metadataKey = state.metadataKey.trim()
    const metadataValue = state.metadataValue.trim()
    if (metadataKey) {
      query.set('metadata_key', metadataKey)
      if (metadataValue) query.set('metadata_value', metadataValue)
    }
    const from = state.fromMs ?? instant(state.from)
    const to = state.toMs ?? instant(state.to)
    if (from !== null) query.set('started_after', String(from))
    if (to !== null) query.set('started_before', String(to))
    const workflow = state.thisWorkflow ? state.presetWorkflow ?? getDoc?.()?.id : null
    if (workflow) query.set('workflow_id', workflow)
    return query
  }

  function historyPath(before) {
    const query = historyFilters()
    query.set('limit', String(PAGE))
    if (before) query.set('before', String(before))
    return scoped(`/api/runs/history?${query}`)
  }

  function localInstant(ms) {
    if (ms == null) return ''
    const date = new Date(ms)
    return new Date(ms - date.getTimezoneOffset() * 60_000).toISOString().slice(0, -1)
  }

  function displayHistoryFilters(filters) {
    Object.assign(state, {
      filter: filters.trigger_type || 'all',
      status: filters.status || 'all',
      vote: filters.vote || 'all',
      tag: filters.tag || '',
      from: localInstant(filters.started_after),
      to: localInstant(filters.started_before),
      fromMs: filters.started_after ?? null,
      toMs: filters.started_before ?? null,
      metadataKey: filters.metadata_key || '',
      metadataValue: filters.metadata_value || '',
      thisWorkflow: Boolean(filters.workflow_id),
      presetWorkflow: filters.workflow_id || null,
    })
    byId('history-this-workflow').checked = state.thisWorkflow
    for (const [id, key] of Object.entries(historyFields)) byId(id).value = state[key]
    for (const button of document.querySelectorAll('[data-history-filter]')) {
      button.setAttribute('aria-pressed', String(button.dataset.historyFilter === state.filter))
    }
  }

  async function applyHistoryFilters(filters) {
    displayHistoryFilters(filters)
    await refresh()
  }

  const historyFields = { 'history-status': 'status', 'history-from': 'from', 'history-to': 'to',
    'history-vote': 'vote', 'history-tag': 'tag',
    'history-metadata-key': 'metadataKey', 'history-metadata-value': 'metadataValue' }

  const historyOps = historyOperations({
    request, scoped, getRole, getFilters: () => historyFilters().toString(),
    applyFilters: applyHistoryFilters, refreshHistory: refresh, message,
  })

  function registrationFor(node) {
    const doc = getDoc?.()
    if (!doc || !node) return null
    return state.triggers.find(item => item.workflow_id === doc.id && item.node_id === node.id) ?? null
  }

  function badges(node) {
    const binding = node.trigger ?? { trigger_type: 'manual' }
    const registration = registrationFor(node)
    if (registration && !registration.enabled) return ['PAUSED']
    if (binding.trigger_type === 'webhook') {
      return [registration?.enabled ? 'WEBHOOK • LIVE' : 'WEBHOOK']
    }
    if (binding.trigger_type === 'schedule') {
      return [compactSchedule(binding.schedule)]
    }
    return ['MANUAL']
  }

  function fillInspector(node) {
    const live = byId('trigger-runtime-fields')
    if (!live) return
    const active = node?.kind === 'trigger'
    live.hidden = !active
    if (!active) return
    const binding = node.trigger ?? { trigger_type: 'manual' }
    const type = binding.trigger_type ?? 'manual'
    // The test call panel belongs to the trigger it was opened for.
    if (state.inspected !== node.id) {
      state.inspected = node.id
      if (!state.listening || state.listening.node !== node.id) showListening(null)
    }
    byId('trigger-webhook-runtime').hidden = type !== 'webhook'
    byId('trigger-schedule-runtime').hidden = type !== 'schedule'
    const registration = registrationFor(node)
    const badge = byId('trigger-live-badge')
    if (badge) {
      badge.textContent = registration
        ? (registration.enabled ? 'Active' : 'Paused')
        : 'Unregistered'
      badge.dataset.state = registration ? (registration.enabled ? 'active' : 'paused') : 'idle'
    }
    const path = binding.path ?? ''
    const method = binding.method ?? 'POST'
    const auth = binding.secret_env ?? ''
    if (byId('trigger-webhook-url')) byId('trigger-webhook-url').value = path ? webhookUrl(path) : ''
    if (byId('trigger-curl-snippet')) byId('trigger-curl-snippet').value = path ? curlSnippet(path, method, auth, binding.options?.auth, binding.options?.signature_header, binding.options?.signature_time) : ''
    if (byId('trigger-next-run')) {
      byId('trigger-next-run').textContent = registration?.next_run_preview
        || (binding.schedule ? `Next run after register · ${binding.schedule}` : 'Register a schedule to preview the next run.')
    }
    if (byId('trigger-test-payload') && !byId('trigger-test-payload').value.trim()) {
      byId('trigger-test-payload').value = '{\n  "prompt": "triage this inbound event",\n  "text": "Contact ana.silva@example.com about invoice 104."\n}'
    }
  }

  async function refresh() {
    const version = ++historyVersion
    const where = scoped('/')
    const switched = historyScope !== null && historyScope !== where
    historyScope = where
    if (switched) displayHistoryFilters({})
    const [triggers, history] = await Promise.all([
      request(scoped('/api/triggers'), undefined, 'GET'),
      request(historyPath(), undefined, 'GET'),
    ])
    if (version !== historyVersion) return state
    state.triggers = triggers ?? []
    state.history = history ?? []
    state.older = state.history.length === PAGE
    renderPanel()
    // Redrawing fills the trigger section for the selected node, and hides it for any other kind.
    draw?.()
    if (switched && !byId('triggers-history-panel').hidden) await historyOps.refresh()
    return state
  }

  // The page after the runs shown: older ones, with the same filters.
  async function loadOlder() {
    const last = state.history[state.history.length - 1]
    if (!last) return
    const version = historyVersion
    const page = (await request(historyPath(last.run_id), undefined, 'GET')) ?? []
    if (version !== historyVersion || last !== state.history.at(-1)) return
    state.history = state.history.concat(page)
    state.older = page.length === PAGE
    renderPanel()
  }

  async function syncActiveWorkflow() {
    const workflowId = getDoc?.()?.id
    const workspace = scoped('/')
    if (saveWorkflow) await saveWorkflow()
    const doc = getDoc?.()
    if (workflowId !== doc?.id || workspace !== scoped('/')) {
      throw new Error('The open workflow changed before trigger publication.')
    }
    const revision = getRevision?.()
    if (!doc || !revision) throw new Error('Save a workflow revision before publishing triggers.')
    const result = await request(scoped('/api/triggers/sync'), {
      workflow_id: doc.id,
      publication_revision: revision,
    })
    await refresh()
    message?.(`Published ${result.triggers?.length ?? 0} trigger(s) for revision ${revision}.`)
    return result
  }

  async function unpublishActiveWorkflow() {
    const doc = getDoc?.()
    const published = state.triggers.find(trigger => trigger.workflow_id === doc?.id
      && trigger.enabled && trigger.publication_revision)
    if (!published) throw new Error('This workflow has no active trigger publication.')
    await request(scoped(`/api/triggers/publications/${encodeURIComponent(doc.id)}`),
      { publication_revision: published.publication_revision }, 'DELETE')
    await refresh()
    message?.(`Unpublished triggers for revision ${published.publication_revision}.`)
  }

  async function testRegistration(node) {
    if (!node || node.kind !== 'trigger') throw new Error('Select a trigger to test.')
    const existing = registrationFor(node)
    if (existing) return existing
    const workflowId = getDoc?.()?.id
    const workspace = scoped('/')
    if (saveWorkflow) await saveWorkflow()
    const doc = getDoc?.()
    if (!doc || doc.id !== workflowId || workspace !== scoped('/')) {
      throw new Error('The open workflow changed before preparing the trigger test.')
    }
    const registered = await request(scoped('/api/triggers/tests'), {
      workflow_id: doc.id,
      node_id: node.id,
    })
    await refresh()
    return registered
  }

  async function testFire(node) {
    const registration = await testRegistration(node)
    let payload = {}
    const raw = byId('trigger-test-payload')?.value?.trim()
    if (raw) payload = JSON.parse(raw)
    const result = await request(`/api/triggers/${encodeURIComponent(registration.id)}/test`, { payload })
    if (byId('trigger-test-result')) {
      byId('trigger-test-result').textContent = JSON.stringify(result, null, 2)
    }
    if (result.run_id && watchRun) await watchRun(result.run_id)
    await refresh()
    message?.(result.ok ? `Test fire succeeded · run #${result.run_id}` : `Test fire finished · run #${result.run_id}`, !result.ok)
    return result
  }

  // What is shown under the webhook URL while, and after, a test call is listened for.
  function showListening(shown) {
    const fields = byId('trigger-listen-fields')
    if (!fields) return
    const active = Boolean(shown) && shown.state !== 'idle'
    fields.hidden = !active
    const button = byId('trigger-listen')
    if (button) button.textContent = shown?.state === 'listening' ? 'Stop listening' : 'Listen for a test call'
    if (!active) return
    byId('trigger-test-url').value = `${window.location.origin}${shown.test_path}`
    byId('trigger-listen-status').textContent = listenLine(shown)
    const result = byId('trigger-listen-result')
    result.hidden = shown.state !== 'received'
    if (shown.state === 'received') {
      const { method, headers, query, body } = shown.received
      result.textContent = JSON.stringify({ method, headers, query, body }, null, 2)
    }
  }

  function stopPolling() {
    if (state.listening?.timer) clearTimeout(state.listening.timer)
    state.listening = null
  }

  async function poll(listening) {
    if (state.listening !== listening) return
    let shown
    try {
      shown = await request(`/api/triggers/${encodeURIComponent(listening.id)}/listen`, undefined, 'GET')
    } catch (error) {
      stopPolling()
      message?.(error.message, true)
      return
    }
    if (state.listening !== listening) return
    if (state.inspected === listening.node) showListening(shown)
    // Asked again while it listens, and until the call that arrived has been answered.
    const waiting = shown.state === 'listening' || (shown.state === 'received' && !shown.received.answered)
    if (shown.state === 'received' && !listening.seen) {
      listening.seen = true
      // The body that arrived becomes the test payload, so Test Fire sends it again.
      const payload = byId('trigger-test-payload')
      if (payload && shown.received.body !== null && typeof shown.received.body === 'object') {
        payload.value = JSON.stringify(shown.received.body, null, 2)
      }
    }
    if (shown.state === 'received' && shown.received.run_id && !listening.watched) {
      listening.watched = true
      message?.(`Test call received · run #${shown.received.run_id}`)
      if (watchRun) watchRun(shown.received.run_id).catch(() => {})
      refresh().catch(() => {})
    }
    if (!waiting) {
      if (shown.state === 'expired') message?.('No test call arrived in two minutes.', true)
      state.listening = null
      return
    }
    listening.timer = setTimeout(() => poll(listening), 1000)
  }

  async function listenForTestCall(node) {
    if (!node || node.trigger?.trigger_type !== 'webhook') throw new Error('Select a webhook trigger to listen for a test call.')
    if (state.listening) {
      const { id } = state.listening
      stopPolling()
      await request(`/api/triggers/${encodeURIComponent(id)}/listen`, undefined, 'DELETE')
      showListening(null)
      message?.('Stopped listening.')
      return null
    }
    const registration = await testRegistration(node)
    const shown = await request(`/api/triggers/${encodeURIComponent(registration.id)}/listen`, {})
    const listening = { id: registration.id, node: node.id, timer: null, seen: false, watched: false }
    state.listening = listening
    state.inspected = node.id
    showListening(shown)
    listening.timer = setTimeout(() => poll(listening), 1000)
    return shown
  }

  function renderPanel() {
    const triggerList = byId('triggers-panel-list')
    const historyList = byId('triggers-history-list')
    if (triggerList) {
      triggerList.replaceChildren()
      if (!state.triggers.length) {
        const empty = document.createElement('p')
        empty.textContent = 'No registered webhooks or schedules in this workspace.'
        triggerList.append(empty)
      }
      for (const item of state.triggers) {
        const row = document.createElement('article')
        row.className = 'trigger-card'
        row.dataset.triggerId = item.id
        const title = document.createElement('strong')
        title.textContent = `${item.workflow_name} · ${item.node_id}`
        const meta = document.createElement('span')
        const published = item.publication_revision ? ` · revision ${item.publication_revision}` : ''
        meta.textContent = `${item.trigger_type} · ${item.enabled ? 'Active' : 'Paused'}${published} · fired ${item.trigger_count} · last ${formatTime(item.last_triggered_at)}`
        const url = document.createElement('code')
        url.textContent = item.webhook_url || item.schedule_expr || 'manual'
        const actions = document.createElement('div')
        actions.className = 'chat-actions'
        const toggle = document.createElement('button')
        toggle.type = 'button'
        toggle.textContent = item.enabled ? 'Pause' : 'Enable'
        toggle.onclick = () => runUi(async () => {
          await request(`/api/triggers/${encodeURIComponent(item.id)}`, { enabled: !item.enabled }, 'PATCH')
          await refresh()
        })
        const copy = document.createElement('button')
        copy.type = 'button'
        copy.textContent = 'Copy URL'
        copy.hidden = !item.webhook_path
        copy.onclick = () => runUi(async () => {
          const value = webhookUrl(item.webhook_path)
          try { await navigator.clipboard.writeText(value) } catch { /* clipboard may be unavailable */ }
          message?.(`Copied ${value}`)
        })
        const test = document.createElement('button')
        test.type = 'button'
        test.textContent = 'Test Fire'
        test.onclick = () => runUi(async () => {
          const result = await request(`/api/triggers/${encodeURIComponent(item.id)}/test`, { payload: { prompt: 'panel test fire', text: 'panel test fire' } })
          if (result.run_id && watchRun) await watchRun(result.run_id)
          await refresh()
          message?.(`Test fire run #${result.run_id}`)
        })
        actions.append(toggle, copy, test)
        row.append(title, meta, url, actions)
        triggerList.append(row)
      }
    }
    if (historyList) {
      historyList.replaceChildren()
      if (!state.history.length) {
        const empty = document.createElement('p')
        empty.textContent = 'No runs yet for this filter.'
        historyList.append(empty)
      }
      for (const item of state.history) {
        const row = document.createElement('article')
        row.className = 'history-run-card'
        row.dataset.runId = String(item.run_id)
        const pick = document.createElement('label')
        pick.className = 'checkbox-row'
        const checkbox = document.createElement('input')
        checkbox.type = 'checkbox'
        checkbox.dataset.compareRun = String(item.run_id)
        checkbox.addEventListener('change', () => onCompareToggle?.(item.run_id, checkbox.checked))
        pick.append(checkbox, document.createTextNode(' Compare'))
        const title = document.createElement('strong')
        title.textContent = `#${item.run_id} · ${item.workflow_name}`
        const meta = document.createElement('span')
        meta.className = `status-pill status-${item.status}`
        meta.textContent = `${item.trigger_type} · ${item.status} · ${item.duration_ms} ms`
        const cost = document.createElement('span')
        cost.className = 'cost-pill'
        cost.textContent = `$${Number(item.total_cost_usd ?? 0).toFixed(4)} · ${item.node_count} nodes · ${formatTime(item.created_at)}`
        const workspaceId = new URL(scoped('/'), location.origin).searchParams.get('workspace_id') || 'default'
        const place = scoped('/')
        const isCurrent = () => scoped('/') === place
        const replay = document.createElement('button')
        replay.type = 'button'
        replay.textContent = 'Inspect timeline'
        replay.onclick = () => runUi(() => openReplay?.(item.run_id, item.workflow_id, workspaceId, false, isCurrent))
        const diagnostics = runDiagnosticButton({
          apiFetch, runId: item.run_id, workspaceId, isCurrent, onInspect: openReplay, onObserve: observeRun,
        })
        const annotate = runAnnotationButton(request, item.run_id, item.annotation,
          () => runUi(() => refresh()))
        const saved = savedTimeCaption(item.annotation)
        if (saved) meta.textContent = `${meta.textContent} · ${saved}`
        row.append(pick, title, meta, cost, replay, diagnostics, annotate, ...historyOps.pick(item))
        historyList.append(row)
      }
    }
    const fixed = byId('history-workflow-scope')
    fixed.hidden = !state.presetWorkflow
    fixed.textContent = state.presetWorkflow ? `Workflow: ${state.presetWorkflow}` : ''
    const older = byId('history-older')
    if (older) older.hidden = !state.older
    const again = byId('replay-failed-runs')
    if (again) {
      const failed = failedShown().length
      // While a call is on its way the button takes no second one.
      again.disabled = failed === 0 || replaying
      again.textContent = replaying ? 'Replaying…' : failed ? `Replay failed runs shown (${failed})` : 'Replay failed runs shown'
    }
  }

  // The runs in the list that failed (not the ones a person cancelled), oldest first.
  function failedShown() {
    return state.history.filter(item => item.state === 'dead_letter').map(item => item.run_id).sort((a, b) => a - b)
  }

  // What the server says when it refuses the whole call before replaying anything.
  const REFUSED_WHOLE = ['invalid_input', 'forbidden']

  // Replays each failed run in the list as its own new run, and says which could not be.
  // The call is sent once: it is not idempotent, and it is never sent again by itself.
  async function replayFailed() {
    if (replaying) return
    const runs = failedShown().slice(0, REPLAY_AT_ONCE)
    if (!runs.length) return
    const more = failedShown().length - runs.length
    const asked = `Replay ${runs.length} failed run${runs.length === 1 ? '' : 's'}${more > 0 ? ` (the oldest; ${more} more are left)` : ''}? `
      + 'Each starts a new run with the same input and revision, and its steps can have side effects again.'
    if (!window.confirm(asked)) return
    replaying = true
    renderPanel()
    let result
    try {
      result = await request('/api/runs/replay', { run_ids: runs })
    } catch (error) {
      replaying = false
      // Whatever happened, the list is read again: a run that did start shows in it.
      await refresh().catch(() => renderPanel())
      if (REFUSED_WHOLE.includes(error.cause?.error)) throw error
      throw new Error('No clear answer came back, so some of these runs may have been replayed. '
        + 'The call was not sent again. Read the list before replaying: a run replayed twice repeats its side effects.', { cause: error })
    }
    replaying = false
    const refused = result.refused.map(item => `#${item.run_id}: ${item.message}`)
    await refresh()
    message?.(`${result.replayed.length} replayed${refused.length ? `; ${refused.length} not replayed — ${refused.join('; ')}` : ''}.`, refused.length > 0 && result.replayed.length === 0)
  }

  async function open() {
    const panel = byId('triggers-history-panel')
    if (panel) panel.hidden = false
    await Promise.all([refresh(), historyOps.refresh()])
  }

  function close() {
    const panel = byId('triggers-history-panel')
    if (panel) panel.hidden = true
  }

  async function runUi(operation) {
    try {
      await operation()
    } catch (error) {
      message?.(error.message, true)
    }
  }

  function bind() {
    byId('triggers-history-open')?.addEventListener('click', () => runUi(() => open()))
    byId('triggers-history-close')?.addEventListener('click', () => close())
    byId('triggers-history-refresh')?.addEventListener('click', () => runUi(() => refresh()))
    byId('trigger-sync')?.addEventListener('click', () => runUi(() => syncActiveWorkflow()))
    byId('trigger-unpublish')?.addEventListener('click', () => runUi(() => unpublishActiveWorkflow()))
    byId('trigger-test-fire')?.addEventListener('click', () => runUi(async () => {
      const doc = getDoc?.()
      const node = doc?.nodes?.find(item => item.kind === 'trigger')
      await testFire(node)
    }))
    byId('trigger-listen')?.addEventListener('click', () => runUi(async () => {
      const doc = getDoc?.()
      const node = doc?.nodes?.find(item => item.id === state.inspected && item.kind === 'trigger')
        ?? doc?.nodes?.find(item => item.kind === 'trigger')
      await listenForTestCall(node)
    }))
    byId('trigger-copy-url')?.addEventListener('click', async () => {
      const value = byId('trigger-webhook-url')?.value
      if (!value) return
      try { await navigator.clipboard.writeText(value) } catch { /* clipboard may be unavailable */ }
      message?.('Copied webhook URL.')
    })
    byId('trigger-copy-curl')?.addEventListener('click', async () => {
      const value = byId('trigger-curl-snippet')?.value
      if (!value) return
      try { await navigator.clipboard.writeText(value) } catch { /* clipboard may be unavailable */ }
      message?.('Copied curl snippet.')
    })
    for (const button of document.querySelectorAll('[data-schedule-preset]')) {
      button.addEventListener('click', () => {
        const input = byId('trigger-schedule')
        if (!input) return
        input.value = button.dataset.schedulePreset
        input.dispatchEvent(new Event('change', { bubbles: true }))
      })
    }
    for (const button of document.querySelectorAll('[data-history-filter]')) {
      button.addEventListener('click', async () => {
        state.filter = button.dataset.historyFilter
        for (const item of document.querySelectorAll('[data-history-filter]')) {
          item.setAttribute('aria-pressed', String(item === button))
        }
        await runUi(() => refresh())
      })
    }
    for (const [id, key] of Object.entries(historyFields)) {
      byId(id)?.addEventListener('change', event => {
        state[key] = event.target.value
        if (key === 'from') state.fromMs = null
        if (key === 'to') state.toMs = null
        runUi(() => refresh())
      })
    }
    byId('history-this-workflow')?.addEventListener('change', event => {
      state.thisWorkflow = event.target.checked
      state.presetWorkflow = null
      runUi(() => refresh())
    })
    byId('history-clear')?.addEventListener('click', () => {
      Object.assign(state, { status: 'all', from: '', to: '', vote: 'all', tag: '',
        metadataKey: '', metadataValue: '', thisWorkflow: false, presetWorkflow: null, fromMs: null, toMs: null })
      byId('history-status').value = 'all'
      byId('history-from').value = ''
      byId('history-to').value = ''
      byId('history-vote').value = 'all'
      byId('history-tag').value = ''
      byId('history-metadata-key').value = ''
      byId('history-metadata-value').value = ''
      byId('history-this-workflow').checked = false
      runUi(() => refresh())
    })
    byId('history-older')?.addEventListener('click', () => runUi(() => loadOlder()))
    byId('replay-failed-runs')?.addEventListener('click', () => runUi(() => replayFailed()))
  }

  bind()

  return {
    badges,
    fillInspector,
    refresh,
    open,
    close,
    syncActiveWorkflow,
    testFire,
    listenForTestCall,
    registrationFor,
    state: () => state,
  }
}
