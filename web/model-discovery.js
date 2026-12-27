function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

export function modelDiscovery({ request, scoped = path => path, onImported }) {
  const dialog = document.getElementById('discover-models')
  const form = document.getElementById('discover-models-form')
  const status = document.getElementById('discover-models-status')
  const results = document.getElementById('discover-models-results')
  const openButton = document.getElementById('discover-models-open')
  const state = { endpoints: [], busy: false }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function selectedModels() {
    return [...(results?.querySelectorAll('input[data-discover-model]:checked') ?? [])].map(input => {
      const row = input.closest('[data-model-id]')
      return {
        model_id: row.dataset.modelId,
        runtime: row.dataset.runtime,
        locality: row.dataset.locality,
        classification: row.querySelector('[data-classification]')?.value ?? row.dataset.classification,
        base_url: row.dataset.baseUrl,
      }
    })
  }

  function render() {
    if (!results) return
    results.replaceChildren()
    const models = state.endpoints.flatMap(endpoint => (endpoint.models ?? []).map(model => ({ ...model, endpoint })))
    if (!models.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No models discovered yet. Probe a base URL or scan local runtimes.'
      results.append(empty)
      return
    }
    for (const model of models) {
      const row = document.createElement('label')
      row.className = 'discover-model-row'
      row.dataset.modelId = model.model_id
      row.dataset.runtime = model.runtime
      row.dataset.locality = model.locality
      row.dataset.classification = model.classification
      row.dataset.baseUrl = model.endpoint.base_url
      const checkbox = document.createElement('input')
      checkbox.type = 'checkbox'
      checkbox.dataset.discoverModel = 'true'
      checkbox.checked = !model.already_registered
      checkbox.disabled = Boolean(model.already_registered)
      const title = document.createElement('strong')
      title.textContent = model.model_id
      const meta = document.createElement('span')
      meta.textContent = `${model.runtime} · ${model.endpoint.base_url}${model.already_registered ? ' · already registered' : ''}`
      const klass = document.createElement('select')
      klass.dataset.classification = 'true'
      klass.add(new Option('standard', 'standard'))
      klass.add(new Option('abliterated', 'abliterated'))
      klass.value = model.classification
      klass.disabled = Boolean(model.already_registered)
      const badges = document.createElement('div')
      badges.className = 'model-picker-badges'
      badges.append(badge(model.classification, model.classification), badge(model.locality, model.locality))
      row.append(checkbox, title, klass, meta, badges)
      results.append(row)
    }
  }

  async function probe(event) {
    event?.preventDefault()
    if (state.busy) return
    state.busy = true
    try {
      const base = document.getElementById('discover-base-url')?.value.trim()
      const secret = document.getElementById('discover-api-key-env')?.value.trim()
      const scanLocal = document.getElementById('discover-scan-local')?.checked ?? false
      const payload = { scan_local: scanLocal || !base }
      if (base) payload.base_url = base
      if (secret) payload.api_key_env = secret
      const discovered = await request(scoped('/api/providers/discover'), payload)
      state.endpoints = discovered.endpoints ?? []
      const found = state.endpoints.reduce((count, endpoint) => count + (endpoint.models?.length ?? 0), 0)
      setStatus(`Discovered ${found} model${found === 1 ? '' : 's'} across ${state.endpoints.length} endpoint${state.endpoints.length === 1 ? '' : 's'}.`)
      render()
    } catch (error) {
      setStatus(error.message, true)
    } finally {
      state.busy = false
    }
  }

  async function importSelected() {
    const models = selectedModels()
    if (!models.length) {
      setStatus('Select at least one discovered model to import.', true)
      return
    }
    const secret = document.getElementById('discover-api-key-env')?.value.trim()
    const payload = {
      models,
      base_url: models[0].base_url,
    }
    if (secret) payload.api_key_env = secret
    try {
      const imported = await request(scoped('/api/providers/discover/import'), payload)
      const created = imported.imported?.length ?? 0
      // Why each one was left out: they used to be reported as duplicates whatever the reason.
      const left = imported.skipped ?? []
      const reasons = [...new Set(left.map(item => item.reason))].slice(0, 3).join('; ')
      setStatus(`Imported ${created} provider${created === 1 ? '' : 's'}; skipped ${left.length}${left.length ? ` (${reasons})` : ''}.`)
      await onImported?.()
      await probe()
    } catch (error) {
      setStatus(error.message, true)
    }
  }

  function open() {
    if (!dialog) return
    if (!dialog.open) dialog.showModal()
    document.getElementById('discover-base-url')?.focus()
  }

  function close() {
    if (dialog?.open) dialog.close()
  }

  openButton?.addEventListener('click', open)
  document.getElementById('discover-models-close')?.addEventListener('click', close)
  document.getElementById('discover-models-import')?.addEventListener('click', () => importSelected())
  form?.addEventListener('submit', probe)
  dialog?.addEventListener('click', event => {
    if (event.target === dialog) close()
  })

  return { open, close, probe, render }
}
