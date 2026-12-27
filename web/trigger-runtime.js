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

function curlSnippet(path, method, authEnv, auth) {
  const url = webhookUrl(path)
  const verb = method || 'POST'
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
  if (expr.startsWith('@every ')) return `CRON • ${expr.slice(7)}`
  if (expr.startsWith('interval:')) return `CRON • ${expr.slice(9)}s`
  if (expr === '*/5 * * * *') return 'CRON • 5m'
  if (expr === '0 * * * *') return 'CRON • 1h'
  if (expr === '0 9 * * *') return 'CRON • 09:00'
  return `CRON • ${expr}`
}

export function triggerRuntime({
  request,
  scoped,
  message,
  getDoc,
  getRevision,
  saveWorkflow,
  watchRun,
  openReplay,
  openWorkflow,
  draw,
  onCompareToggle,
}) {
  const state = { triggers: [], history: [], filter: 'all', selected: null }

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
    if (byId('trigger-curl-snippet')) byId('trigger-curl-snippet').value = path ? curlSnippet(path, method, auth, binding.options?.auth) : ''
    if (byId('trigger-next-run')) {
      byId('trigger-next-run').textContent = registration?.next_run_preview
        || (binding.schedule ? `Next run after register · ${binding.schedule}` : 'Register a schedule to preview the next run.')
    }
    if (byId('trigger-test-payload') && !byId('trigger-test-payload').value.trim()) {
      byId('trigger-test-payload').value = '{\n  "prompt": "triage this inbound event",\n  "text": "Contact ana.silva@example.com about invoice 104."\n}'
    }
  }

  async function refresh() {
    const [triggers, history] = await Promise.all([
      request(scoped('/api/triggers'), undefined, 'GET'),
      request(scoped(`/api/runs/history?trigger_type=${encodeURIComponent(state.filter)}&limit=40`), undefined, 'GET'),
    ])
    state.triggers = triggers ?? []
    state.history = history ?? []
    renderPanel()
    // Redrawing fills the trigger section for the selected node, and hides it for any other kind.
    draw?.()
    return state
  }

  async function syncActiveWorkflow() {
    if (saveWorkflow) await saveWorkflow()
    const doc = getDoc?.()
    if (!doc) throw new Error('Open a workflow before registering triggers.')
    const result = await request(scoped('/api/triggers/sync'), {
      workspace_id: undefined,
      workflow_id: doc.id,
      workflow: doc,
    })
    await refresh()
    message?.(`Registered ${result.triggers?.length ?? 0} trigger${(result.triggers?.length ?? 0) === 1 ? '' : 's'}.`)
    return result
  }

  async function testFire(node) {
    const registration = registrationFor(node) ?? (await syncActiveWorkflow(), registrationFor(node))
    if (!registration) throw new Error('Register this trigger before test firing.')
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
        meta.textContent = `${item.trigger_type} · ${item.enabled ? 'Active' : 'Paused'} · fired ${item.trigger_count} · last ${formatTime(item.last_triggered_at)}`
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
        const replay = document.createElement('button')
        replay.type = 'button'
        replay.textContent = 'Replay in Canvas'
        replay.onclick = () => runUi(async () => {
          if (openWorkflow) await openWorkflow(item.workflow_id)
          if (openReplay) await openReplay(item.run_id)
        })
        row.append(pick, title, meta, cost, replay)
        historyList.append(row)
      }
    }
  }

  async function open() {
    const panel = byId('triggers-history-panel')
    if (panel) panel.hidden = false
    await refresh()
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
    byId('trigger-test-fire')?.addEventListener('click', () => runUi(async () => {
      const doc = getDoc?.()
      const node = doc?.nodes?.find(item => item.kind === 'trigger')
      await testFire(node)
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
    registrationFor,
    state: () => state,
  }
}
