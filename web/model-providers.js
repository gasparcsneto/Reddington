const root = '/api/model-providers'
const byId = id => document.getElementById(`provider-${id}`)
const kinds = {
  llama_local: 'Local llama.cpp',
  openai_compatible: 'OpenAI-compatible',
  acp: 'ACP harness',
}

function label(provider) {
  const tags = [
    provider.classification === 'abliterated' ? 'Abliterated' : 'Standard',
    provider.locality === 'cloud' ? 'Cloud' : 'Local',
    provider.enabled ? 'Enabled' : 'Disabled',
  ]
  if (provider.secret_required) {
    tags.push(provider.secret_configured ? 'Secret ready' : 'Secret missing')
  }
  return `${provider.name} · ${provider.model_id} · ${tags.join(' · ')}`
}

export function modelProviders(request) {
  const panel = document.getElementById('model-providers')
  const state = { providers: [], selected: null, busy: false }

  function status(text, error = false) {
    const node = byId('status')
    node.textContent = text
    node.dataset.error = String(error)
  }

  function selected() {
    return state.providers.find(provider => provider.id === state.selected) ?? null
  }

  function fillForm(provider) {
    byId('id').value = provider?.id ?? ''
    byId('id').disabled = Boolean(provider)
    byId('name').value = provider?.name ?? ''
    byId('kind').value = provider?.kind ?? 'openai_compatible'
    byId('classification').value = provider?.classification ?? 'standard'
    byId('locality').value = provider?.locality ?? 'local'
    byId('model').value = provider?.model_id ?? ''
    byId('url').value = provider?.base_url ?? ''
    byId('context').value = provider?.context_window ?? ''
    byId('secret').value = provider?.api_key_env ?? ''
    byId('input-cost').value = provider?.input_cost_per_1m ?? 0
    byId('output-cost').value = provider?.output_cost_per_1m ?? 0
    byId('enabled').checked = provider?.enabled ?? true
    byId('harness').value = provider?.harness ?? ''
    byId('save').textContent = provider ? 'Update provider' : 'Register provider'
    byId('remove').hidden = !provider || provider.builtin
    byId('check').hidden = !provider
    byId('cancel').hidden = !provider && !byId('form').dataset.open
  }

  function render() {
    const list = byId('list')
    list.replaceChildren()
    for (const provider of state.providers) {
      const item = document.createElement('li')
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = label(provider)
      button.setAttribute('aria-current', String(provider.id === state.selected))
      button.onclick = () => {
        state.selected = provider.id
        fillForm(provider)
        byId('form').hidden = false
        byId('form').dataset.open = 'true'
        render()
      }
      item.append(button)
      list.append(item)
    }
    const inspector = document.getElementById('llm-provider')
    if (inspector) {
      const current = inspector.value
      inspector.replaceChildren()
      inspector.add(new Option('Select a provider', ''))
      for (const provider of state.providers.filter(item => item.enabled && item.kind !== 'acp')) {
        inspector.add(new Option(label(provider), provider.id))
      }
      if ([...inspector.options].some(option => option.value === current)) inspector.value = current
    }
    const modelList = document.getElementById('registered-model-ids')
    if (modelList) {
      modelList.replaceChildren()
      for (const provider of state.providers.filter(item => item.enabled && item.kind !== 'acp')) {
        const option = document.createElement('option')
        option.value = provider.model_id
        option.label = label(provider)
        modelList.append(option)
      }
    }
  }

  async function refresh() {
    state.providers = await request(root, undefined, 'GET')
    if (state.selected && !state.providers.some(provider => provider.id === state.selected)) {
      state.selected = null
    }
    render()
    status(`${state.providers.length} registered provider${state.providers.length === 1 ? '' : 's'}.`)
  }

  function draft() {
    const context = byId('context').value.trim()
    const body = {
      name: byId('name').value.trim(),
      kind: byId('kind').value,
      classification: byId('classification').value,
      locality: byId('locality').value,
      model_id: byId('model').value.trim(),
      enabled: byId('enabled').checked,
    }
    const url = byId('url').value.trim()
    const secret = byId('secret').value.trim()
    const harness = byId('harness').value.trim()
    if (url) body.base_url = url
    if (context) body.context_window = Number(context)
    if (secret) body.api_key_env = secret
    if (harness) body.harness = harness
    body.input_cost_per_1m = Number(byId('input-cost').value || 0)
    body.output_cost_per_1m = Number(byId('output-cost').value || 0)
    return body
  }

  async function save(event) {
    event.preventDefault()
    if (state.busy) return
    state.busy = true
    try {
      const current = selected()
      if (current) {
        await request(`${root}/${encodeURIComponent(current.id)}`, {
          expected_revision: current.revision,
          ...draft(),
        }, 'PUT')
        status(`Updated ${current.id}.`)
      } else {
        const id = byId('id').value.trim()
        await request(root, { id, ...draft() })
        state.selected = id
        status(`Registered ${id}.`)
      }
      await refresh()
      fillForm(selected())
    } catch (error) {
      status(error.message, true)
    } finally {
      state.busy = false
    }
  }

  byId('refresh').onclick = () => refresh().catch(error => status(error.message, true))
  byId('new').onclick = () => {
    state.selected = null
    fillForm(null)
    byId('form').hidden = false
    byId('form').dataset.open = 'true'
    byId('id').focus()
    render()
  }
  byId('cancel').onclick = () => {
    byId('form').hidden = true
    byId('form').dataset.open = ''
    fillForm(null)
  }
  byId('form').onsubmit = save
  byId('check').onclick = async () => {
    const current = selected()
    if (!current) return
    try {
      const result = await request(`${root}/${encodeURIComponent(current.id)}/check`, {})
      status(result.ok ? `${current.id} configuration looks complete.` : result.issues.join(' '))
    } catch (error) {
      status(error.message, true)
    }
  }
  byId('remove').onclick = async () => {
    const current = selected()
    if (!current || current.builtin) return
    try {
      await request(`${root}/${encodeURIComponent(current.id)}`, undefined, 'DELETE')
      state.selected = null
      byId('form').hidden = true
      await refresh()
      status(`Removed ${current.id}.`)
    } catch (error) {
      status(error.message, true)
    }
  }

  return {
    providers: () => state.providers,
    async attach() {
      panel.hidden = false
      fillForm(null)
      byId('form').hidden = true
      await refresh()
    },
    reset() {
      panel.hidden = true
      state.providers = []
      state.selected = null
    },
    label,
    kinds,
  }
}
