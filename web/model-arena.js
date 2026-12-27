function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = String(text ?? '').toUpperCase()
  return span
}

function money(value) {
  return `$${Number(value ?? 0).toFixed(2)}`
}

export function modelArena({
  request,
  scoped = path => path,
  providers,
  message,
  getSelectedNode,
  applyCandidate,
  streams,
}) {
  const panel = document.getElementById('model-arena')
  const status = document.getElementById('model-arena-status')
  const candidateHost = document.getElementById('arena-candidate-list')
  const cards = document.getElementById('arena-result-cards')
  const history = document.getElementById('arena-history-list')
  const state = { run: null, history: [], streaming: null }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function liveProviders() {
    return (providers.providers?.() ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
  }

  function renderCandidates(selectedIds = []) {
    if (!candidateHost) return
    candidateHost.replaceChildren()
    const chosen = new Set(selectedIds)
    const available = liveProviders()
    const preferred = available.filter(item => !item.builtin)
    const defaults = new Set((preferred.length >= 2 ? preferred : available).slice(0, 2).map(item => item.id))
    available.forEach((provider) => {
      const label = document.createElement('label')
      label.className = 'arena-candidate-option'
      const input = document.createElement('input')
      input.type = 'checkbox'
      input.value = provider.id
      input.checked = chosen.size ? chosen.has(provider.id) : defaults.has(provider.id)
      label.append(
        input,
        document.createTextNode(` ${provider.name} · ${provider.model_id} `),
        badge(provider.classification ?? 'standard', provider.classification ?? 'standard'),
        badge(provider.locality ?? 'local', provider.locality ?? 'local'),
      )
      candidateHost.append(label)
    })
    if (!available.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Register 2–4 local or cloud providers before running the Arena.'
      candidateHost.append(empty)
    }
  }

  function selectedCandidates() {
    return [...(candidateHost?.querySelectorAll('input[type="checkbox"]:checked') ?? [])]
      .map(input => {
        const provider = liveProviders().find(item => item.id === input.value)
        return { provider_id: input.value, model_id: provider?.model_id }
      })
  }

  function renderCards(run) {
    if (!cards) return
    cards.replaceChildren()
    if (!run) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Run the Arena to compare 2–4 models side by side.'
      cards.append(empty)
      return
    }
    run.results.forEach((result, index) => {
      const candidate = run.candidates[index] ?? {}
      const card = document.createElement('article')
      card.className = 'arena-result-card'
      card.dataset.winner = String(run.winner_index === index)
      card.dataset.status = result.status
      const title = document.createElement('h3')
      title.textContent = candidate.label ?? `${result.provider_id} · ${result.model_id}`
      const badges = document.createElement('div')
      badges.className = 'arena-card-badges'
      badges.append(
        badge(candidate.model_tier ?? 'standard', candidate.model_tier ?? 'standard'),
        badge(candidate.location ?? 'local', candidate.location ?? 'local'),
      )
      const meta = document.createElement('p')
      meta.className = 'arena-card-meta'
      meta.textContent = `${result.latency_ms} ms · ${result.tokens_in} in / ${result.tokens_out} out · ${money(result.cost_usd)}`
      const output = document.createElement('pre')
      output.textContent = result.status === 'ok' ? (result.output || '—')
        : result.status === 'streaming' || result.status === 'pending' ? result.output
        : (result.error || 'provider request failed')
      const actions = document.createElement('div')
      actions.className = 'chat-actions'
      const vote = document.createElement('button')
      vote.type = 'button'
      vote.textContent = run.winner_index === index ? 'Winner' : 'Pick Winner'
      vote.disabled = result.status !== 'ok'
      vote.onclick = () => voteWinner(index).catch(error => setStatus(error.message, true))
      const apply = document.createElement('button')
      apply.type = 'button'
      apply.className = 'primary'
      apply.textContent = 'Apply to Canvas Node'
      apply.disabled = result.status !== 'ok'
      apply.onclick = () => applyToNode(result, candidate)
      actions.append(vote, apply)
      card.append(title, badges, meta, output, actions)
      cards.append(card)
    })
  }

  function renderHistory() {
    if (!history) return
    history.replaceChildren()
    if (!state.history.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No Arena comparisons yet.'
      history.append(empty)
      return
    }
    for (const run of state.history) {
      const row = document.createElement('div')
      row.className = 'arena-history-row'
      const open = document.createElement('button')
      open.type = 'button'
      open.textContent = `${run.prompt.slice(0, 48)}${run.prompt.length > 48 ? '…' : ''} · ${run.candidates.length} models`
      open.onclick = () => {
        state.run = run
        renderCards(run)
        setStatus(`Loaded Arena run ${run.id}.`)
      }
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Delete'
      remove.onclick = () => removeRun(run.id).catch(error => setStatus(error.message, true))
      row.append(open, remove)
      history.append(row)
    }
  }

  async function refreshHistory() {
    state.history = await request(scoped('/api/arena/runs?limit=20'), undefined, 'GET')
    renderHistory()
  }

  async function runArena() {
    const prompt = document.getElementById('arena-prompt')?.value.trim()
    const systemPrompt = document.getElementById('arena-system-prompt')?.value.trim()
    const candidates = selectedCandidates()
    if (!prompt) throw new Error('Enter a prompt for the Arena.')
    if (candidates.length < 2 || candidates.length > 4) {
      throw new Error('Pick 2 to 4 providers for the Arena.')
    }
    setStatus('Running Arena comparison…')
    const payload = { prompt, system_prompt: systemPrompt || undefined, candidates }
    if (!streams) {
      const run = await request(scoped('/api/arena/run'), payload)
      return finishRun(run, false)
    }
    const turn = streams.session()
    state.streaming = turn
    syncRunButton()
    let draft = null
    let finished = null
    let failure = null
    const livePre = index => cards?.children[index]?.querySelector('pre')
    try {
      await streams.events(scoped('/api/arena/run/stream'), {
        payload,
        signal: turn.signal,
        onEvent(name, data) {
          if (name === 'start') {
            turn.started(data.stream_id)
            draft = {
              candidates: data.candidates,
              winner_index: null,
              results: data.candidates.map((candidate, index) => ({
                candidate_index: index, provider_id: candidate.provider_id, model_id: candidate.model_id,
                output: '', status: 'pending', latency_ms: 0, tokens_in: 0, tokens_out: 0, cost_usd: 0,
              })),
            }
            renderCards(draft)
          }
          if (!draft) return
          if (name === 'candidate_start') {
            draft.results[data.candidate_index].status = 'streaming'
            if (cards?.children[data.candidate_index]) cards.children[data.candidate_index].dataset.status = 'streaming'
          }
          if (name === 'token') {
            draft.results[data.candidate_index].output += data.delta
            const pre = livePre(data.candidate_index)
            if (pre) {
              pre.textContent = draft.results[data.candidate_index].output
              pre.scrollTop = pre.scrollHeight
            }
          }
          if (name === 'candidate_done') {
            draft.results[data.candidate_index] = data.result
            renderCards(draft)
          }
          if (name === 'done') finished = data
          if (name === 'error') failure = new Error(data.message)
        },
      })
    } catch (error) {
      if (!turn.stopped) failure = error
    } finally {
      state.streaming = null
      syncRunButton()
    }
    if (failure) throw failure
    if (!finished) {
      await refreshHistory()
      setStatus('Arena run stopped.')
      return null
    }
    return finishRun(finished.run, finished.cancelled)
  }

  function syncRunButton() {
    const button = document.getElementById('arena-run')
    if (!button) return
    button.textContent = state.streaming ? 'Stop' : 'Run Arena'
    button.dataset.streaming = String(Boolean(state.streaming))
  }

  async function finishRun(run, cancelled) {
    state.run = run
    renderCards(run)
    await refreshHistory()
    setStatus(cancelled ? 'Arena run stopped.' : `Arena compared ${run.results.length} models.`)
    return run
  }

  async function voteWinner(index) {
    if (state.streaming) throw new Error('Wait for this comparison to finish, or stop it, before picking a winner.')
    if (!state.run) throw new Error('Run the Arena before picking a winner.')
    const notes = document.getElementById('arena-notes')?.value.trim()
    state.run = await request(scoped(`/api/arena/runs/${state.run.id}/vote`), {
      winner_index: index,
      notes: notes || undefined,
    })
    renderCards(state.run)
    await refreshHistory()
    setStatus(`Winner recorded: candidate ${index + 1}.`)
  }

  function applyToNode(result, candidate) {
    const selected = getSelectedNode?.()
    const allowed = new Set(['llm', 'agent', 'router', 'crew'])
    if (!selected || !allowed.has(selected.kind)) {
      message('Select an llm, agent, router, or crew node on the Canvas, then Apply to Canvas Node.', true)
      return
    }
    const applied = applyCandidate?.({
      provider_id: result.provider_id,
      model_id: result.model_id ?? candidate.model_id,
    })
    if (applied) setStatus(`Applied ${result.provider_id} to ${selected.id}. Undo restores the previous binding.`)
  }

  async function removeRun(id) {
    await request(scoped(`/api/arena/runs/${id}`), undefined, 'DELETE')
    if (state.run?.id === id) {
      state.run = null
      renderCards(null)
    }
    await refreshHistory()
    setStatus('Arena run deleted.')
  }

  async function open() {
    if (panel) panel.hidden = false
    renderCandidates(state.run?.candidates?.map(item => item.provider_id) ?? [])
    renderCards(state.run)
    await refreshHistory()
  }

  function close() {
    if (panel) panel.hidden = true
  }

  document.getElementById('model-arena-open')?.addEventListener('click', () => open().catch(error => setStatus(error.message, true)))
  document.getElementById('model-arena-close')?.addEventListener('click', close)
  document.getElementById('arena-run')?.addEventListener('click', () => {
    if (state.streaming) {
      state.streaming.stop()
      return
    }
    runArena().catch(error => setStatus(error.message, true))
  })
  document.getElementById('arena-refresh')?.addEventListener('click', () => refreshHistory().catch(error => setStatus(error.message, true)))

  return { open, close, refresh: refreshHistory, renderCandidates }
}
