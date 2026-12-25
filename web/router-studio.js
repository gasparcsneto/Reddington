const byId = (id) => document.getElementById(id)

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function strategyBadge(strategy) {
  if (strategy === 'content_route') return 'CONTENT ROUTE'
  if (strategy === 'local_first') return 'LOCAL→CLOUD'
  return 'FALLBACK'
}

function defaultChain(providers) {
  const enabled = (providers?.providers?.() ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
  const standard = enabled.find(item => item.classification === 'standard' && !item.builtin)
    ?? enabled.find(item => item.classification === 'standard')
    ?? { id: 'llama-local' }
  const abliterated = enabled.find(item => item.classification === 'abliterated') ?? standard
  return [standard.id, abliterated.id].filter((id, index, list) => list.indexOf(id) === index)
}

export function routerStudio({ providers, picker }) {
  const state = { chain: [], rules: [] }

  function defaultBinding() {
    const chain = defaultChain(providers)
    return {
      strategy: 'fallback_chain',
      fallback_on_refusal: true,
      provider_chain: chain,
      default_provider_id: chain[0],
      prompt: '{{input.prompt}}',
      rules: [
        { match_type: 'contains', pattern: 'creative', provider_id: chain[chain.length - 1], label: 'abliterated' },
      ],
    }
  }

  function badges(node) {
    const binding = node.router ?? defaultBinding()
    const chips = (binding.provider_chain ?? []).join(' → ')
    return [strategyBadge(binding.strategy), chips || 'router']
  }

  function fillProviderSelect(select, value) {
    picker?.fillSelect?.(select, 'Select provider')
    if (value) select.value = value
    picker?.renderBadges?.(select)
  }

  function renderChain() {
    const host = byId('router-chain-list')
    if (!host) return
    host.replaceChildren()
    state.chain.forEach((providerId, index) => {
      const card = document.createElement('article')
      card.className = 'router-chain-card'
      const heading = document.createElement('strong')
      heading.textContent = `${index + 1}. ${providerId}`
      const label = document.createElement('label')
      label.textContent = 'Provider'
      const select = document.createElement('select')
      select.id = `router-chain-provider-${index}`
      select.dataset.chainIndex = String(index)
      fillProviderSelect(select, providerId)
      const badgesHost = document.createElement('div')
      badgesHost.className = 'model-picker-badges'
      badgesHost.dataset.pickerFor = select.id
      label.append(select, badgesHost)
      const actions = document.createElement('div')
      actions.className = 'router-card-actions'
      const up = document.createElement('button')
      up.type = 'button'
      up.textContent = 'Move up'
      up.disabled = index === 0
      up.onclick = () => moveChain(index, -1)
      const down = document.createElement('button')
      down.type = 'button'
      down.textContent = 'Move down'
      down.disabled = index === state.chain.length - 1
      down.onclick = () => moveChain(index, 1)
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove'
      remove.disabled = state.chain.length <= 1
      remove.onclick = () => {
        state.chain.splice(index, 1)
        renderChain()
        notifyChainChange()
      }
      actions.append(up, down, remove)
      card.append(heading, label, actions)
      host.append(card)
      picker?.renderBadges?.(select)
    })
  }

  function renderRules() {
    const host = byId('router-rule-list')
    if (!host) return
    host.replaceChildren()
    state.rules.forEach((rule, index) => {
      const card = document.createElement('article')
      card.className = 'router-rule-card'
      const heading = document.createElement('strong')
      heading.textContent = `Rule ${index + 1}`
      const typeWrap = document.createElement('label')
      typeWrap.textContent = 'Match type'
      const type = document.createElement('select')
      type.dataset.ruleIndex = String(index)
      type.dataset.ruleField = 'match_type'
      type.add(new Option('contains', 'contains'))
      type.add(new Option('regex', 'regex'))
      type.value = rule.match_type ?? 'contains'
      typeWrap.append(type)
      const patternWrap = document.createElement('label')
      patternWrap.textContent = 'Pattern'
      const pattern = document.createElement('input')
      pattern.value = rule.pattern ?? ''
      pattern.maxLength = 256
      pattern.dataset.ruleIndex = String(index)
      pattern.dataset.ruleField = 'pattern'
      patternWrap.append(pattern)
      const providerWrap = document.createElement('label')
      providerWrap.textContent = 'Provider'
      const select = document.createElement('select')
      select.id = `router-rule-provider-${index}`
      select.dataset.ruleIndex = String(index)
      select.dataset.ruleField = 'provider_id'
      fillProviderSelect(select, rule.provider_id)
      const badgesHost = document.createElement('div')
      badgesHost.className = 'model-picker-badges'
      badgesHost.dataset.pickerFor = select.id
      providerWrap.append(select, badgesHost)
      const labelWrap = document.createElement('label')
      labelWrap.textContent = 'Label'
      const label = document.createElement('input')
      label.value = rule.label ?? ''
      label.maxLength = 80
      label.dataset.ruleIndex = String(index)
      label.dataset.ruleField = 'label'
      labelWrap.append(label)
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove rule'
      remove.onclick = () => {
        state.rules.splice(index, 1)
        renderRules()
        notifyRuleChange()
      }
      card.append(heading, typeWrap, patternWrap, providerWrap, labelWrap, remove)
      host.append(card)
      picker?.renderBadges?.(select)
    })
  }

  function syncChainFromDom() {
    const host = byId('router-chain-list')
    if (!host) return
    state.chain = [...host.querySelectorAll('select[data-chain-index]')].map(select => select.value).filter(Boolean)
  }

  function syncRulesFromDom() {
    const host = byId('router-rule-list')
    if (!host) return
    const next = state.rules.map(rule => ({ ...rule }))
    for (const field of host.querySelectorAll('[data-rule-field]')) {
      const index = Number(field.dataset.ruleIndex)
      if (!next[index]) continue
      next[index][field.dataset.ruleField] = field.value
    }
    state.rules = next
  }

  function notifyChainChange() {
    byId('router-chain-list')?.dispatchEvent(new Event('change', { bubbles: true }))
  }

  function notifyRuleChange() {
    byId('router-rule-list')?.dispatchEvent(new Event('change', { bubbles: true }))
  }

  function unusedProviderId() {
    const enabled = (providers?.providers?.() ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
    const unused = enabled.find(item => !state.chain.includes(item.id))
    return unused?.id ?? enabled[0]?.id ?? 'llama-local'
  }

  function moveChain(index, delta) {
    const target = index + delta
    if (target < 0 || target >= state.chain.length) return
    const [item] = state.chain.splice(index, 1)
    state.chain.splice(target, 0, item)
    renderChain()
    notifyChainChange()
  }

  function syncStrategyFields() {
    const strategy = byId('router-strategy')?.value ?? 'fallback_chain'
    const rules = byId('router-rules-panel')
    if (rules) rules.hidden = strategy !== 'content_route'
    const refusal = byId('router-refusal-control')
    if (refusal) refusal.hidden = strategy === 'content_route'
  }

  function fillInspector(node) {
    const panel = byId('router-fields')
    if (!panel) return
    panel.hidden = node?.kind !== 'router'
    if (node?.kind !== 'router') return
    const binding = node.router ?? defaultBinding()
    byId('router-strategy').value = binding.strategy ?? 'fallback_chain'
    byId('router-fallback-refusal').checked = binding.fallback_on_refusal !== false
    byId('router-prompt').value = binding.prompt ?? '{{input.prompt}}'
    byId('router-default-provider').value = binding.default_provider_id ?? binding.provider_chain?.[0] ?? ''
    fillProviderSelect(byId('router-default-provider'), binding.default_provider_id ?? binding.provider_chain?.[0])
    state.chain = [...(binding.provider_chain ?? defaultBinding().provider_chain)]
    state.rules = (binding.rules ?? []).map(rule => ({ ...rule }))
    syncStrategyFields()
    renderChain()
    renderRules()
  }

  function readInspector() {
    syncChainFromDom()
    syncRulesFromDom()
    const chain = state.chain.length ? state.chain : defaultBinding().provider_chain
    return {
      strategy: byId('router-strategy')?.value ?? 'fallback_chain',
      fallback_on_refusal: Boolean(byId('router-fallback-refusal')?.checked),
      provider_chain: chain,
      default_provider_id: byId('router-default-provider')?.value || chain[0],
      prompt: byId('router-prompt')?.value.trim() || '{{input.prompt}}',
      rules: state.rules
        .filter(rule => rule.pattern && rule.provider_id)
        .map(rule => ({
          match_type: rule.match_type === 'regex' ? 'regex' : 'contains',
          pattern: rule.pattern,
          provider_id: rule.provider_id,
          label: rule.label ?? '',
        })),
    }
  }

  function attemptsFrom(run) {
    const steps = run?.steps ?? []
    for (const step of [...steps].reverse()) {
      if (step.output?.kind === 'router' || Array.isArray(step.output?.attempts)) return step.output
    }
    if (run?.output?.kind === 'router' || Array.isArray(run?.output?.attempts)) return run.output
    return null
  }

  function renderAttempts(host, output) {
    if (!host) return
    host.replaceChildren()
    const attempts = Array.isArray(output?.attempts) ? output.attempts : []
    host.hidden = attempts.length === 0
    if (!attempts.length) return
    const title = document.createElement('h3')
    title.textContent = 'Router attempts'
    const meta = document.createElement('p')
    meta.className = 'router-attempts-meta'
    meta.textContent = `${strategyBadge(output.strategy)} · routed to ${output.routed_to ?? 'unknown'}`
    host.append(title, meta)
    for (const attempt of attempts) {
      const card = document.createElement('article')
      card.className = 'router-attempt'
      card.dataset.status = attempt.status ?? 'ok'
      const head = document.createElement('strong')
      head.textContent = `${attempt.provider_id} · ${attempt.model_class ?? 'model'}`
      const detail = document.createElement('span')
      detail.textContent = `${attempt.status} · ${attempt.duration_ms ?? 0} ms${attempt.fallback_reason ? ` · ${attempt.fallback_reason}` : ''}`
      card.append(head, detail)
      if (attempt.model_class) card.append(badge(attempt.model_class, attempt.model_class))
      host.append(card)
    }
    if (output.output) {
      const finale = document.createElement('pre')
      finale.textContent = output.output
      host.append(finale)
    }
  }

  function renderRun(run) {
    const output = attemptsFrom(run)
    renderAttempts(byId('router-attempts-inspector'), output)
    renderAttempts(byId('router-attempts-chat'), output)
    renderAttempts(byId('router-attempts-output'), output)
  }

  function renderReplay(step) {
    const host = byId('router-attempts-replay')
    if (!host) return
    if (step?.node_kind === 'router' || step?.attempts) {
      renderAttempts(host, {
        strategy: step.strategy,
        routed_to: step.routed_to,
        attempts: step.attempts,
        output: step.output_preview?.output ?? step.output_preview,
      })
    } else {
      host.hidden = true
      host.replaceChildren()
    }
  }

  byId('router-strategy')?.addEventListener('change', syncStrategyFields)
  byId('router-add-provider')?.addEventListener('click', () => {
    state.chain.push(unusedProviderId())
    renderChain()
    notifyChainChange()
  })
  byId('router-add-rule')?.addEventListener('click', () => {
    const chain = state.chain.length ? state.chain : defaultChain(providers)
    state.rules.push({
      match_type: 'contains',
      pattern: 'creative',
      provider_id: chain[chain.length - 1],
      label: 'match',
    })
    renderRules()
    notifyRuleChange()
  })

  return {
    defaultBinding,
    badges,
    fillInspector,
    readInspector,
    renderRun,
    renderReplay,
    strategyBadge,
  }
}
