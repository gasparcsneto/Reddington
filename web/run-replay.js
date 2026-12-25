function preview(value) {
  if (value == null) return '—'
  if (typeof value === 'string') return value
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

function containsSecret(value) {
  const encoded = JSON.stringify(value ?? '')
  return encoded.includes('sk-') || encoded.includes('Bearer ') || /api_key=/i.test(encoded) || /authorization:/i.test(encoded)
}

export function runReplay({
  request,
  getDoc,
  getRun,
  selectNode,
  pinOutput,
  draw,
  message,
  onOpen,
  onStep,
}) {
  const bar = document.getElementById('replay-bar')
  const slider = document.getElementById('replay-slider')
  const label = document.getElementById('replay-step-label')
  const snapshot = document.getElementById('replay-snapshot')
  const play = document.getElementById('replay-play')
  const state = { timeline: null, index: 0, timer: null, open: false }

  function stopPlay() {
    if (state.timer) {
      clearInterval(state.timer)
      state.timer = null
    }
    if (play) play.textContent = '▶ Play'
  }

  function currentStep() {
    return state.timeline?.steps?.[state.index] ?? null
  }

  function paint() {
    const graph = document.getElementById('nodes')
    if (!graph) return
    const steps = state.timeline?.steps ?? []
    const active = currentStep()?.node_id
    const completed = new Set(steps.slice(0, state.index).map(step => step.node_id))
    for (const element of graph.querySelectorAll('.graph-node')) {
      element.classList.remove('replay-active', 'replay-done', 'replay-upcoming')
      if (!state.open) continue
      const id = element.dataset.node
      if (id === active) element.classList.add('replay-active')
      else if (completed.has(id)) element.classList.add('replay-done')
      else element.classList.add('replay-upcoming')
    }
  }

  function render() {
    if (!bar) return
    bar.hidden = !state.open
    const steps = state.timeline?.steps ?? []
    const step = currentStep()
    if (slider) {
      slider.min = '0'
      slider.max = String(Math.max(steps.length - 1, 0))
      slider.value = String(state.index)
      slider.disabled = steps.length === 0
    }
    if (label) {
      label.textContent = steps.length ? `Step ${state.index + 1} / ${steps.length}` : 'Step 0 / 0'
    }
    if (snapshot) {
      snapshot.replaceChildren()
      if (!step) {
        snapshot.textContent = 'No replay steps yet.'
      } else {
        const title = document.createElement('strong')
        title.textContent = `${step.node_id} · ${step.node_kind} · ${step.status}`
        const meta = document.createElement('span')
        meta.textContent = `${step.duration_ms} ms · retries ${step.retries}${step.pinned ? ' · PIN' : ''}`
        const io = document.createElement('pre')
        io.textContent = `in ${preview(step.input_preview)} · out ${preview(step.output_preview)}${step.error ? ` · ${step.error}` : ''}`
        snapshot.append(title, meta, io)
      }
    }
    onStep?.(step)
    paint()
    if (step) selectNode?.(step.node_id)
  }

  function go(index) {
    const steps = state.timeline?.steps ?? []
    if (!steps.length) return
    state.index = Math.max(0, Math.min(index, steps.length - 1))
    render()
  }

  async function open(runId) {
    const id = runId ?? getRun?.()?.id
    if (!id) throw new Error('Run a workflow before opening replay.')
    state.timeline = await request(`/api/runs/${id}/timeline`, undefined, 'GET')
    state.index = 0
    state.open = true
    onOpen?.()
    stopPlay()
    render()
    draw?.()
    paint()
    message?.(`Replay run #${id}.`)
  }

  function close() {
    stopPlay()
    state.open = false
    state.timeline = null
    if (bar) bar.hidden = true
    paint()
    if (getDoc?.()) draw?.()
  }

  function pinStep() {
    const step = currentStep()
    if (!step) throw new Error('Scrub to a step before pinning its output.')
    const run = getRun?.()
    const live = run?.steps?.find(item => item.node_id === step.node_id)?.output
    const output = live ?? (step.output_preview === null ? null : step.output_preview)
    if (output == null) throw new Error('This step has no output to pin.')
    if (containsSecret(output)) throw new Error('The step output contains secret material and cannot be pinned.')
    pinOutput?.(step.node_id, output)
  }

  document.getElementById('replay-prev')?.addEventListener('click', () => go(state.index - 1))
  document.getElementById('replay-next')?.addEventListener('click', () => go(state.index + 1))
  document.getElementById('replay-close')?.addEventListener('click', () => close())
  document.getElementById('replay-pin')?.addEventListener('click', () => {
    try {
      pinStep()
    } catch (error) {
      message?.(error.message, true)
    }
  })
  play?.addEventListener('click', () => {
    if (state.timer) {
      stopPlay()
      return
    }
    play.textContent = '⏸ Pause'
    state.timer = setInterval(() => {
      const last = (state.timeline?.steps?.length ?? 1) - 1
      if (state.index >= last) {
        stopPlay()
        return
      }
      go(state.index + 1)
    }, 800)
  })
  slider?.addEventListener('input', () => go(Number(slider.value)))

  return {
    open,
    close,
    paint,
    pinStep,
    isOpen: () => state.open,
    lastRunId: () => getRun?.()?.id ?? null,
  }
}
