function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function optionLabel(provider) {
  return `${provider.name} · ${provider.model_id} · ${provider.classification} · ${provider.locality}`
}

export function modelPicker(providers) {
  function liveProviders() {
    return (providers.providers?.() ?? providers ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
  }

  function fillSelect(select, placeholder) {
    if (!select) return
    const current = select.value
    select.replaceChildren()
    select.add(new Option(placeholder, ''))
    for (const provider of liveProviders()) {
      select.add(new Option(optionLabel(provider), provider.id))
    }
    if ([...select.options].some(option => option.value === current)) select.value = current
    renderBadges(select)
  }

  function renderBadges(select) {
    if (!select) return
    const host = select.parentElement?.querySelector(`[data-picker-for="${select.id}"]`)
      ?? select.parentElement?.querySelector('.model-picker-badges')
    if (!host) return
    host.replaceChildren()
    const provider = liveProviders().find(item => item.id === select.value)
    if (!provider) {
      host.hidden = true
      return
    }
    host.hidden = false
    host.append(
      badge(provider.classification ?? 'standard', provider.classification ?? 'standard'),
      badge(provider.locality ?? 'local', provider.locality ?? 'local'),
    )
  }

  function attach(select, placeholder) {
    if (!select) return
    let host = select.parentElement?.querySelector('.model-picker-badges')
    if (!host) {
      host = document.createElement('div')
      host.className = 'model-picker-badges'
      host.dataset.pickerFor = select.id
      host.setAttribute('aria-label', `${select.id} model badges`)
      select.insertAdjacentElement('afterend', host)
    }
    fillSelect(select, placeholder)
    select.addEventListener('change', () => renderBadges(select))
  }

  function fillModelList(input) {
    if (!input) return
    let list = document.getElementById('registered-model-ids')
    if (!list) {
      list = document.createElement('datalist')
      list.id = 'registered-model-ids'
      document.body.append(list)
    }
    list.replaceChildren()
    const seen = new Set()
    for (const provider of liveProviders()) {
      if (!provider.model_id || seen.has(provider.model_id)) continue
      seen.add(provider.model_id)
      const option = document.createElement('option')
      option.value = provider.model_id
      option.label = optionLabel(provider)
      list.append(option)
    }
    input.setAttribute('list', 'registered-model-ids')
  }

  function refresh() {
    fillSelect(document.getElementById('llm-provider'), 'Select a provider')
    fillSelect(document.getElementById('agent-node-provider'), 'Profile default')
    fillSelect(document.getElementById('agent-node-fallback'), 'None')
    fillModelList(document.getElementById('llm-model'))
    for (const select of document.querySelectorAll('#compare-candidate-list [data-field="provider_id"]')) {
      fillSelect(select, 'None')
    }
  }

  attach(document.getElementById('llm-provider'), 'Select a provider')
  attach(document.getElementById('agent-node-provider'), 'Profile default')
  attach(document.getElementById('agent-node-fallback'), 'None')
  fillModelList(document.getElementById('llm-model'))

  return { refresh, fillSelect, renderBadges, attach }
}
