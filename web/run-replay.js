import { dispatchReceipts } from './dispatch-receipts.js'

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
  return /(^|[^A-Za-z0-9])sk-/.test(encoded) || encoded.includes('Bearer ') || /api_key=/i.test(encoded) || /authorization:/i.test(encoded)
}

function lineageDetails(lineage, steps, go) {
  const details = document.createElement('details')
  const summary = document.createElement('summary')
  summary.textContent = `Item lineage · ${lineage.total}`
  details.append(summary)
  const list = document.createElement('ul')
  for (const item of lineage.items) {
    const row = document.createElement('li')
    row.textContent = `${item.port}[${item.index}]`
    if (!item.paired.length) row.append(' · no linked source')
    for (const source of item.paired) {
      const sourceStep = steps.findIndex(candidate => candidate.node_id === source.node)
      const parent = document.createElement('button')
      parent.type = 'button'
      parent.textContent = `${source.node} · ${source.port}[${source.index}]`
      parent.disabled = sourceStep < 0
      parent.onclick = () => go(sourceStep)
      row.append(' ', parent)
    }
    list.append(row)
  }
  details.append(list)
  if (lineage.items.length < lineage.total) {
    const count = document.createElement('p')
    count.textContent = `Showing the first ${lineage.items.length} items.`
    details.append(count)
  }
  return details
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
  const state = { timeline: null, workspace: null, index: 0, timer: null, open: false }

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
        const cost = document.createElement('span')
        cost.className = 'cost-pill'
        const promptTokens = step.prompt_tokens ?? 0
        const completionTokens = step.completion_tokens ?? 0
        const usd = Number(step.estimated_cost_usd ?? 0)
        cost.textContent = `${promptTokens}/${completionTokens} tok · $${usd.toFixed(4)}`
        snapshot.append(title, meta, cost)
        const io = document.createElement('pre')
        io.textContent = `in ${preview(step.input_preview)} · out ${preview(step.output_preview)}${step.error ? ` · ${step.error}` : ''}`
        const schema = step.schema_valid ?? step.output_preview?.schema_valid
        const schemaPanel = document.getElementById('output-schema-replay')
        if (schema === true || schema === false) {
          const badge = document.createElement('span')
          badge.className = schema ? 'schema-badge-ok' : 'schema-badge-bad'
          badge.textContent = schema ? 'JSON ✓' : 'JSON ✗'
          snapshot.append(badge)
          if (schemaPanel) {
            schemaPanel.hidden = false
            schemaPanel.replaceChildren(badge.cloneNode(true))
          }
        } else if (schemaPanel) {
          schemaPanel.hidden = true
          schemaPanel.replaceChildren()
        }
        snapshot.append(io)
        if (step.item_lineage) snapshot.append(lineageDetails(step.item_lineage, steps, go))
        if (['agent', 'http', 'mcp_tool'].includes(step.node_kind)) {
          const receipts = dispatchReceipts(request, state.timeline.run_id, step.node_id)
          if (receipts) snapshot.append(receipts)
        }
        const loopPanel = document.getElementById('loop-results-replay')
        if (loopPanel) {
          const results = step.results ?? step.output_preview?.results
          loopPanel.hidden = !(step.node_kind === 'loop' && Array.isArray(results))
          loopPanel.replaceChildren()
          if (!loopPanel.hidden) {
            for (const item of results) {
              const row = document.createElement('pre')
              row.textContent = `#${item.index} · ${item.status} · ${item.duration_ms ?? 0} ms\n${preview(item.output ?? item.error)}`
              loopPanel.append(row)
            }
          }
        }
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

  async function open(runId, workspace, isCurrent = () => true) {
    const id = runId ?? getRun?.()?.id
    if (!id) throw new Error('Run a workflow before opening replay.')
    const scope = workspace ? `?workspace_id=${encodeURIComponent(workspace)}` : ''
    const timeline = await request(`/api/runs/${id}/timeline${scope}`, undefined, 'GET')
    if (!isCurrent()) return
    state.timeline = timeline
    state.workspace = workspace ?? null
    state.index = 0
    state.open = true
    onOpen?.()
    stopPlay()
    render()
    draw?.()
    paint()
    message?.(`Inspecting timeline for run #${id}.`)
  }

  function close() {
    stopPlay()
    state.open = false
    state.timeline = null
    state.workspace = null
    if (bar) bar.hidden = true
    const loopPanel = document.getElementById('loop-results-replay')
    if (loopPanel) {
      loopPanel.hidden = true
      loopPanel.replaceChildren()
    }
    paint()
    if (getDoc?.()) draw?.()
  }

  function pinStep() {
    if (getDoc?.()?.item_mode) throw new Error('Pinning is unavailable in item mode.')
    const step = currentStep()
    if (!step) throw new Error('Scrub to a step before pinning its output.')
    const run = getRun?.()
    const live = run?.id === state.timeline.run_id
      ? run.steps?.find(item => item.node_id === step.node_id)?.output : null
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
    workspace: () => state.workspace,
    close,
    paint,
    pinStep,
    isOpen: () => state.open,
    lastRunId: () => getRun?.()?.id ?? null,
  }
}
