function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind || 'skill'}`
  span.textContent = text
  return span
}

export function workflowGenerate({
  request,
  scoped = path => path,
  message,
  getWorkflow,
  applyWorkflow,
  providers,
  getWorkspaceId = () => 'default',
}) {
  const dialog = document.getElementById('generate-workflow')
  const form = document.getElementById('generate-workflow-form')
  const prompt = document.getElementById('generate-prompt')
  const provider = document.getElementById('generate-provider')
  const mode = document.getElementById('generate-mode')
  const status = document.getElementById('generate-status')
  const summary = document.getElementById('generate-summary')
  const badges = document.getElementById('generate-preview-badges')
  const apply = document.getElementById('generate-apply')
  const state = { result: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function fillProviders() {
    if (!provider) return
    const current = provider.value
    provider.replaceChildren()
    const offline = document.createElement('option')
    offline.value = ''
    offline.textContent = 'Offline planner (PT/EN)'
    provider.append(offline)
    for (const item of providers?.providers?.() ?? []) {
      if (!item.enabled) continue
      const option = document.createElement('option')
      option.value = item.id
      option.textContent = `${item.name ?? item.id} · ${item.classification ?? 'standard'} · ${item.locality ?? 'local'}`
      provider.append(option)
    }
    if ([...provider.options].some(option => option.value === current)) provider.value = current
  }

  function renderPreview(result) {
    state.result = result
    if (summary) {
      summary.textContent = result?.summary || 'Generate a graph to preview nodes.'
    }
    if (badges) {
      badges.replaceChildren()
      for (const node of result?.node_summary ?? result?.workflow?.nodes ?? []) {
        badges.append(badge(`${node.id} · ${node.kind}`, node.kind === 'compare' ? 'abliterated' : 'skill'))
      }
      if (result?.source) badges.append(badge(result.source, result.source === 'provider' ? 'cloud' : 'local'))
    }
    if (apply) apply.disabled = !result?.workflow
  }

  async function generate(description) {
    const text = (description ?? prompt?.value ?? '').trim()
    if (!text) throw new Error('Describe the workflow to generate.')
    if (prompt && description) prompt.value = description
    setStatus('Generating schema-18 graph…')
    const payload = {
      workspace_id: getWorkspaceId() || 'default',
      prompt: text,
      mode: mode?.value || 'replace',
      current_graph: getWorkflow?.() ?? undefined,
    }
    if (provider?.value) payload.provider_id = provider.value
    const result = await request('/api/workflows/generate', payload)
    renderPreview(result)
    setStatus(`Generated ${result.workflow?.nodes?.length ?? 0} nodes via ${result.source}.`)
    return result
  }

  function applyToCanvas() {
    if (!state.result?.workflow) throw new Error('Generate a workflow before applying it.')
    applyWorkflow?.(state.result.workflow)
    dialog?.close()
    message?.(`Applied generated workflow (${state.result.source}).`)
  }

  async function open(description) {
    fillProviders()
    if (description && prompt) prompt.value = description
    renderPreview(state.result)
    dialog?.showModal()
    prompt?.focus()
    if (description) {
      try {
        await generate(description)
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }

  form?.addEventListener('submit', async event => {
    event.preventDefault()
    try {
      await generate()
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  apply?.addEventListener('click', () => {
    try {
      applyToCanvas()
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  document.getElementById('generate-close')?.addEventListener('click', () => dialog?.close())
  document.getElementById('generate-open')?.addEventListener('click', () => open())
  document.getElementById('chat-open-generate')?.addEventListener('click', () => open())

  return { open, generate, applyToCanvas, result: () => state.result }
}
