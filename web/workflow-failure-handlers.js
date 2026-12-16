const byId = id => document.getElementById(id)
const idPattern = /^[A-Za-z0-9_-]{1,64}$/

export function workflowFailureHandlers(apiFetch) {
  const details = byId('failure-handler-panel')
  const settings = byId('failure-handler-settings')
  const workspace = byId('failure-handler-state')
  const status = byId('failure-handler-status')
  const workflow = byId('failure-handler-target')
  const revision = byId('failure-handler-target-revision')
  const review = byId('failure-handler-review')
  const apply = byId('failure-handler-apply')
  const refresh = byId('failure-handler-refresh')
  const revoke = byId('failure-handler-revoke')
  const close = byId('failure-handler-dismiss')
  const audit = byId('failure-handler-audit')
  const more = byId('failure-handler-more')
  const reviewWarning = byId('failure-handler-revoke-warning')
  let view
  let pending

  function render() {
    const available = Boolean(view?.source)
    const loaded = Boolean(view?.loaded)
    const busy = Boolean(pending)
    const version = view?.binding
    const candidate = view?.candidate
    settings.hidden = !available
    workspace.textContent = available
      ? `${view.source.id} · Revision ${view.source.revision}`
      : 'Open a saved pure workflow without subworkflows to manage failure handling.'
    byId('failure-handler-binding').textContent = version
      ? (version.enabled ? `Generation ${version.generation} · ${version.target.id} · Revision ${version.target.revision}`
        : `Generation ${version.generation} · Revoked`)
      : (loaded ? 'No handler bound to this revision.' : '')
    workflow.disabled = !loaded || busy
    revision.disabled = !loaded || busy
    refresh.disabled = busy
    revoke.hidden = !version?.enabled
    revoke.disabled = busy
    byId('failure-handler-prepare').disabled = !loaded || busy
    review.hidden = !candidate
    apply.disabled = busy
    close.disabled = busy
    reviewWarning.hidden = candidate?.command !== 'revoke'
    apply.textContent = candidate?.command === 'revoke' ? 'Revoke handler' : 'Bind handler'
    more.disabled = busy
    more.hidden = !view?.cursor
  }

  function clear() {
    pending?.abort()
    pending = undefined
    workflow.value = ''
    revision.value = ''
    audit.replaceChildren()
    status.textContent = ''
  }

  function publication(document, savedRevision) {
    const pure = document && document.schema_version !== 2 &&
      document.nodes.every(node => !['call', 'mcp_pure'].includes(node.kind))
    const source = pure && savedRevision ? { id: document.id, revision: savedRevision } : null
    if (view && view.source?.id === source?.id && view.source?.revision === source?.revision) return
    clear()
    view = { source, loaded: false, binding: null, candidate: null, cursor: null }
    render()
    if (details.open && !details.hidden && source) load()
  }

  function catalog(entries) {
    const choices = byId('failure-handler-targets')
    choices.replaceChildren(...entries.map(({ id, name }) => {
      const option = document.createElement('option')
      option.value = id
      option.label = name
      return option
    }))
  }

  function attach() {
    details.hidden = false
    render()
  }

  function reset() {
    clear()
    view = undefined
    details.open = false
    details.hidden = true
  }

  function path(source) {
    return `/api/workflows/${encodeURIComponent(source.id)}/revisions/${source.revision}/failure-handler`
  }

  async function read(url, options) {
    const response = await apiFetch(url, options)
    if (!response.ok) {
      const body = await response.json().catch(() => null)
      throw new Error(body?.message ?? `Request failed (${response.status}).`, { cause: response.status })
    }
    return response.json()
  }

  async function task(operation) {
    if (pending || !view?.source || details.hidden) return
    const scope = view
    const request = new AbortController()
    const active = () => view === scope && pending === request && !request.signal.aborted
    const freshSignal = () => AbortSignal.any([request.signal, AbortSignal.timeout(12_000)])
    pending = request
    render()
    try {
      await operation({ scope, base: path(scope.source), active, signal: freshSignal(), freshSignal })
    } catch (error) {
      if (active()) status.textContent = error.message
    } finally {
      if (active()) {
        pending = undefined
        render()
      }
    }
  }

  async function readAudit({ scope, base, active, signal }, append = false) {
    const cursor = append ? scope.cursor : null
    const page = await read(`${base}/events?limit=10${cursor ? `&after=${cursor}` : ''}`, { signal })
    if (!active()) return
    scope.cursor = page.next_after
    if (!append) audit.replaceChildren()
    for (const binding of page.items) {
      const item = document.createElement('li')
      item.textContent = `Generation ${binding.generation} · ${binding.enabled ? 'Bound' : 'Revoked'} · ${binding.target.id} r${binding.target.revision} · ${binding.actor}`
      const time = document.createElement('time')
      time.dateTime = new Date(binding.time_ms).toISOString()
      time.textContent = time.dateTime
      item.append(' · ', time)
      audit.append(item)
    }
  }

  function install(scope, binding) {
    scope.binding = binding
    scope.loaded = true
    scope.candidate = null
    workflow.value = binding?.target.id ?? ''
    revision.value = binding?.target.revision ?? ''
  }

  function load() {
    return task(async args => {
      const { scope, base, active, signal } = args
      scope.candidate = null
      scope.loaded = false
      status.textContent = 'Loading failure handler…'
      render()
      const binding = await read(base, { signal })
      if (!active()) return
      install(scope, binding)
      status.textContent = ''
      await readAudit(args)
    })
  }

  function prepare(command) {
    if (!view?.loaded || pending) return
    let target = view.binding?.target
    if (command === 'bind') {
      const id = workflow.value.trim()
      const raw = revision.value
      const number = Number(raw)
      if (!idPattern.test(id) || id === view.source.id || !/^\d+$/.test(raw) ||
          !Number.isSafeInteger(number) || number < 1) {
        status.textContent = 'Choose a different workflow ID and an explicit positive revision.'
        return
      }
      target = { id, revision: number }
    } else if (!view.binding?.enabled) {
      return
    }
    const expected = view.binding?.generation ?? 0
    return task(async ({ scope, signal, active }) => {
      if (command === 'bind') {
        status.textContent = 'Checking the selected publication…'
        const selected = await read(
          `/api/workflows/${encodeURIComponent(target.id)}?revision=${target.revision}`, { signal },
        )
        if (!active()) return
        const doc = selected.workflow
        if (selected.revision !== target.revision || doc.id !== target.id ||
            doc.schema_version === 2 || doc.nodes.some(node => ['call', 'mcp_pure'].includes(node.kind))) {
          status.textContent = 'Choose a pure publication without subworkflows or protected tools.'
          return
        }
      }
      if (!active()) return
      scope.candidate = { command, target, expected }
      byId('failure-handler-review-scope').textContent =
        `${scope.source.id} r${scope.source.revision} → ${target.id} r${target.revision} · Generation ${expected}`
      status.textContent = ''
    }).then(() => { if (view?.candidate) apply.focus() })
  }

  details.ontoggle = () => {
    if (details.open && !view?.loaded && view?.source) load()
  }
  refresh.onclick = load
  more.onclick = () => task(args => readAudit(args, true))
  byId('failure-handler-prepare').onclick = () => prepare('bind')
  revoke.onclick = () => prepare('revoke')
  close.onclick = () => {
    if (!view || pending) return
    const prior = view.candidate?.command
    view.candidate = null
    render()
    const trigger = prior === 'revoke' ? revoke : byId('failure-handler-prepare')
    trigger.focus()
  }
  for (const control of [workflow, revision]) {
    control.oninput = () => {
      if (!view || !view.candidate || pending) return
      view.candidate = null
      render()
    }
  }
  apply.onclick = () => task(async args => {
    const { scope, base, active, signal } = args
    const candidate = scope.candidate
    if (!candidate) return
    const change = candidate.command === 'bind' ? { command: 'bind', target: candidate.target } : { command: 'revoke' }
    let binding
    try {
      binding = await read(base, {
        signal, method: 'PUT', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ expected_generation: candidate.expected, change }),
      })
    } catch (error) {
      if (!active()) return
      scope.candidate = null
      if (error.cause === 409 || typeof error.cause !== 'number' || error.cause >= 500) {
        scope.loaded = false
        status.textContent = 'Checking the current binding after an unconfirmed response…'
        const reconciliation = args.freshSignal()
        try {
          const current = await read(base, { signal: reconciliation })
          if (!active()) return
          install(scope, current)
          if ((current?.generation ?? 0) === candidate.expected) {
            scope.candidate = candidate
            workflow.value = candidate.target.id
            revision.value = candidate.target.revision
            status.textContent = 'Generation unchanged. Confirm the reviewed request again to retry.'
          } else {
            status.textContent = 'Current binding loaded. Review and confirm any further change.'
          }
          await readAudit({ ...args, signal: reconciliation })
        } catch {
          if (active()) status.textContent = 'Binding could not be confirmed. Refresh its generation before trying again.'
        }
      } else {
        status.textContent = error.message
      }
      return
    }
    if (!active()) return
    install(scope, binding)
    status.textContent = binding.enabled ? 'Failure handler bound.' : 'Failure handler revoked.'
    await readAudit(args)
  })
  return { attach, catalog, publication, reset }
}
