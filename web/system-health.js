const byId = (id) => document.getElementById(id)

function secretLeak(value) {
  const encoded = JSON.stringify(value)
  return encoded.includes('sk-') || encoded.includes('Bearer ') || encoded.includes('Authorization:')
}

export function systemHealth({ request, message }) {
  const dialog = byId('system-health-dialog')
  const pill = byId('system-health-open')
  const status = byId('system-health-status')
  const summary = byId('system-health-summary')
  const checks = byId('system-health-checks')
  const envList = byId('system-health-env')

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = error ? 'true' : 'false'
  }

  function renderPill(report) {
    if (!pill) return
    const healthy = report?.status === 'ok'
    const count = report?.node_kind_count ?? report?.node_kinds?.length ?? 28
    pill.dataset.state = healthy ? 'ok' : 'degraded'
    pill.replaceChildren()
    const dot = document.createElement('span')
    dot.className = 'system-health-dot'
    dot.textContent = '●'
    pill.append(dot, document.createTextNode(` ${healthy ? 'Healthy' : 'Degraded'} • ${count} Nodes`))
  }

  // Days each kind of history is kept; an unset keep time means "kept for ever".
  function retentionLine(retention) {
    if (!retention) return 'unknown'
    const part = (label, days) => `${label} ${Number.isInteger(days) ? `${days} d` : 'kept'}`
    return [part('chat', retention.chat_days), part('traces', retention.trace_days), part('audit', retention.audit_days)].join(' · ')
  }

  function renderSummary(report) {
    if (!summary) return
    summary.replaceChildren()
    const rows = [
      ['Status', report.status],
      ['Schema', `schema-${report.schema_version}`],
      ['Studio phase', String(report.studio_phase)],
      ['Node kinds', String(report.node_kind_count ?? report.node_kinds?.length ?? 0)],
      ['Templates', String(report.templates_count ?? 0)],
      ['Providers', `${report.providers?.total ?? 0} · ${report.providers?.standard ?? 0} standard · ${report.providers?.abliterated ?? 0} abliterated · ${report.providers?.local ?? 0} local · ${report.providers?.cloud ?? 0} cloud`],
      ['Database', report.database?.ok ? `ok · ${report.database.size_bytes} bytes · ${report.database.tables_count} tables` : 'unavailable'],
      ['Workspaces / workflows / runs', `${report.database?.workspaces_count ?? 0} / ${report.database?.workflows_count ?? 0} / ${report.database?.runs_count ?? 0}`],
      ['Triggers / files / cache / tables', `${report.database?.triggers_count ?? 0} / ${report.database?.files_count ?? 0} / ${report.database?.cache_entries_count ?? 0} / ${report.database?.data_tables_count ?? 0}`],
      ['Python', report.runtime?.python_version ?? 'unknown'],
      ['Rust binary', report.runtime?.rust_binary_present ? 'present' : 'missing'],
      ['Scheduler', report.runtime?.scheduler_active ? 'active' : 'off'],
      ['Queue workers', report.queue ? `${report.queue.workers_alive}/${report.queue.workers_configured} alive · ${report.queue.workers_busy} busy · peak ${report.queue.peak_concurrency} in parallel` : 'unknown'],
      ['History retention', retentionLine(report.protection?.retention)],
      ['Queue steps', report.queue ? `${report.queue.ready_steps} ready · ${report.queue.leased_steps} running · ${report.queue.sleeping_steps} waiting · ${report.queue.lease_recoveries} recovered leases` : 'unknown'],
    ]
    for (const [label, value] of rows) {
      const item = document.createElement('div')
      item.className = 'system-health-stat'
      const name = document.createElement('span')
      name.textContent = label
      const detail = document.createElement('strong')
      detail.textContent = value
      item.append(name, detail)
      summary.append(item)
    }
    if (envList) {
      envList.replaceChildren()
      for (const entry of report.env ?? []) {
        const item = document.createElement('li')
        item.textContent = `${entry.name}: ${entry.configured ? 'configured' : 'unset'}`
        envList.append(item)
      }
    }
  }

  function renderChecks(report) {
    if (!checks) return
    checks.replaceChildren()
    for (const check of report.checks ?? []) {
      const item = document.createElement('li')
      item.className = 'system-health-check'
      item.dataset.ok = check.ok ? 'true' : 'false'
      const heading = document.createElement('strong')
      heading.textContent = `${check.ok ? 'PASS' : 'FAIL'} · ${check.name}`
      const body = document.createElement('p')
      body.textContent = `${check.detail} · ${check.duration_ms} ms`
      item.append(heading, body)
      checks.append(item)
    }
  }

  async function refresh() {
    const report = await request('/api/system/health', undefined, 'GET')
    if (secretLeak(report)) throw new Error('System health payload leaked secret material.')
    renderPill(report)
    renderSummary(report)
    return report
  }

  async function runSelfCheck() {
    setStatus('Running self-check…')
    const report = await request('/api/system/self-check', {})
    if (secretLeak(report)) throw new Error('Self-check payload leaked secret material.')
    renderChecks(report)
    setStatus(report.ok ? 'Self-check passed.' : 'Self-check found issues.', !report.ok)
    return report
  }

  async function open() {
    if (!dialog) return
    dialog.showModal()
    setStatus('Loading system health…')
    try {
      await refresh()
      setStatus('Live runtime, database, and provider stats.')
    } catch (error) {
      setStatus(error.message, true)
      message?.(error.message, true)
    }
  }

  pill?.addEventListener('click', () => { open() })
  byId('system-health-close')?.addEventListener('click', () => dialog?.close())
  byId('system-health-refresh')?.addEventListener('click', async () => {
    try {
      await refresh()
      setStatus('Live runtime, database, and provider stats.')
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  byId('system-health-self-check')?.addEventListener('click', async () => {
    try {
      await refresh()
      await runSelfCheck()
    } catch (error) {
      setStatus(error.message, true)
      message?.(error.message, true)
    }
  })

  queueMicrotask(() => {
    refresh().catch(() => {
      if (pill) {
        pill.dataset.state = 'degraded'
        pill.textContent = '● Degraded • 28 Nodes'
      }
    })
  })

  return { open, refresh, runSelfCheck }
}
