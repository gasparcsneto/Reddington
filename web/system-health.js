const byId = (id) => document.getElementById(id)
const CHECK_LABELS = { ok: 'PASS', warning: 'WARN', failed: 'FAIL', skipped: 'SKIP' }

function secretLeak(value) {
  const encoded = JSON.stringify(value)
  return encoded.includes('sk-') || encoded.includes('Bearer ') || encoded.includes('Authorization:')
}

export function systemHealth({ request, message, getWorkspaceId = () => 'default' }) {
  const dialog = byId('system-health-dialog')
  const pill = byId('system-health-open')
  const status = byId('system-health-status')
  const summary = byId('system-health-summary')
  const checks = byId('system-health-checks')
  const diagnosticsDownload = byId('system-diagnostics-download')
  const envList = byId('system-health-env')
  const sandboxList = byId('system-health-sandboxes')
  const riskSection = byId('security-reports')
  const riskStatus = byId('security-report-status')
  const riskSelect = byId('security-report-select')
  const riskGenerate = byId('security-report-generate')
  let riskReports = []
  let riskWorkspace = ''
  let previousUsage = null

  function renderSecurityReport() {
    const report = riskReports.find(entry => String(entry.id) === riskSelect.value)
    const findings = byId('security-report-findings')
    const coverage = byId('security-report-coverage')
    findings.replaceChildren()
    coverage.hidden = !report
    riskStatus.textContent = report ? `${report.findings.length} findings` : 'No saved reports.'
    if (!report) return
    for (const finding of report.findings) {
      const entry = document.createElement('li')
      entry.className = 'system-health-check'
      entry.dataset.level = finding.severity === 'warning' ? 'warning' : 'skipped'
      const title = document.createElement('strong')
      title.textContent = `${finding.category} · ${finding.severity}`
      const reason = document.createElement('p')
      const location = [finding.workflow_id, finding.revision && `revision ${finding.revision}`,
        finding.node_id, finding.resource_id].filter(Boolean).join(' · ')
      reason.textContent = location ? `${finding.message} (${location})` : finding.message
      const fix = document.createElement('p')
      fix.className = 'system-health-fix'
      fix.textContent = finding.remediation
      entry.append(title, reason, fix)
      findings.append(entry)
    }
    const counts = report.coverage
    byId('security-report-counts').textContent =
      `${counts.workflows_examined} workflows · ${counts.webhooks_examined} webhooks · ${counts.apps_examined} apps`
      + (counts.truncated ? ' · Coverage limited' : '')
      + (counts.unreadable_revisions ? ` · ${counts.unreadable_revisions} unreadable revisions` : '')
      + (counts.findings_omitted ? ` · ${counts.findings_omitted} findings omitted` : '')
    byId('security-report-exclusions').replaceChildren(...report.not_evaluated.map(control => {
      const row = document.createElement('li')
      row.textContent = control
      return row
    }))
  }

  function showSecurityReports(reports) {
    riskReports = reports
    riskSelect.replaceChildren(...reports.map(report => new Option(
      `#${report.id} · ${new Date(report.created_at).toLocaleString()}`, String(report.id))))
    riskSelect.disabled = !reports.length
    renderSecurityReport()
  }

  async function loadSecurityReports() {
    if (!riskSection) return
    const role = document.body.dataset.role
    riskSection.hidden = Boolean(role && role !== 'owner')
    if (riskSection.hidden) return
    const workspace = getWorkspaceId()
    riskWorkspace = workspace
    riskGenerate.disabled = true
    showSecurityReports([])
    try {
      const { reports } = await request(`/api/system/security-reports?workspace_id=${encodeURIComponent(workspace)}`, undefined, 'GET')
      if (workspace !== getWorkspaceId() || workspace !== riskWorkspace) return
      showSecurityReports(reports)
      riskGenerate.disabled = false
    } catch (error) {
      if (workspace === riskWorkspace) riskStatus.textContent = error.message
    }
  }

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
    // Run data has two bounds: an age and a number of runs.
    const runs = Number.isInteger(retention.run_count) ? `newest ${retention.run_count}` : ''
    const runData = Number.isInteger(retention.run_days) ? [`${retention.run_days} d`, runs].filter(Boolean).join(', ') : runs || 'kept'
    return [part('chat', retention.chat_days), part('traces', retention.trace_days), part('audit', retention.audit_days), `run data ${runData}`].join(' · ')
  }

  // How agents' file and shell tools are kept apart on this server.
  function sandboxLine(sandbox) {
    if (!sandbox) return 'unknown'
    const scope = sandbox.scope === 'run' ? 'one per run' : 'shared folder unless a node asks'
    const need = sandbox.require === 'none' ? '' : ` · shell needs ${sandbox.require}`
    return `${scope} · isolation ${sandbox.offered}${need} · network ${sandbox.network ? 'on' : 'off'} · ${sandbox.sessions ?? 0} open`
  }

  function size(bytes) {
    return bytes >= 1048576 ? `${(bytes / 1048576).toFixed(1)} MB` : `${Math.ceil(bytes / 1024)} KB`
  }

  async function renderSandboxes() {
    if (!sandboxList) return
    let listed
    try {
      listed = await request('/api/sandboxes', undefined, 'GET')
    } catch {
      sandboxList.replaceChildren()
      return
    }
    sandboxList.replaceChildren()
    if (!listed.sandboxes.length) {
      const none = document.createElement('li')
      none.textContent = 'None open.'
      sandboxList.append(none)
    }
    for (const sandbox of listed.sandboxes) {
      const item = document.createElement('li')
      const idle = Math.max(0, Math.round((Date.now() - sandbox.last_used_ms) / 60000))
      item.textContent = `${sandbox.session_key} · ${sandbox.level} · ${size(sandbox.bytes)}${sandbox.over_quota ? ' · over its allowance' : ''} · used ${idle} min ago `
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove'
      remove.title = 'Stop what it runs and delete its folder'
      remove.addEventListener('click', async () => {
        try {
          await request(`/api/sandboxes/${encodeURIComponent(sandbox.session_key)}`, undefined, 'DELETE')
          await refresh()
          setStatus(`Removed ${sandbox.session_key}.`)
        } catch (error) {
          setStatus(error.message, true)
        }
      })
      item.append(remove)
      sandboxList.append(item)
    }
  }

  function cpuUsageLine(usage) {
    const previous = previousUsage
    previousUsage = usage
    if (!Number.isFinite(usage?.cpu_total_micros)) return 'Unavailable'
    const cpu = `${(usage.cpu_total_micros / 1000000).toFixed(2)} s total`
    if (!Number.isFinite(previous?.cpu_total_micros)) return cpu
    const elapsed = usage.sampled_monotonic_micros - previous.sampled_monotonic_micros
    const used = usage.cpu_total_micros - previous.cpu_total_micros
    return elapsed > 0 && used >= 0 ? `${cpu} · ${(100 * used / elapsed).toFixed(1)}% of one core` : cpu
  }

  function renderSummary(report) {
    if (!summary) return
    summary.replaceChildren()
    const rows = [
      ['Status', report.issues?.length ? `${report.status}: ${report.issues.join('; ')}` : report.status],
      ['Schema', `schema-${report.schema_version}`],
      ['Studio phase', String(report.studio_phase)],
      ['Node kinds', String(report.node_kind_count ?? report.node_kinds?.length ?? 0)],
      ['Templates', String(report.templates_count ?? 0)],
      ['Providers', `${report.providers?.total ?? 0} · ${report.providers?.callable ?? 0} callable · ${report.providers?.standard ?? 0} standard · ${report.providers?.abliterated ?? 0} abliterated · ${report.providers?.local ?? 0} local · ${report.providers?.cloud ?? 0} cloud`],
      ['Database', report.database?.ok ? `ok · ${report.database.size_bytes} bytes · ${report.database.tables_count} tables` : 'unavailable'],
      ['Workspaces / workflows / runs', `${report.database?.workspaces_count ?? 0} / ${report.database?.workflows_count ?? 0} / ${report.database?.runs_count ?? 0}`],
      ['Triggers / files / cache / tables', `${report.database?.triggers_count ?? 0} / ${report.database?.files_count ?? 0} / ${report.database?.cache_entries_count ?? 0} / ${report.database?.data_tables_count ?? 0}`],
      ['Python', report.runtime?.python_version ?? 'unknown'],
      ['Rust binary', report.runtime?.rust_binary_present ? 'present' : 'missing'],
      ['Scheduler', report.runtime?.scheduler_active ? 'active' : 'off'],
      ['Server CPU', cpuUsageLine(report.process_usage)],
      ['Server RAM', Number.isFinite(report.process_usage?.resident_memory_bytes)
        ? size(report.process_usage.resident_memory_bytes) : 'Unavailable'],
      ['Queue workers', report.queue ? `${report.queue.workers_alive}/${report.queue.workers_configured} alive · ${report.queue.workers_busy} busy · peak ${report.queue.peak_concurrency} in parallel` : 'unknown'],
      ['History retention', retentionLine(report.protection?.retention)],
      ['Agent sandboxes', sandboxLine(report.protection?.sandbox)],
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
      item.dataset.level = check.level ?? (check.ok ? 'ok' : 'failed')
      const heading = document.createElement('strong')
      heading.textContent = `${CHECK_LABELS[item.dataset.level]} · ${check.name === 'database_capacity' ? 'Database free space' : check.name}`
      const body = document.createElement('p')
      body.textContent = `${check.detail} · ${check.duration_ms} ms`
      item.append(heading, body)
      if (check.fix) {
        const fix = document.createElement('p')
        fix.className = 'system-health-fix'
        fix.textContent = `Fix: ${check.fix}`
        item.append(fix)
      }
      checks.append(item)
    }
  }

  async function refresh() {
    const report = await request('/api/system/health', undefined, 'GET')
    if (secretLeak(report)) throw new Error('System health payload leaked secret material.')
    renderPill(report)
    renderSummary(report)
    if (diagnosticsDownload) {
      const role = document.body.dataset.role
      diagnosticsDownload.hidden = Boolean(role && role !== 'owner')
    }
    await renderSandboxes()
    return report
  }

  async function runSelfCheck() {
    setStatus('Running self-check…')
    const report = await request('/api/system/self-check', {})
    if (secretLeak(report)) throw new Error('Self-check payload leaked secret material.')
    renderChecks(report)
    const warnings = (report.checks ?? []).filter(check => check.ok && check.level === 'warning').length
    const passed = warnings ? `Self-check passed with ${warnings} warning${warnings === 1 ? '' : 's'}.` : 'Self-check passed.'
    setStatus(report.ok ? passed : 'Self-check found issues.', !report.ok)
    return report
  }

  async function open() {
    if (!dialog) return
    dialog.showModal()
    loadSecurityReports()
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
  riskSelect?.addEventListener('change', renderSecurityReport)
  riskGenerate?.addEventListener('click', async () => {
    const workspace = riskWorkspace
    if (!workspace || workspace !== getWorkspaceId()) return
    riskGenerate.disabled = true
    riskStatus.textContent = 'Checking saved configuration…'
    try {
      const report = await request(`/api/system/security-reports?workspace_id=${encodeURIComponent(workspace)}`, {}, 'POST')
      if (workspace === riskWorkspace && workspace === getWorkspaceId()) {
        showSecurityReports([report, ...riskReports.filter(entry => entry.id !== report.id)].slice(0, 10))
      }
    } catch (error) {
      if (workspace === riskWorkspace) riskStatus.textContent = error.message
    } finally {
      if (workspace === riskWorkspace) riskGenerate.disabled = false
    }
  })
  diagnosticsDownload?.addEventListener('click', async () => {
    diagnosticsDownload.disabled = true
    try {
      const report = await request('/api/system/diagnostics', undefined, 'GET')
      const blob = new Blob([JSON.stringify(report, null, 2)], { type: 'application/json' })
      const url = URL.createObjectURL(blob)
      const link = document.createElement('a')
      link.href = url
      link.download = 'reddington-diagnostics.json'
      link.click()
      URL.revokeObjectURL(url)
      setStatus('Diagnostics downloaded.')
    } catch (error) {
      setStatus(error.message, true)
    } finally {
      diagnosticsDownload.disabled = false
    }
  })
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
