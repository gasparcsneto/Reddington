const byId = (id) => document.getElementById(id)

function classMix(candidates, providers, agents) {
  const classes = new Set()
  for (const candidate of candidates ?? []) {
    if (candidate.routing_classification) classes.add(candidate.routing_classification)
    else if (candidate.agent_id) {
      const profile = agents.profile(candidate.agent_id)
      if (profile?.routing_classification) classes.add(profile.routing_classification)
    } else if (candidate.provider_id) {
      const provider = providers.providers().find(item => item.id === candidate.provider_id)
      if (provider?.classification) classes.add(provider.classification)
    }
  }
  return [...classes]
}

export function modelCompare({ request, providers, agents }) {
  function defaultBinding() {
    const enabledProviders = providers.providers().filter(item => item.enabled && item.kind !== 'acp')
    const enabledAgents = agents.profiles().filter(item => item.enabled)
    return {
      prompt: 'Compare candidate replies for the same prompt.',
      strategy: 'manual_pick',
      output_field: 'reply',
      candidates: [
        {
          id: 'standard',
          agent_id: enabledAgents[0]?.id ?? 'local-writer',
          routing_classification: 'standard',
        },
        {
          id: 'abliterated',
          provider_id: enabledProviders[0]?.id ?? 'llama-local',
          agent_id: enabledAgents[1]?.id ?? 'local-reviewer',
          routing_classification: 'abliterated',
        },
      ],
    }
  }

  function fillInspector(node) {
    const panel = byId('compare-fields')
    if (!panel) return
    panel.hidden = node?.kind !== 'compare'
    if (node?.kind !== 'compare') return
    const binding = node.compare ?? defaultBinding()
    byId('compare-prompt').value = binding.prompt ?? ''
    byId('compare-prompt-path').value = binding.prompt_path ? JSON.stringify(binding.prompt_path) : ''
    byId('compare-strategy').value = binding.strategy ?? 'all'
    byId('compare-output').value = binding.output_field ?? 'reply'
    renderCandidateEditor(binding.candidates ?? [])
  }

  function renderCandidateEditor(candidates) {
    const list = byId('compare-candidate-list')
    list.replaceChildren()
    candidates.forEach((candidate, index) => {
      const row = document.createElement('fieldset')
      row.className = 'compare-candidate-editor'
      row.innerHTML = `
        <legend>Candidate ${index + 1}</legend>
        <label>ID <input data-field="id" maxlength="64" spellcheck="false"></label>
        <label>Provider <select data-field="provider_id"></select></label>
        <label>Agent <select data-field="agent_id"></select></label>
        <label>Model class
          <select data-field="routing_classification">
            <option value="">Resolved default</option>
            <option value="standard">standard</option>
            <option value="abliterated">abliterated</option>
          </select>
        </label>
        <button type="button" data-remove="${index}">Remove candidate</button>
      `
      const providerSelect = row.querySelector('[data-field="provider_id"]')
      providerSelect.id = `compare-provider-${index}`
      providerSelect.add(new Option('None', ''))
      for (const provider of providers.providers().filter(item => item.kind !== 'acp')) {
        providerSelect.add(new Option(`${provider.name} · ${provider.model_id} · ${provider.classification} · ${provider.locality}`, provider.id))
      }
      const badges = document.createElement('div')
      badges.className = 'model-picker-badges'
      badges.dataset.pickerFor = providerSelect.id
      const selected = providers.providers().find(item => item.id === (candidate.provider_id ?? ''))
      if (selected) {
        for (const [text, kind] of [[selected.classification, selected.classification], [selected.locality, selected.locality]]) {
          const span = document.createElement('span')
          span.className = `explorer-badge explorer-badge-${kind}`
          span.textContent = text
          badges.append(span)
        }
      } else {
        badges.hidden = true
      }
      providerSelect.addEventListener('change', () => {
        badges.replaceChildren()
        const provider = providers.providers().find(item => item.id === providerSelect.value)
        badges.hidden = !provider
        if (!provider) return
        for (const [text, kind] of [[provider.classification, provider.classification], [provider.locality, provider.locality]]) {
          const span = document.createElement('span')
          span.className = `explorer-badge explorer-badge-${kind}`
          span.textContent = text
          badges.append(span)
        }
      })
      row.append(badges)
      const agentSelect = row.querySelector('[data-field="agent_id"]')
      agentSelect.add(new Option('None', ''))
      for (const profile of agents.profiles()) {
        agentSelect.add(new Option(profile.name, profile.id))
      }
      row.querySelector('[data-field="id"]').value = candidate.id ?? ''
      providerSelect.value = candidate.provider_id ?? ''
      agentSelect.value = candidate.agent_id ?? ''
      row.querySelector('[data-field="routing_classification"]').value = candidate.routing_classification ?? ''
      list.append(row)
    })
  }

  function readInspector() {
    const candidates = [...byId('compare-candidate-list').querySelectorAll('.compare-candidate-editor')].map((row, index) => {
      const id = row.querySelector('[data-field="id"]').value.trim() || `candidate-${index + 1}`
      const provider = row.querySelector('[data-field="provider_id"]').value
      const agent = row.querySelector('[data-field="agent_id"]').value
      const klass = row.querySelector('[data-field="routing_classification"]').value
      return {
        id,
        ...(provider ? { provider_id: provider } : {}),
        ...(agent ? { agent_id: agent } : {}),
        ...(klass ? { routing_classification: klass } : {}),
      }
    })
    const promptPath = byId('compare-prompt-path').value.trim()
    return {
      prompt: byId('compare-prompt').value,
      ...(promptPath ? { prompt_path: JSON.parse(promptPath) } : {}),
      strategy: byId('compare-strategy').value,
      output_field: byId('compare-output').value.trim() || 'reply',
      candidates,
    }
  }

  function badges(node) {
    const binding = node.compare ?? { candidates: [], strategy: 'all' }
    const mix = classMix(binding.candidates, providers, agents)
    return [
      `${binding.candidates?.length ?? 0} candidates`,
      mix.join('+') || 'unresolved',
      binding.strategy ?? 'all',
    ]
  }

  function card(candidate, { runId, nodeId, planned = false } = {}) {
    const article = document.createElement('article')
    article.className = 'compare-card'
    article.dataset.candidate = candidate.candidate_id ?? candidate.id
    if (candidate.winner) article.dataset.winner = 'true'
    const title = document.createElement('strong')
    title.textContent = candidate.candidate_id ?? candidate.id
    const meta = document.createElement('div')
    meta.className = 'compare-card-meta'
    const latency = document.createElement('span')
    latency.className = 'compare-pill'
    latency.textContent = planned || candidate.status === 'planned'
      ? 'planned'
      : `${candidate.latency_ms > 0 ? candidate.latency_ms : '<1'} ms`
    const klass = document.createElement('span')
    const modelClass = candidate.model_class ?? candidate.routing_classification ?? 'standard'
    klass.className = `compare-pill node-badge-${modelClass}`
    klass.textContent = modelClass
    const status = document.createElement('span')
    status.className = 'compare-pill'
    status.textContent = candidate.status ?? (planned ? 'planned' : 'ok')
    meta.append(latency, klass, status)
    const summary = document.createElement('p')
    summary.textContent = candidate.output_summary
      ?? [candidate.provider_id, candidate.agent_id, candidate.permission_mode, candidate.requires_approval ? 'approval gate' : 'open']
        .filter(Boolean)
        .join(' · ')
    article.append(title, meta, summary)
    if (runId && nodeId && candidate.status !== 'planned') {
      const pick = document.createElement('button')
      pick.type = 'button'
      pick.textContent = candidate.winner ? 'Winner' : 'Pick Winner'
      pick.disabled = Boolean(candidate.winner)
      pick.onclick = async () => {
        await request(`/api/runs/${runId}/comparisons/${encodeURIComponent(nodeId)}/winner`, {
          candidate_id: candidate.candidate_id ?? candidate.id,
        })
        await renderRun({ id: runId })
      }
      article.append(pick)
    }
    return article
  }

  function renderCards(target, candidates, options) {
    const host = typeof target === 'string' ? byId(target) : target
    if (!host) return
    host.replaceChildren()
    host.hidden = !candidates?.length
    for (const candidate of candidates ?? []) host.append(card(candidate, options))
  }

  async function renderRun(run) {
    if (!run?.id) {
      renderCards('compare-cards-inspector', [])
      renderCards('compare-cards-chat', [])
      return
    }
    try {
      const views = await request(`/api/runs/${run.id}/comparisons`, undefined, 'GET')
      const view = views[0]
      const candidates = view?.candidates ?? []
      renderCards('compare-cards-inspector', candidates, { runId: run.id, nodeId: view?.node_id })
      renderCards('compare-cards-chat', candidates, { runId: run.id, nodeId: view?.node_id })
    } catch {
      const step = run.steps?.find(item => item.output?.kind === 'compare' || item.output?.comparisons)
      const candidates = step?.output?.comparisons ?? step?.output?.candidates ?? []
      renderCards('compare-cards-inspector', candidates, { runId: run.id, nodeId: step?.node_id, planned: Boolean(step?.output?.planned) })
      renderCards('compare-cards-chat', candidates, { runId: run.id, nodeId: step?.node_id, planned: Boolean(step?.output?.planned) })
    }
  }

  function renderPlan(plan) {
    const node = plan?.nodes?.find(item => item.kind === 'compare')
    const candidates = (node?.compare_candidates ?? []).map(item => ({
      ...item,
      candidate_id: item.id,
      status: 'planned',
      output_summary: `${item.provider_id ?? item.agent_id ?? 'candidate'} · ${item.permission_mode}${item.requires_approval ? ' · approval gate' : ''}`,
    }))
    renderCards('compare-cards-inspector', candidates, { planned: true })
    renderCards('compare-cards-chat', candidates, { planned: true })
  }

  return {
    defaultBinding,
    fillInspector,
    readInspector,
    badges,
    renderRun,
    renderPlan,
  }
}
