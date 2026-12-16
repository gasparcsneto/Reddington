import { profileGoals } from './profile-goals.js'
import { profileKanban } from './profile-kanban.js'
import { profileRoutines } from './profile-routines.js'
import { workflowSchedules } from './workflow-schedules.js'
import { workflowWebhooks } from './workflow-webhooks.js'
import { workflowPortability } from './workflow-portability.js'
import { workflowRunRetention } from './workflow-run-retention.js'
import { workflowTransformEditor } from './workflow-transform.js'
import { switchPorts, workflowSwitchEditor } from './workflow-switch.js'
import { workflowFailureHandlers } from './workflow-failure-handlers.js'
import { workflowDraftEditor } from './workflow-drafts.js'

const byId = (id) => document.getElementById(id)
const goals = profileGoals(request)
const kanban = profileKanban(request)
const routines = profileRoutines(request)
const editorIr = 9
const state = { doc: null, revision: null, selected: null, dirty: false, run: null, stream: null, catalog: [], partialRun: null, namedRun: null, handlerRun: false, opening: null }
const partial = { review: null, pending: null }
const schedules = workflowSchedules(request, () => ({ id: state.doc?.id, revision: state.revision }))
const webhooks = workflowWebhooks(request, () => ({ id: state.doc?.id, revision: state.revision }))
const portability = workflowPortability(apiFetch, openWorkflow, listWorkflows)
const retention = workflowRunRetention(request, apiFetch, workflowJson, refreshRetainedRuns)
const failureHandlers = workflowFailureHandlers(apiFetch)
const transformEditor = workflowTransformEditor({
  apiFetch, parse: workflowJson, parseObject: (text, label) => object(text, label, workflowJson), markDirty,
})
const switchEditor = workflowSwitchEditor({
  readPredicate, edges: () => state.doc.edges, action, updateGraph: updateNamedNode,
})
let inference
let effect
let effectRequest
let effectPending = false
let session
let signingOut = false
let inspection = null
let requestingRun = false
const drafts = workflowDraftEditor({
  request, read: readWorkflowApi,
  restore: (path, body, signal) => request(path, body, 'POST', signal, workflowJson),
  context: () => ({
    doc: state.doc, revision: state.revision, authority: session,
    operator: session?.principal.role === 'operator' && !signingOut,
    switching: Boolean(state.opening), executing: requestingRun, dirty: state.dirty,
  }),
  capture() {
    storeInspector()
    const name = byId('workflow-name').value.trim()
    if (state.doc.name !== name) {
      state.doc.name = name
      markDirty()
    }
  },
  open(doc, revision) {
    if (doc.schema_version === 2 || doc.schema_version > editorIr || (doc.schema_version >= 3 && !exactNumbers)) {
      message('This draft requires a supported workflow editor and publication policy.', true)
      return false
    }
    useDocument(doc, revision)
    return true
  },
  started() {
    state.dirty = true
    invalidatePartialLaunch()
    showRevision()
    byId('add-mcp-node').hidden = true
    const doc = state.doc
    refreshHistory().catch(() => {
      if (state.doc === doc && !signingOut) message('Run history could not be loaded.', true)
    })
  },
  async published(revision, signal) {
    state.revision = revision
    showRevision()
    await refreshHistory(signal)
    if (!signal.aborted) await listWorkflows()
  },
  rebased(revision) {
    state.revision = revision
    showRevision()
  },
})
let agentSending = false
let delegation
const memoryEditor = { profile: '', target: '', busy: false }
const memorySearch = { next: null, pending: null }
const sharePath = '/api/memory-shares'
const memorySharing = { pending: null, review: null, revoke: null, incoming: null, outgoing: null, turn: null }
const agentSkill = { catalog: [], review: null, selection: null, busy: false, stale: false }
const chooseSkillAgain = '?'
const skillAdmin = { review: null, grant: null, busy: false }
const skillRevisionCatalog = { page: null, cursors: [null] }
const mcpPreview = { fixture: null, arguments: null, receipt: null, deadline: 0, busy: '', attempted: false, timer: null }
const workflowMcp = { capability: null, run: null, review: null, receipt: null, busy: false, expiry: 0, timer: null }
const terminal = new Set(['succeeded', 'dead_letter', 'cancelled'])
const graphEvents = new Set(['step.branch_selected', 'step.skipped', 'step.join_ready', 'step.batch_checkpoint',
  'step.child_admitted', 'step.child_resumed', 'step.child_failed', 'step.route_selected'])
const waitEvents = new Set(['step.wait_armed', 'step.wait_elapsed'])
const handlerEvents = new Set(['handler.pending', 'handler.admitted', 'handler.disarmed', 'handler.expired'])
const maxWaitMs = 86_400_000
const maxBatchSize = 64
const exactNumbers = typeof JSON.rawJSON === 'function' && JSON.parse('1.0', (_, value, context) => context?.source) === '1.0'
const mcpStepEvents = new Set(['step.approval_required', 'step.mcp_approved', 'step.mcp_reserved', 'step.mcp_approval_expired'])
const svg = 'http://www.w3.org/2000/svg'
const canvas = byId('canvas')
const wires = byId('wires')
const graph = byId('nodes')

function message(text, error = false) {
  const status = byId('status')
  status.textContent = text
  status.dataset.error = String(error)
}

async function apiFetch(path, options = {}) {
  const sentSession = session
  const headers = new Headers(options.headers)
  if (sentSession) headers.set('Authorization', `Bearer ${sentSession.token}`)
  const response = await fetch(path, { ...options, headers })
  if (sentSession && session === sentSession && !options.signal?.aborted && response.status === 401 && path !== '/api/session') {
    location.reload()
    throw new Error('Local session ended.')
  }
  return response
}

async function request(path, data, method = 'POST', signal, decode = JSON.parse) {
  const options = data === undefined && method === 'POST' ? {} : {
    method, headers: { 'Content-Type': 'application/json' },
    ...(data !== undefined ? { body: JSON.stringify(data) } : {}),
  }
  const response = await apiFetch(path, { ...options, signal })
  const body = await response.text()
  const payload = body ? decode(body) : null
  if (!response.ok) throw new Error(payload?.message ?? `Request failed (${response.status})`, { cause: payload })
  return payload
}

function workflowJson(text) {
  if (!exactNumbers) return JSON.parse(text)
  return JSON.parse(text, (_, value, context) => {
    if (typeof value !== 'number') return value
    const source = context.source
    return source === JSON.stringify(value) ? value : JSON.rawJSON(source)
  })
}

function readWorkflowApi(path, signal) {
  return request(path, undefined, 'GET', signal, workflowJson)
}

function action(operation) {
  return async (event) => {
    try {
      await operation(event)
    } catch (error) {
      message(error.message, true)
    }
  }
}

function object(text, label, decode = JSON.parse) {
  let value
  try {
    value = decode(text)
  } catch {
    throw new Error(`${label} must be valid JSON.`)
  }
  if (!value || Array.isArray(value) || typeof value !== 'object') {
    throw new Error(`${label} must be a JSON object.`)
  }
  return value
}

function point(node) {
  return node.position ?? { x: 50, y: 80 }
}

function markDirty() {
  state.dirty = true
  failureHandlers.publication(null, null)
  invalidatePartialLaunch()
  byId('revision-label').textContent = state.revision ? `Revision ${state.revision} · edited` : 'Draft'
  renderPartialLaunch()
  decoratePartialNodes()
  decorateRoutes()
  drafts.edited()
}

function showRevision() {
  byId('revision-label').textContent = state.revision ? `Revision ${state.revision}` : 'Draft'
  const editableRevision = drafts.active() ? null : state.revision
  portability.publication(state.doc, editableRevision)
  retention.publication(state.doc?.id, state.revision)
  failureHandlers.publication(state.doc, editableRevision)
  drafts.render()
  renderPartialLaunch()
  decoratePartialNodes()
  decorateRoutes()
}

function joinPortOffset(index) {
  return 48 + index * 22
}

function outputPorts(node) {
  if (node?.kind === 'switch') return switchPorts(node)
  if (node?.kind === 'condition') return ['true', 'false']
  return ['main']
}

function namedOffset(index) {
  return 56 + index * 16
}

function drawWires() {
  wires.replaceChildren()
  for (const edge of state.doc.edges) {
    const source = state.doc.nodes.find((node) => node.id === edge.from)
    const target = state.doc.nodes.find((node) => node.id === edge.to)
    if (!source || !target) continue
    const a = point(source)
    const b = point(target)
    const x = a.x + 152
    const y = a.y + (edge.from_route ? namedOffset(outputPorts(source).indexOf(edge.from_route)) :
      edge.from_port === 'true' ? 19 : edge.from_port === 'false' ? 43 : 30)
    const end = b.y + (target.kind === 'join' ? joinPortOffset(target.inputs.indexOf(edge.to_port)) : 30)
    const bend = Math.max(40, Math.abs(b.x - x) * .45)
    const wire = document.createElementNS(svg, 'path')
    wire.setAttribute('d', `M${x},${y} C${x + bend},${y} ${b.x - bend},${end} ${b.x},${end}`)
    if (edge.from_port) wire.dataset.branch = edge.from_port
    if (edge.from_route) {
      wire.dataset.fromNode = edge.from
      wire.dataset.fromRoute = edge.from_route
      wire.dataset.toNode = edge.to
    }
    if (edge.to_port) wire.dataset.toPort = edge.to_port
    wires.append(wire)
  }
  decorateRoutes()
}

function drawJoinPorts(element, node) {
  element.querySelectorAll('.join-port').forEach(item => item.remove())
  element.style.minHeight = `${joinPortOffset(node.inputs.length - 1) + 12}px`
  node.inputs.forEach((port, index) => {
    const label = document.createElement('span')
    label.className = 'join-port'
    label.dataset.port = port
    label.style.top = `${joinPortOffset(index) - 6}px`
    label.textContent = port
    element.append(label)
  })
}

function drawSwitchPorts(element, node) {
  element.querySelectorAll('.switch-port').forEach(item => item.remove())
  const ports = switchPorts(node)
  element.style.minHeight = `${namedOffset(ports.length - 1) + 13}px`
  ports.forEach((port, index) => {
    const label = document.createElement('span')
    label.className = 'switch-port'
    label.dataset.name = port
    label.style.top = `${namedOffset(index) - 6}px`
    label.textContent = port
    label.title = port
    element.append(label)
  })
}

function updateNamedNode(node) {
  const element = Array.from(graph.children).find(item => item.dataset.node === node.id)
  if (element) drawSwitchPorts(element, node)
  markDirty()
  drawWires()
}

function place(element, node) {
  const pos = point(node)
  element.style.left = `${pos.x}px`
  element.style.top = `${pos.y}px`
}

function moveNode(element, node, x, y) {
  node.position = { x: Math.round(Math.min(1138, Math.max(8, x))), y: Math.round(Math.min(730, Math.max(8, y))) }
  place(element, node)
  drawWires()
  markDirty()
}

function select(node) {
  if (state.selected === node.id) return
  storeInspector()
  state.selected = node.id
  invalidatePartialLaunch()
  for (const element of graph.children) {
    element.setAttribute('aria-pressed', String(element.dataset.node === node.id))
  }
  renderInspector()
}

function draw() {
  graph.replaceChildren()
  for (const node of state.doc.nodes) {
    const element = document.createElement('button')
    element.type = 'button'
    element.className = 'graph-node'
    element.dataset.node = node.id
    element.dataset.kind = node.kind
    element.setAttribute('aria-pressed', String(node.id === state.selected))
    const name = document.createElement('strong')
    name.textContent = node.id
    const kind = document.createElement('span')
    kind.textContent = { manual: 'Manual trigger', set: 'Set fields', mcp_pure: 'MCP preview', condition: 'Condition', wait: 'Timed wait', join: 'Join branches', batch: 'Batch items', call: 'Subworkflow', transform: 'Transform', switch: 'Switch' }[node.kind]
    element.append(name, kind)
    const ports = { manual: ['output'], condition: ['input', 'true', 'false'], join: ['output'], switch: ['input'] }
    for (const port of ports[node.kind] ?? ['input', 'output']) {
      const dot = document.createElement('span')
      dot.className = `port port-${port}`
      dot.setAttribute('aria-hidden', 'true')
      element.append(dot)
    }
    if (node.kind === 'join') drawJoinPorts(element, node)
    if (node.kind === 'switch') drawSwitchPorts(element, node)
    if (node.kind === 'condition') {
      for (const branch of ['true', 'false']) {
        const label = document.createElement('span')
        label.className = `branch-label branch-label-${branch}`
        label.textContent = branch === 'true' ? 'True' : 'False'
        element.append(label)
      }
    }
    place(element, node)
    element.addEventListener('click', action(() => select(node)))
    element.addEventListener('keydown', (event) => {
      const direction = { ArrowLeft: [-12, 0], ArrowRight: [12, 0], ArrowUp: [0, -12], ArrowDown: [0, 12] }
      if (!event.altKey || !direction[event.key]) return
      event.preventDefault()
      const [x, y] = direction[event.key]
      const current = point(node)
      moveNode(element, node, current.x + x, current.y + y)
    })
    element.addEventListener('pointerdown', action((start) => {
      if (start.button !== 0) return
      const before = point(node)
      select(node)
      element.setPointerCapture(start.pointerId)
      element.onpointermove = (move) => {
        const dx = move.clientX - start.clientX
        const dy = move.clientY - start.clientY
        if (Math.abs(dx) + Math.abs(dy) > 4) moveNode(element, node, before.x + dx, before.y + dy)
      }
      element.onlostpointercapture = () => { element.onpointermove = null }
    }))
    graph.append(element)
  }
  drawWires()
  renderInspector()
  decoratePartialNodes()
}

function selectedNode() {
  return state.doc.nodes.find((node) => node.id === state.selected)
}

function availableSources(selected) {
  const descendants = new Set([selected.id])
  const pending = [selected.id]
  while (pending.length) {
    const id = pending.pop()
    for (const edge of state.doc.edges.filter(item => item.from === id)) {
      if (descendants.has(edge.to)) continue
      descendants.add(edge.to)
      pending.push(edge.to)
    }
  }
  return state.doc.nodes.filter(node => !descendants.has(node.id))
}

function renderInspector() {
  const selected = selectedNode()
  const editable = Boolean(selected && selected.kind !== 'manual')
  const mcp = selected?.mcp
  const condition = selected?.predicate
  const isSet = selected?.kind === 'set'
  const isJoin = selected?.kind === 'join'
  byId('node-title').textContent = selected?.id ?? 'Inspector'
  const fields = byId('fields')
  fields.value = isSet ? JSON.stringify(selected.fields, null, 2) : ''
  fields.disabled = !isSet
  byId('set-fields-control').hidden = !isSet
  switchEditor.render(selected?.kind === 'switch' ? selected : null)
  transformEditor.render(selected?.kind === 'transform' ? selected : null, session?.principal.role === 'operator')
  byId('condition-fields').hidden = !condition
  byId('condition-path').value = condition ? JSON.stringify(condition.path) : ''
  byId('condition-op').value = condition?.op ?? 'exists'
  byId('condition-literal-control').hidden = !condition || condition.op === 'exists'
  byId('condition-literal').value = condition && condition.op !== 'exists' ? JSON.stringify(condition.value) : ''
  byId('wait-control').hidden = selected?.kind !== 'wait'
  byId('wait-duration').value = selected?.wait_ms ?? ''
  byId('batch-fields').hidden = selected?.kind !== 'batch'
  byId('batch-path').value = selected?.item_path ? JSON.stringify(selected.item_path) : ''
  byId('batch-size').value = selected?.batch_size ?? ''
  renderCall(selected?.kind === 'call' ? selected : null)
  byId('mcp-node-fields').hidden = !mcp
  byId('mcp-node-text').value = mcp?.arguments.text ?? ''
  byId('mcp-node-limit').value = mcp?.arguments.limit ?? ''
  byId('mcp-node-limit').max = workflowMcp.capability?.max_limit ?? ''
  byId('mcp-node-text').disabled = !workflowMcp.capability
  byId('mcp-node-limit').disabled = !workflowMcp.capability
  byId('add-mcp-node').hidden = drafts.active() || !workflowMcp.capability || state.doc.schema_version >= 3
  byId('add-mcp-node').disabled = state.doc.nodes.some((node) => node.kind === 'mcp_pure')
  byId('add-condition').hidden = state.doc.schema_version === 2
  byId('add-switch').hidden = state.doc.schema_version === 2
  byId('add-transform').hidden = state.doc.schema_version === 2
  byId('add-wait-node').hidden = state.doc.schema_version === 2
  byId('add-join-node').hidden = state.doc.schema_version === 2
  byId('add-batch-node').hidden = state.doc.schema_version === 2
  byId('add-call-node').hidden = state.doc.schema_version === 2
  const previous = byId('previous')
  previous.replaceChildren()
  byId('previous-control').hidden = isJoin
  previous.disabled = !editable || isJoin
  previous.setAttribute('aria-describedby', 'port-types')
  byId('port-types').textContent = isJoin ? 'Named inputs · JSON object output'
    : selected?.kind === 'switch' ? 'JSON object · Named route outputs'
    : condition ? 'JSON object · True and False outputs' : editable ? 'Input and output · JSON object' : 'Output · JSON object'
  const incoming = state.doc.edges.find((edge) => edge.to === selected?.id)
  const source = state.doc.nodes.find(node => node.id === incoming?.from)
  const ports = outputPorts(source)
  const selector = byId('source-port')
  byId('source-port-control').hidden = isJoin || !source || !['condition', 'switch'].includes(source.kind)
  byId('source-port-label').textContent = source?.kind === 'switch' ? 'Source route' : 'Previous output'
  selector.replaceChildren(...ports.map(port => new Option(
    source?.kind === 'condition' ? (port === 'true' ? 'True' : 'False') : port, port,
  )))
  selector.value = incoming?.from_route ?? incoming?.from_port ?? ports[0]
  if (editable && !isJoin) {
    if (!incoming) previous.add(new Option('Select a source', ''))
    for (const node of availableSources(selected)) {
      previous.add(new Option(node.id, node.id))
    }
    previous.value = incoming?.from ?? ''
  }
  renderJoin(isJoin ? selected : null)
  byId('remove-node').disabled = !editable
  renderPartialLaunch()
}

function renderCall(node) {
  byId('call-fields').hidden = !node
  if (!node) return
  const target = byId('call-target')
  target.replaceChildren(new Option('Choose a workflow', ''))
  for (const entry of state.catalog.filter(entry => entry.id !== state.doc.id)) {
    target.add(new Option(`${entry.name} · ${entry.id}`, entry.id))
  }
  target.value = node.workflow_id ?? ''
  byId('call-revision').value = node.revision ?? ''
  byId('call-review-result').textContent = ''
}

function joinButton(label, operation, disabled = false) {
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = label
  button.disabled = disabled
  button.onclick = action(operation)
  return button
}

function renderJoin(node) {
  byId('join-fields').hidden = !node
  const list = byId('join-inputs')
  list.replaceChildren()
  if (!node) return
  byId('join-add-input').disabled = node.inputs.length >= 8
  const sources = availableSources(node)
  node.inputs.forEach((port, index) => {
    const row = document.createElement('fieldset')
    const legend = document.createElement('legend')
    legend.textContent = `Input ${index + 1}`
    const nameLabel = document.createElement('label')
    nameLabel.textContent = 'Port name'
    const name = document.createElement('input')
    name.id = `join-port-${index}`
    name.dataset.joinName = ''
    name.maxLength = 64
    name.spellcheck = false
    name.value = port
    name.onchange = action(storeJoinNames)
    nameLabel.append(name)
    const sourceLabel = document.createElement('label')
    sourceLabel.textContent = 'Source output'
    const selectSource = document.createElement('select')
    selectSource.add(new Option('Choose a source', ''))
    for (const source of sources) {
      for (const fromPort of outputPorts(source)) {
        selectSource.add(new Option(`${source.id} · ${fromPort}`, `${source.id}:${fromPort}`))
      }
    }
    const edge = state.doc.edges.find(edge => edge.to === node.id && edge.to_port === port)
    if (edge) selectSource.value = `${edge.from}:${edge.from_route ?? edge.from_port}`
    selectSource.onchange = action(() => {
      storeJoinNames()
      const [source, fromPort] = selectSource.value.split(':')
      replaceInput(node, node.inputs[index], source, fromPort)
    })
    sourceLabel.append(selectSource)
    const controls = document.createElement('div')
    controls.className = 'join-input-actions'
    controls.append(
      joinButton('Move earlier', () => moveJoinInput(index, index - 1), index === 0),
      joinButton('Move later', () => moveJoinInput(index, index + 1), index === node.inputs.length - 1),
      joinButton('Remove input', () => {
        storeJoinNames()
        const [removed] = node.inputs.splice(index, 1)
        replaceInput(node, removed, '')
        redrawJoin(Math.min(index, node.inputs.length - 1))
      }, node.inputs.length <= 2),
    )
    row.append(legend, nameLabel, sourceLabel, controls)
    list.append(row)
  })
}

function redrawJoin(index) {
  markDirty()
  draw()
  byId(`join-port-${index}`).focus()
}

function moveJoinInput(from, to) {
  storeJoinNames()
  const inputs = selectedNode().inputs
  const [moved] = inputs.splice(from, 1)
  inputs.splice(to, 0, moved)
  redrawJoin(to)
}

function stopStream() {
  state.stream?.close()
  state.stream = null
}

function resetRun() {
  stopStream()
  state.run = null
  resetWorkflowMcp()
  resetInspection()
  const pill = byId('run-state')
  pill.textContent = 'Ready'
  pill.dataset.state = 'ready'
  byId('cancel-run').hidden = true
  byId('replay-run').hidden = true
  byId('result').textContent = 'Select a run or execute the workflow.'
  byId('events').replaceChildren()
  renderWaits([])
  renderBatches([])
  renderRunRelations({ steps: [] })
  state.handlerRun = false
  renderPartialRun(null)
  renderRoutes(null)
}

function useDocument(doc, revision) {
  drafts.reset()
  invalidatePartialLaunch()
  resetRun()
  state.doc = doc
  state.revision = revision
  state.selected = doc.nodes[0]?.id ?? null
  state.dirty = false
  byId('workflow-name').value = doc.name
  showRevision()
  draw()
  byId('runs').replaceChildren()
}

function newDocument() {
  const suffix = Date.now().toString(36)
  useDocument({
    schema_version: 1, id: `workflow-${suffix}`, name: 'New workflow',
    nodes: [
      { id: 'trigger', kind: 'manual', position: { x: 60, y: 105 } },
      { id: 'result', kind: 'set', fields: { status: 'ready' }, position: { x: 284, y: 105 } },
    ],
    edges: [{ from: 'trigger', to: 'result' }],
  }, null)
  message('Edit the graph or run it with the sample input.')
}

async function openWorkflow(id) {
  const previous = state.doc
  const authority = session
  const opening = {}
  state.opening = opening
  drafts.render()
  failureHandlers.publication(null, null)
  invalidatePartialLaunch()
  renderPartialLaunch()
  const active = (doc) => state.opening === opening && state.doc === doc && session === authority && !signingOut
  try {
    const revision = await readWorkflowApi(`/api/workflows/${id}`)
    if (!active(previous)) return
    if (revision.workflow.schema_version > editorIr) {
      message('This workflow publication requires a newer editor.', true)
      return
    }
    if (revision.workflow.schema_version >= 3 && !exactNumbers) {
      const feature = { 3: 'conditions', 4: 'timed workflows', 5: 'workflows with named inputs', 6: 'workflows with batches', 7: 'subworkflow calls', 8: 'transform expressions', 9: 'named workflow routes' }[revision.workflow.schema_version]
      message(`Use the workflow API for ${feature} in browsers without exact JSON number support.`, true)
      return
    }
    useDocument(revision.workflow, revision.revision)
    await refreshHistory()
    if (!active(revision.workflow)) return
    await listWorkflows()
    if (active(revision.workflow)) message(`Opened revision ${revision.revision}.`)
  } finally {
    if (state.opening === opening) {
      state.opening = null
      drafts.render()
      if (!signingOut) failureHandlers.publication(state.doc, state.dirty ? null : state.revision)
      renderPartialLaunch()
    }
  }
}

async function listWorkflows() {
  const entries = await request('/api/workflows')
  state.catalog = entries
  failureHandlers.catalog(entries)
  if (state.doc && selectedNode()?.kind === 'call') renderCall(selectedNode())
  const nav = byId('workflows')
  nav.replaceChildren()
  for (const entry of entries) {
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = entry.name
    button.setAttribute('aria-current', String(state.doc?.id === entry.id))
    button.onclick = action(() => openWorkflow(entry.id))
    nav.append(button)
  }
  return entries
}

async function refreshHistory(signal) {
  if (!state.revision) return
  const workflow = state.doc.id
  const items = await request(`/api/workflows/${workflow}/runs`, undefined, 'GET', signal)
  if (signal?.aborted || workflow !== state.doc?.id) return
  const container = byId('runs')
  container.replaceChildren()
  for (const run of items) {
    const button = document.createElement('button')
    button.type = 'button'
    const expired = run.expired_ms !== undefined
    const target = run.partial_target ? ` · partial to ${run.partial_target}` : ''
    button.textContent = `#${run.id}${target} · ${expired ? 'expired' : run.state.replaceAll('_', ' ')}`
    button.setAttribute('aria-current', String(!expired && state.run === run.id))
    button.disabled = expired
    if (expired) {
      button.title = `Details expired at ${new Date(run.expired_ms).toISOString()}`
    } else {
      button.onclick = action(() => {
        invalidatePartialLaunch()
        return watch(run.id)
      })
    }
    container.append(button)
  }
}

async function refreshRetainedRuns(ids, signal) {
  if (signal.aborted) return
  if (ids.some(id => String(id?.rawJSON ?? id) === String(state.run))) resetRun()
  await refreshHistory(signal)
}

function storeFields() {
  const node = selectedNode()
  if (node?.kind !== 'set') return
  const fields = object(byId('fields').value, 'Set fields', workflowJson)
  if (JSON.stringify(fields) !== JSON.stringify(node.fields)) {
    node.fields = fields
    markDirty()
  }
}

function readKeyPath(text, invalidJson) {
  let path
  try {
    path = JSON.parse(text)
  } catch {
    throw new Error(invalidJson)
  }
  const bytes = new TextEncoder()
  if (!Array.isArray(path) || path.length < 1 || path.length > 16 ||
      path.some(key => typeof key !== 'string' || bytes.encode(key).length > 64)) {
    throw new Error('Enter 1–16 JSON string keys, each up to 64 UTF-8 bytes.')
  }
  return path
}

function readPredicate(op, pathText, literalText) {
  const path = readKeyPath(pathText, 'Enter the field path as a JSON list of keys.')
  const bytes = new TextEncoder()
  const predicate = { op, path }
  if (op !== 'exists') {
    const source = literalText.trim()
    let value
    try {
      value = JSON.parse(source)
    } catch {
      throw new Error('Enter a comparison value in JSON.')
    }
    const integer = /^-?(0|[1-9]\d*)$/.test(source) && Number.isSafeInteger(value) && !Object.is(value, -0)
    const comparable = value === null || typeof value === 'boolean' || typeof value === 'string' && bytes.encode(value).length <= 256
    if (!integer && (op !== 'eq' || !comparable)) {
      throw new Error(op === 'eq' ? 'Equals accepts null, a boolean, text up to 256 UTF-8 bytes, or an exact integer.' : 'Enter an exact JSON integer for this comparison.')
    }
    predicate.value = value
  }
  return predicate
}

function storePredicate() {
  const node = selectedNode()
  if (node?.kind !== 'condition') return
  const predicate = readPredicate(byId('condition-op').value, byId('condition-path').value, byId('condition-literal').value)
  if (JSON.stringify(predicate) !== JSON.stringify(node.predicate)) {
    node.predicate = predicate
    markDirty()
  }
}

function storeInspector() {
  transformEditor.store(selectedNode())
  switchEditor.store(selectedNode())
  storeFields()
  storePredicate()
  storeWait()
  storeJoinNames()
  storeBatch()
  storeCall()
}

function storeCall() {
  const node = selectedNode()
  if (node?.kind !== 'call') return
  const workflow = byId('call-target').value
  const raw = byId('call-revision').value
  const revision = Number(raw)
  if (!workflow || !/^\d+$/.test(raw) || !Number.isSafeInteger(revision) || revision < 1) {
    throw new Error('Choose a target workflow and enter a whole positive revision.')
  }
  if (node.workflow_id !== workflow || node.revision !== revision) {
    node.workflow_id = workflow
    node.revision = revision
    byId('call-review-result').textContent = ''
    markDirty()
  }
}

function storeBatch() {
  const node = selectedNode()
  if (node?.kind !== 'batch') return
  const path = readKeyPath(byId('batch-path').value, 'Enter the items path as a JSON list of keys.')
  const raw = byId('batch-size').value
  const size = Number(raw)
  if (!/^\d+$/.test(raw) || size < 1 || size > maxBatchSize) {
    throw new Error('Enter a whole batch size from 1 to 64 items.')
  }
  if (node.batch_size !== size || JSON.stringify(node.item_path) !== JSON.stringify(path)) {
    node.item_path = path
    node.batch_size = size
    markDirty()
  }
}

function storeJoinNames() {
  const node = selectedNode()
  if (node?.kind !== 'join') return
  const ports = Array.from(byId('join-inputs').querySelectorAll('[data-join-name]'), input => input.value)
  if (ports.some(port => !/^[A-Za-z0-9_-]{1,64}$/.test(port)) || new Set(ports).size !== ports.length) {
    throw new Error('Use distinct port names with 1–64 letters, digits, hyphens or underscores.')
  }
  const renamed = new Map(node.inputs.map((port, index) => [port, ports[index]]))
  if (node.inputs.every((port, index) => port === ports[index])) return
  for (const edge of state.doc.edges) {
    if (edge.to === node.id) edge.to_port = renamed.get(edge.to_port)
  }
  node.inputs = ports
  drawJoinPorts(graph.querySelector(`[data-node="${node.id}"]`), node)
  drawWires()
  markDirty()
}

function storeWait() {
  const node = selectedNode()
  if (node?.kind !== 'wait') return
  const raw = byId('wait-duration').value
  const duration = Number(raw)
  if (!/^\d+$/.test(raw) || duration < 1 || duration > maxWaitMs) {
    throw new Error('Enter a whole wait duration from 1 to 86,400,000 milliseconds.')
  }
  if (node.wait_ms !== duration) {
    node.wait_ms = duration
    markDirty()
  }
}

async function save() {
  storeInspector()
  if (state.doc.schema_version >= 5) {
    for (const node of state.doc.nodes) {
      if (node.kind === 'manual') continue
      for (const port of node.inputs ?? ['main']) {
        if (!state.doc.edges.some(edge => edge.to === node.id && edge.to_port === port)) {
          throw new Error(`Connect ${node.id} · ${port} to a source output.`)
        }
      }
    }
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'mcp_pure')) {
    const capability = workflowMcp.capability
    const { text, limit } = node.mcp.arguments
    if (!capability) throw new Error('MCP workflow dispatch is unavailable.')
    if (!text || [...text].length > capability.max_text_chars ||
        !Number.isInteger(limit) || limit < 1 || limit > capability.max_limit) {
      throw new Error(`Enter 1–${capability.max_text_chars} characters and a preview limit of 1–${capability.max_limit}.`)
    }
  }
  state.doc.name = byId('workflow-name').value.trim()
  if (!state.dirty && state.revision) return
  invalidatePartialLaunch()
  const saved = await request('/api/workflows', { workflow: state.doc, expected_revision: state.revision })
  state.revision = saved.revision
  state.dirty = false
  showRevision()
  await listWorkflows()
  message(`Saved revision ${state.revision}.`)
}

function drawRun(run) {
  attachInspection(run)
  state.handlerRun = Boolean(run.failure_source)
  renderPartialRun(run)
  renderRoutes(run)
  const pill = byId('run-state')
  pill.dataset.state = run.state
  byId('cancel-run').hidden = Boolean(run.parent_run) || terminal.has(run.state)
  byId('replay-run').hidden = Boolean(run.parent_run) || state.handlerRun || !terminal.has(run.state)
  pill.textContent = `#${run.id} · ${run.state.replaceAll('_', ' ')}`
  if (run.partial || state.handlerRun) byId('effect-run').value = ''
  else if (run.state === 'succeeded') byId('effect-run').value = run.id
  byId('result').textContent = JSON.stringify({
    output: run.output,
    steps: run.steps.map(({ node_id, state, attempt, output, failure, chosen_port, chosen_route, skipped_by, wake_ms, timer_state, batch, child_run }) => ({ node_id, state, attempt,
      ...(output !== null ? { output } : {}), ...(failure ? { failure } : {}),
      ...(chosen_port ? { chosen_port } : {}),
      ...(chosen_route ? { chosen_route } : {}), ...(skipped_by ? { skipped_by } : {}),
      ...(wake_ms !== undefined ? { wake_ms, timer_state } : {}),
      ...(batch ? { batch } : {}),
      ...(child_run ? { child_run } : {}),
    })),
  }, null, 2)
  renderWaits(run.steps)
  renderBatches(run.steps)
  renderRunRelations(run)
  workflowMcp.run = run
  renderWorkflowMcp()
}

function clearInspectionPayload() {
  byId('inspection-inputs').replaceChildren()
  byId('inspection-output').hidden = true
  const checkpoint = byId('inspection-checkpoint')
  checkpoint.hidden = true
  checkpoint.textContent = ''
}

function resetInspection() {
  inspection?.pending?.abort()
  inspection = null
  const panel = byId('run-inspection')
  panel.hidden = true
  panel.open = false
  byId('inspection-node').replaceChildren(new Option('Choose a node', ''))
  byId('inspection-refresh').disabled = true
  byId('inspection-publication').textContent = ''
  byId('inspection-status').textContent = ''
  clearInspectionPayload()
}

function attachInspection(run) {
  if (signingOut || session?.principal.role !== 'operator' || run.id === inspection?.run) return
  resetInspection()
  inspection = { run: run.id, workflow: run.workflow_id, revision: run.revision,
    authority: session, partial: Boolean(run.partial), nodes: new Set(run.steps.map(step => step.node_id)) }
  const chooser = byId('inspection-node')
  for (const node of inspection.nodes) chooser.add(new Option(node, node))
  byId('inspection-publication').textContent = `Run #${run.id} · ${run.workflow_id} · Revision ${run.revision}`
  byId('run-inspection').hidden = false
}

function inspectionActive(view, controller) {
  return inspection === view && state.run === view.run && session === view.authority &&
    !signingOut && !controller.signal.aborted
}

async function readInspection(view, path, render) {
  view.pending?.abort()
  const controller = new AbortController()
  view.pending = controller
  const status = byId('inspection-status')
  status.textContent = 'Reading saved execution…'
  try {
    const value = await readWorkflowApi(path, controller.signal)
    if (inspectionActive(view, controller)) render(value)
  } catch (error) {
    if (!inspectionActive(view, controller)) return
    clearInspectionPayload()
    status.textContent = {
      run_details_expired: 'Run details have expired.',
      forbidden: 'Inspection is unavailable for this publication.',
    }[error.cause?.error] ?? error.message
  } finally {
    if (view.pending === controller) view.pending = null
  }
}

byId('run-inspection').ontoggle = () => {
  const view = inspection
  if (!byId('run-inspection').open || !view?.partial || view.pending) return
  readInspection(view, `/api/workflows/${encodeURIComponent(view.workflow)}?revision=${view.revision}`, ({ workflow }) => {
    const chooser = byId('inspection-node')
    for (const { id } of workflow.nodes) {
      if (view.nodes.has(id)) continue
      chooser.add(new Option(`${id} · outside projection`, id))
      view.nodes.add(id)
    }
    view.partial = false
    byId('inspection-status').textContent = ''
  })
}

function inspectNode(payload, port) {
  const view = inspection
  const node = byId('inspection-node').value
  if (!view || !node || !view.nodes.has(node)) return
  const query = payload ? new URLSearchParams({ payload, ...(port ? { port } : {}) }) : ''
  const path = `/api/runs/${view.run}/steps/${encodeURIComponent(node)}/inspection${query ? '?' + query : ''}`
  clearInspectionPayload()
  readInspection(view, path, (record) => {
    if (record.run !== view.run || record.workflow !== view.workflow ||
        record.revision !== view.revision || record.node !== node) throw new Error('Checkpoint publication changed.')
    const stateLabel = record.state.replaceAll('_', ' ')
    byId('inspection-status').textContent = `${node} · ${stateLabel}` +
      (record.attempt === undefined ? '' : ` · Attempt ${record.attempt}`) +
      (record.failure ? ` · ${record.failure}` : '') +
      (payload && record.checkpoint === undefined ? ' · Checkpoint unavailable' : '')
    const inputs = byId('inspection-inputs')
    for (const input of record.inputs) {
      const item = document.createElement('li')
      const source = input.source.kind === 'workflow_input' ? 'Workflow input' :
        [input.source.node, input.source.from_route ?? input.source.from_port].filter(Boolean).join(' / ')
      item.textContent = `${input.port} · ${source} · ${input.state.replaceAll('_', ' ')}` +
        (input.decision ? ` · Decision ${input.decision}` : '')
      if (input.state === 'produced') {
        const button = document.createElement('button')
        button.type = 'button'
        button.textContent = `Read input ${input.port}`
        button.onclick = () => inspectNode('input', input.port)
        item.append(' ', button)
      }
      inputs.append(item)
    }
    byId('inspection-output').hidden = record.output !== 'produced'
    if (record.checkpoint !== undefined) {
      const checkpoint = byId('inspection-checkpoint')
      checkpoint.textContent = JSON.stringify(record.checkpoint, null, 2)
      checkpoint.hidden = false
      checkpoint.focus({ preventScroll: true })
    }
  })
}

byId('inspection-node').onchange = () => {
  byId('inspection-refresh').disabled = !byId('inspection-node').value
  if (byId('inspection-node').value) inspectNode()
  else {
    inspection?.pending?.abort()
    byId('inspection-status').textContent = ''
    clearInspectionPayload()
  }
}
byId('inspection-refresh').onclick = () => inspectNode()
byId('inspection-output').onclick = () => inspectNode('output')

function decorateRoutes() {
  const scope = state.namedRun
  const current = scope && !state.dirty && scope.workflow === state.doc?.id && scope.revision === state.revision
  const routes = current ? scope.routes : null
  for (const wire of wires.querySelectorAll('[data-from-route]')) {
    const { fromNode, fromRoute, toNode, toPort } = wire.dataset
    if (current && scope.projection && !scope.projection.has(routeKey(fromNode, fromRoute, toNode, toPort))) {
      wire.dataset.routeState = 'outside'
      continue
    }
    const chosen = routes?.get(wire.dataset.fromNode)
    wire.dataset.routeState = chosen ? (wire.dataset.fromRoute === chosen ? 'selected' : 'skipped') : ''
  }
  for (const element of graph.querySelectorAll('[data-kind="switch"]')) {
    const chosen = routes?.get(element.dataset.node)
    for (const label of element.querySelectorAll('.switch-port')) label.dataset.selected = String(label.dataset.name === chosen)
  }
}

function routeKey(from, route, to, port) {
  return `${from}:${route}:${to}:${port}`
}

function renderRoutes(run) {
  const routes = new Map(run?.steps.filter(step => step.chosen_route).map(step => [step.node_id, step.chosen_route]))
  const edges = run?.partial?.plan.edges.filter(edge => edge.from_route)
  const projection = edges && new Set(edges.map(edge => routeKey(edge.from, edge.from_route, edge.to, edge.to_port)))
  state.namedRun = run ? { workflow: run.workflow_id, revision: run.revision, routes, projection } : null
  const list = byId('run-switch-routes')
  list.replaceChildren()
  byId('run-switches').hidden = !routes.size
  for (const [node, route] of routes) {
    const item = document.createElement('li')
    item.textContent = `${node} · ${route}`
    list.append(item)
  }
  decorateRoutes()
}

function renderRunRelations(run) {
  const panel = byId('run-relations')
  const list = byId('related-runs')
  const focused = list.contains(document.activeElement) ? document.activeElement.dataset.relatedRun : null
  const children = run.steps.filter(step => step.child_run)
  const delivery = run.failure_delivery
  panel.hidden = !run.parent_run && !run.failure_source && !delivery && children.length === 0
  list.replaceChildren()
  const link = (id, label, description) => {
    const item = document.createElement('li')
    const button = document.createElement('button')
    button.type = 'button'
    button.dataset.relatedRun = String(id)
    button.textContent = `Open ${label} run #${id}`
    button.onclick = action(async () => {
      invalidatePartialLaunch()
      await watch(id)
      if (state.run === id) byId('run-relations-title').focus()
    })
    if (description) item.append(description, ' ')
    item.append(button)
    list.append(item)
    if (button.dataset.relatedRun === focused) button.focus({ preventScroll: true })
  }
  if (run.parent_run) link(run.parent_run, 'parent')
  if (run.failure_source) link(run.failure_source, 'failed source')
  if (delivery?.handler_run) {
    link(delivery.handler_run, 'failure handler', `${delivery.target.id} · Revision ${delivery.target.revision}`)
  } else if (delivery) {
    const item = document.createElement('li')
    item.textContent = {
      armed: 'Failure handling reserved.',
      pending: 'Failure handler awaiting admission.',
      released: 'Failure handling reservation released.',
      disarmed: 'Binding revoked before handler admission.',
      expired: 'Failure handler delivery expired.',
    }[delivery.state] ?? delivery.state
    list.append(item)
  }
  for (const step of children) {
    link(step.child_run, 'child', `${step.node_id} · ${step.state.replaceAll('_', ' ')}`)
  }
}

function renderWaits(steps) {
  const panel = byId('run-waits')
  const list = byId('run-wait-deadlines')
  const waits = steps.filter(step => step.state === 'sleeping')
  list.replaceChildren()
  panel.hidden = waits.length === 0
  for (const step of waits) {
    const item = document.createElement('li')
    const time = document.createElement('time')
    displayUtcTime(time, step.wake_ms, true)
    item.append(`${step.node_id} · Eligible at `, time)
    list.append(item)
  }
}

function renderBatches(steps) {
  const panel = byId('run-batches')
  const list = byId('run-batch-progress')
  const batches = steps.filter(step => step.batch)
  panel.hidden = batches.length === 0
  list.replaceChildren()
  for (const { node_id, batch } of batches) {
    const item = document.createElement('li')
    const label = document.createElement('span')
    label.textContent = `${node_id} · ${batch.cursor} of ${batch.total} items · ${batch.state.replaceAll('_', ' ')}`
    item.append(label)
    if (batch.total > 0) {
      const progress = document.createElement('progress')
      progress.max = batch.total
      progress.value = batch.cursor
      progress.setAttribute('aria-label', `Items committed for ${node_id}`)
      item.append(progress)
    }
    list.append(item)
  }
}

function appendEvent(event) {
  const line = document.createElement('li')
  line.textContent = event.node_id ? `${event.kind} · ${event.node_id}` : event.kind
  if (event.approval_generation) line.textContent += ` · #${event.approval_generation} · ${event.operator}`
  if (event.route) line.textContent += ` · ${event.route}`
  if (event.branch) line.textContent += ` · ${event.branch === 'true' ? 'True' : 'False'}`
  if (event.decision) line.textContent += ` · Branch of ${event.decision}`
  if (event.related_run) {
    const label = event.kind === 'handler.admitted' ? 'Handler run' : 'Child run'
    line.textContent += ` · ${label} #${event.related_run}`
  }
  if (event.kind === 'step.batch_checkpoint') {
    const first = event.batch_first + 1
    const last = event.batch_next
    line.textContent += first === last ? ` · Item ${first}` : ` · Items ${first}–${last}`
  }
  if (waitEvents.has(event.kind)) {
    const time = document.createElement('time')
    if (displayUtcTime(time, event.wake_ms, true)) line.append(' · Deadline ', time)
  }
  byId('events').append(line)
}

async function updateRunEvent(id, source, event) {
  if (state.stream !== source) return
  appendEvent(event)
  const handlerEvent = handlerEvents.has(event.kind)
  if (!handlerEvent && !event.kind.startsWith('run.') && !mcpStepEvents.has(event.kind) && !graphEvents.has(event.kind) && !waitEvents.has(event.kind)) return
  const current = await readWorkflowApi(`/api/runs/${id}`)
  if (state.stream !== source) return
  drawRun(current)
  const delivery = current.failure_delivery?.state
  const awaitingNotice = delivery === 'pending' || (delivery === 'admitted' && event.kind !== 'handler.admitted')
  if ((handlerEvent || terminal.has(event.kind.slice(4))) && terminal.has(current.state) && !awaitingNotice) {
    stopStream()
    await refreshHistory()
  }
}

async function signedEvents(id, source, signal) {
  let lastId = ''
  for (let attempt = 0; attempt < 2 && !signal.aborted; attempt++) {
    const response = await apiFetch(`/api/runs/${id}/stream`, {
      signal, headers: lastId ? { 'Last-Event-ID': lastId } : {},
    })
    if (!response.ok) throw new Error('Live updates are unavailable.')
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader()
    let buffer = ''
    try {
      for (;;) {
        const chunk = await reader.read()
        if (chunk.done) break
        buffer += chunk.value
        const frames = buffer.split('\n\n')
        buffer = frames.pop()
        for (const frame of frames) {
          if (signal.aborted) return
          const lines = frame.split('\n')
          const data = lines.find((line) => line.startsWith('data: '))
          if (lines.includes('event: store_error')) throw new Error('Live updates are unavailable.')
          if (!data) continue
          lastId = lines.find((line) => line.startsWith('id: '))?.slice(4) ?? lastId
          await updateRunEvent(id, source, JSON.parse(data.slice(6)))
        }
      }
    } finally {
      await reader.cancel()
    }
  }
  if (!signal.aborted && state.stream === source) {
    stopStream()
    message('Live updates paused. Open the run in history to refresh.', true)
  }
}

async function watch(id, signal) {
  stopStream()
  resetWorkflowMcp()
  resetInspection()
  state.run = id
  byId('events').replaceChildren()
  let run
  try {
    run = await readWorkflowApi(`/api/runs/${id}`, signal)
  } catch (error) {
    if (signal?.aborted) return
    if (state.run === id && error.cause?.error === 'run_details_expired') {
      resetRun()
      await refreshHistory()
    }
    throw error
  }
  if (signal?.aborted || state.run !== id) return
  drawRun(run)
  if (terminal.has(run.state) && run.failure_delivery?.state !== 'pending') {
    const events = await request(`/api/runs/${id}/events`, undefined, 'GET', signal)
    if (signal?.aborted || state.run !== id) return
    events.forEach(appendEvent)
    await refreshHistory(signal)
    return
  }
  if (session) {
    const controller = new AbortController()
    const source = { close: () => controller.abort() }
    state.stream = source
    signedEvents(id, source, controller.signal).catch((error) => {
      if (!controller.signal.aborted && state.stream === source) {
        stopStream()
        message(error.message, true)
      }
    })
    return
  }
  const source = new EventSource(`/api/runs/${id}/stream`)
  state.stream = source
  source.onmessage = action(({ data }) => updateRunEvent(id, source, JSON.parse(data)))
  source.addEventListener('store_error', () => {
    stopStream()
    message('Live updates paused. Open the run in history to refresh.', true)
  })
}

function workflowMcpStep() {
  return workflowMcp.run?.steps.find(({ state }) => state === 'awaiting_approval' || state === 'approved')
}

function clearWorkflowMcpApproval() {
  clearTimeout(workflowMcp.timer)
  workflowMcp.review = null
  workflowMcp.receipt = null
  workflowMcp.expiry = 0
}

function resetWorkflowMcp() {
  clearWorkflowMcpApproval()
  workflowMcp.run = null
  workflowMcp.busy = false
  byId('workflow-mcp-status').textContent = ''
  renderWorkflowMcp()
}

function renderWorkflowMcp() {
  const step = workflowMcpStep()
  const { capability, run, review, receipt, busy, expiry } = workflowMcp
  byId('workflow-mcp-panel').hidden = !step
  byId('workflow-mcp-reviewed').hidden = !step || !review
  byId('workflow-mcp-approved').hidden = !step || !receipt
  byId('workflow-mcp-step').textContent = step ? `${step.node_id} · Run #${run.id} · Revision ${run.revision}` : ''
  byId('workflow-mcp-review').disabled = !capability || Boolean(busy)
  byId('workflow-mcp-arguments').textContent = review ? JSON.stringify(review.arguments, null, 2) : ''
  byId('workflow-mcp-proposal').textContent = review?.proposal.proposal_sha256 ?? ''
  byId('workflow-mcp-approve').disabled = !capability || !review || Boolean(busy || receipt)
  byId('workflow-mcp-receipt').textContent = receipt
    ? `Approval ${receipt.generation} · ${receipt.operator} · Expires at ${new Date(receipt.expires_ms).toLocaleTimeString()}`
    : ''
  byId('workflow-mcp-dispatch').disabled = !capability || !receipt || Boolean(busy) || performance.now() >= expiry
  if (step && !capability) byId('workflow-mcp-status').textContent = 'MCP workflow dispatch is unavailable.'
}

function workflowMcpAction(operation) {
  return action(async () => {
    const step = workflowMcpStep()
    const run = workflowMcp.run
    if (!workflowMcp.capability || !step || workflowMcp.busy) return
    const ticket = {}
    const active = () => workflowMcp.busy === ticket && state.run === run.id
    const path = `/api/runs/${run.id}/steps/${encodeURIComponent(step.node_id)}`
    workflowMcp.busy = ticket
    renderWorkflowMcp()
    try {
      await operation({ path, run, step, active })
    } catch (error) {
      if (!active()) return
      if (error.cause?.error !== 'capacity') clearWorkflowMcpApproval()
      byId('workflow-mcp-status').textContent = error.message
      throw error
    } finally {
      if (active()) {
        workflowMcp.busy = false
        renderWorkflowMcp()
      }
    }
  })
}

byId('workflow-mcp-review').onclick = workflowMcpAction(async ({ path, run, step, active }) => {
  clearWorkflowMcpApproval()
  const [proposal, revision] = await Promise.all([
    request(`${path}/mcp-approval`),
    request(`/api/workflows/${encodeURIComponent(run.workflow_id)}?revision=${run.revision}`),
  ])
  const node = revision.workflow.nodes.find(({ id }) => id === step.node_id)
  if (!active() || workflowMcpStep()?.node_id !== step.node_id) return
  if (!node?.mcp || node.mcp.fixture_sha256 !== workflowMcp.capability.fixture_sha256) {
    throw new Error('The pinned fixture is unavailable.')
  }
  workflowMcp.review = { proposal, arguments: node.mcp.arguments }
  byId('workflow-mcp-status').textContent = 'Pinned arguments loaded for review.'
})

byId('workflow-mcp-approve').onclick = workflowMcpAction(async ({ path, active }) => {
  const { proposal } = workflowMcp.review
  const receipt = await request(`${path}/mcp-approval`, {
    proposal_sha256: proposal.proposal_sha256, expected_generation: proposal.generation,
  })
  if (!active()) return
  workflowMcp.receipt = receipt
  const remaining = Math.max(0, Math.min(120000, receipt.expires_ms - Date.now()))
  workflowMcp.expiry = performance.now() + remaining
  workflowMcp.timer = setTimeout(() => {
    clearWorkflowMcpApproval()
    byId('workflow-mcp-status').textContent = 'Approval expired. Review the pinned step again.'
    renderWorkflowMcp()
  }, remaining)
  byId('workflow-mcp-status').textContent = 'Step approved. Dispatch it when ready.'
})

byId('workflow-mcp-dispatch').onclick = workflowMcpAction(async ({ path, active }) => {
  const { generation } = workflowMcp.receipt
  await request(`${path}/mcp-dispatch`, { generation })
  if (!active()) return
  clearWorkflowMcpApproval()
  message('Approved MCP step completed.')
})

byId('cancel-run').onclick = action(async () => {
  const id = state.run
  await request(`/api/runs/${id}/cancel`, {})
  await watch(id)
  message(`Run #${id} cancelled.`)
})
byId('replay-run').onclick = action(async () => {
  const { run, doc, revision } = state
  const authority = session
  const replay = await request(`/api/runs/${run}/replay`, {})
  if (state.run !== run || state.doc !== doc || state.revision !== revision || session !== authority || signingOut || state.opening) return
  await watch(replay.run_id)
  message(`Replay #${replay.run_id} submitted using revision ${replay.revision}.`)
})

byId('new').onclick = () => newDocument()
byId('workflow-name').oninput = markDirty
byId('fields').onchange = action(() => storeFields())
byId('condition-path').onchange = action(storePredicate)
byId('condition-literal').onchange = action(storePredicate)
byId('wait-duration').onchange = action(storeWait)
byId('batch-path').onchange = action(storeBatch)
byId('batch-size').onchange = action(storeBatch)
byId('call-target').onchange = action(({ target }) => {
  const selected = state.catalog.find(entry => entry.id === target.value)
  byId('call-revision').value = selected?.revision ?? ''
  byId('call-review-result').textContent = ''
  storeCall()
})
byId('call-revision').onchange = action(() => {
  byId('call-review-result').textContent = ''
  storeCall()
})
byId('call-review').onclick = action(async () => {
  storeCall()
  const node = selectedNode()
  if (node?.kind !== 'call') return
  const { workflow_id: workflow, revision } = node
  const compared = await readWorkflowApi(`/api/workflows/${workflow}?revision=${revision}`)
  if (selectedNode() !== node || byId('call-target').value !== workflow || Number(byId('call-revision').value) !== revision) return
  if (compared.workflow.schema_version < 5 || compared.workflow.schema_version > state.doc.schema_version) {
    throw new Error(`Select a pure target publication from IR v5 through v${state.doc.schema_version}.`)
  }
  byId('call-review-result').textContent = `${compared.workflow.name} · ${workflow} · Revision ${revision} · IR v${compared.workflow.schema_version}`
})
byId('condition-op').onchange = action(() => {
  const op = byId('condition-op').value
  byId('condition-literal-control').hidden = op === 'exists'
  byId('condition-literal').value = op === 'eq' ? 'true' : '0'
  storePredicate()
})
for (const id of ['mcp-node-text', 'mcp-node-limit']) {
  byId(id).oninput = () => {
    const node = selectedNode()
    if (node?.kind !== 'mcp_pure' || !workflowMcp.capability) return
    node.mcp.arguments = { text: byId('mcp-node-text').value, limit: byId('mcp-node-limit').valueAsNumber }
    markDirty()
  }
}
function edgeFrom(source, target, port, destination = 'main') {
  const edge = { from: source, to: target }
  if (state.doc.schema_version >= 3) {
    const parent = state.doc.nodes.find(node => node.id === source)
    if (parent?.kind === 'switch') edge.from_route = port ?? parent.routes[0].port
    else edge.from_port = parent?.kind === 'condition' ? port ?? 'true' : 'main'
  }
  if (state.doc.schema_version >= 5) edge.to_port = destination
  return edge
}

function replaceInput(node, port, source, sourcePort) {
  const index = state.doc.edges.findIndex(edge => edge.to === node.id && (edge.to_port ?? 'main') === port)
  if (source) {
    const next = edgeFrom(source, node.id, sourcePort, port)
    if (index < 0) state.doc.edges.push(next)
    else state.doc.edges[index] = next
  } else if (index >= 0) {
    state.doc.edges.splice(index, 1)
  }
  drawWires()
  markDirty()
}

byId('previous').onchange = action(({ target }) => {
  const node = selectedNode()
  if (!node || node.kind === 'manual' || !target.value || !Array.from(target.options).some(({ value }) => value === target.value)) {
    throw new Error('Select an available JSON output.')
  }
  storeInspector()
  replaceInput(node, 'main', target.value)
  renderInspector()
})
byId('source-port').onchange = action(({ target }) => {
  const incoming = state.doc.edges.find(edge => edge.to === state.selected)
  const source = state.doc.nodes.find(node => node.id === incoming?.from)
  if (!source || !outputPorts(source).includes(target.value)) return
  replaceInput(selectedNode(), 'main', source.id, target.value)
})
function addNode(config) {
  storeInspector()
  const parent = selectedNode() ?? state.doc.nodes[0]
  if (!parent) throw new Error('Add a manual trigger before connecting a node.')
  const previousVersion = state.doc.schema_version
  if (config.kind === 'wait' && previousVersion < 4) state.doc.schema_version = 4
  if (config.kind === 'join' && previousVersion < 5) state.doc.schema_version = 5
  if (config.kind === 'batch' && previousVersion < 6) state.doc.schema_version = 6
  if (config.kind === 'call' && previousVersion < 7) state.doc.schema_version = 7
  if (config.kind === 'transform' && previousVersion < 8) state.doc.schema_version = 8
  if (config.kind === 'switch') state.doc.schema_version = editorIr
  if (config.kind === 'condition' && previousVersion === 1) state.doc.schema_version = 3
  if (previousVersion === 1 && state.doc.schema_version >= 3) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: 'main' }))
  }
  if (previousVersion < 5 && state.doc.schema_version >= 5) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: 'main' }))
  }
  let count = state.doc.nodes.length
  while (state.doc.nodes.some((node) => node.id === `step-${count}`)) count++
  const previous = point(parent)
  const node = { id: `step-${count}`, ...config, position: { x: Math.min(previous.x + 210, 1100), y: previous.y + 70 } }
  state.doc.nodes.push(node)
  if (node.kind === 'mcp_pure') state.doc.schema_version = 2
  state.doc.edges.push(edgeFrom(parent.id, node.id, undefined, node.inputs?.[0]))
  state.selected = node.id
  markDirty()
  draw()
}
byId('add-draft-trigger').onclick = action(() => {
  if (!drafts.active() || state.doc.nodes.some(node => node.kind === 'manual')) return
  storeInspector()
  let id = 'trigger'
  for (let number = 2; state.doc.nodes.some(node => node.id === id); number++) id = `trigger-${number}`
  state.doc.nodes.push({ id, kind: 'manual', position: { x: 60, y: 105 } })
  state.selected = id
  markDirty()
  draw()
  graph.querySelector(`[data-node="${id}"]`).focus()
})
byId('add-node').onclick = action(() => addNode({ kind: 'set', fields: {} }))
byId('add-transform').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for transform expressions in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'transform', assignments: { result: { op: 'literal', value: null } } })
  byId('transform-assignments').focus()
})
byId('add-condition').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for conditions in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'condition', predicate: { op: 'exists', path: ['value'] } })
  byId('condition-path').focus()
})
byId('add-switch').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for Switch in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'switch', routes: [{ port: 'route-1', predicate: { op: 'exists', path: ['value'] } }],
    fallback_port: 'fallback' })
  byId('switch-rules').querySelector('input').focus()
})
byId('add-wait-node').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for timed workflows in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'wait', wait_ms: 1000 })
  byId('wait-duration').focus()
})
byId('add-join-node').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for workflows with named inputs in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'join', inputs: ['first', 'second'] })
  byId('join-port-0').focus()
})
byId('add-batch-node').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for workflows with batches in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'batch', item_path: ['items'], batch_size: 5 })
  byId('batch-path').focus()
})
byId('add-call-node').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for subworkflow calls in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  const targets = state.catalog.filter(entry => entry.id !== state.doc.id)
  const latestIr = Math.max(state.doc.schema_version, 7)
  const target = targets.find(entry => entry.schema_version >= 5 && entry.schema_version <= latestIr) ?? targets[0]
  if (!target) throw new Error('Publish a target workflow before adding a subworkflow call.')
  addNode({ kind: 'call', workflow_id: target.id, revision: target.revision })
  byId('call-target').focus()
})
byId('join-add-input').onclick = action(() => {
  storeJoinNames()
  const node = selectedNode()
  if (node?.kind !== 'join' || node.inputs.length >= 8) return
  let number = node.inputs.length + 1
  while (node.inputs.includes(`input-${number}`)) number++
  node.inputs.push(`input-${number}`)
  redrawJoin(node.inputs.length - 1)
})
byId('add-mcp-node').onclick = action(() => {
  if (drafts.active()) return
  if (!workflowMcp.capability || state.doc.schema_version >= 3 || state.doc.nodes.some((node) => node.kind === 'mcp_pure')) return
  const { tool, protocol, schema_sha256, fixture_sha256 } = workflowMcp.capability
  addNode({ kind: 'mcp_pure', mcp: { tool, protocol, schema_sha256, fixture_sha256, arguments: { text: '', limit: 16 } } })
  byId('mcp-node-text').focus()
})
byId('remove-node').onclick = action(() => {
  const node = selectedNode()
  if (!node || node.kind === 'manual') return
  const incoming = state.doc.edges.find((edge) => edge.to === node.id)
  state.doc.nodes = state.doc.nodes.filter((item) => item.id !== node.id)
  if (node.kind === 'mcp_pure') state.doc.schema_version = 1
  const edges = state.doc.edges.filter(edge => edge.to !== node.id)
  state.doc.edges = incoming && node.kind !== 'join'
    ? edges.map(edge => edge.from === node.id ? edgeFrom(incoming.from, edge.to, incoming.from_route ?? incoming.from_port, edge.to_port) : edge)
    : edges.filter(edge => edge.from !== node.id)
  state.selected = incoming?.from ?? state.doc.nodes.find(node => node.kind === 'manual').id
  markDirty()
  draw()
})
byId('save').onclick = action(() => drafts.active() ? drafts.save() : save())
function invalidatePartialLaunch() {
  if (!partial.review) return
  partial.pending?.abort()
  partial.pending = null
  partial.review = null
  byId('run-partial-confirm-input').textContent = ''
  byId('run-partial-feedback').textContent = ''
  renderPartialLaunch()
}

function partialRestriction() {
  if (state.doc.schema_version === 2) return 'Protected workflows require a full run.'
  const calls = new Set(state.doc.nodes.filter(node => node.kind === 'call').map(node => node.id))
  if (!calls.size) return ''
  const pending = [state.selected]
  const visited = new Set()
  while (pending.length) {
    const node = pending.pop()
    if (visited.has(node)) continue
    if (calls.has(node)) return 'This target depends on a subworkflow. Use a full run.'
    visited.add(node)
    for (const edge of state.doc.edges) if (edge.to === node) pending.push(edge.from)
  }
  return ''
}

function renderPartialLaunch() {
  const button = byId('run-partial-start')
  const available = session?.principal.role === 'operator' && Boolean(state.doc) && !signingOut
  const restriction = available ? partialRestriction() : ''
  button.hidden = !available
  button.disabled = !available || Boolean(partial.review || restriction || state.opening) || state.dirty || !state.revision || !state.selected
  byId('run-partial-needs-save').hidden = !available || Boolean(state.revision) && !state.dirty
  byId('run-partial-blocked').hidden = !restriction
  byId('run-partial-blocked').textContent = restriction
  byId('run-partial-confirmation').hidden = !available || !partial.review
  byId('run-partial-confirm').disabled = Boolean(partial.pending)
  byId('run-partial-confirm').textContent = partial.review?.uncertain ? 'Retry confirmed partial run' : 'Confirm partial run'
  byId('run-partial-dismiss').disabled = Boolean(partial.pending)
}

function decoratePartialNodes() {
  const scope = state.partialRun
  const visible = !state.dirty && scope?.workflow_id === state.doc?.id && scope?.revision === state.revision
  const members = visible ? new Set(scope.plan.nodes) : null
  for (const button of graph.children) {
    button.classList.toggle('outside-partial-run', Boolean(members && !members.has(button.dataset.node)))
  }
}

function renderPartialRun(run) {
  const scope = run?.partial
  state.partialRun = scope ? { ...scope, workflow_id: run.workflow_id, revision: run.revision } : null
  byId('run-partial-scope').hidden = !scope
  byId('effect-request').disabled = Boolean(scope || state.handlerRun || effectPending)
  byId('replay-run').textContent = scope ? 'Replay partial run' : 'Replay pinned revision'
  const nodes = byId('run-partial-nodes')
  const edges = byId('run-partial-edges')
  nodes.replaceChildren()
  edges.replaceChildren()
  if (scope) {
    byId('run-partial-target').textContent = scope.plan.target
    byId('run-partial-revision').textContent = String(run.revision)
    byId('run-partial-outcome').textContent = scope.target_state === 'skipped' ? 'Target skipped by a condition.' :
      `Target ${scope.target_state.replaceAll('_', ' ')}.`
    const states = new Map(run.steps.map(step => [step.node_id, step.state]))
    for (const id of scope.plan.nodes) {
      const item = document.createElement('li')
      item.textContent = `${id} · ${(states.get(id) ?? 'pending').replaceAll('_', ' ')}`
      nodes.append(item)
    }
    for (const connection of scope.plan.edges) {
      const item = document.createElement('li')
      item.textContent = `${connection.from} · ${connection.from_route ?? connection.from_port} → ${connection.to} · ${connection.to_port}`
      edges.append(item)
    }
    byId('run-partial-no-edges').hidden = scope.plan.edges.length > 0
  }
  decoratePartialNodes()
}

byId('node-controls').addEventListener('input', invalidatePartialLaunch)
byId('run-partial-start').onclick = action(() => {
  if (byId('run-partial-start').disabled) return
  storeInspector()
  if (state.dirty) return
  const { doc, revision } = state
  const target = selectedNode()?.id
  if (!target) return
  const sample = byId('input').value
  const input = object(sample, 'Run input', workflowJson)
  const body = JSON.stringify({ revision, target, input, idempotency_key: crypto.randomUUID() })
  partial.review = { doc, revision, target, sample, body, authority: session, uncertain: false }
  byId('run-partial-confirm-scope').textContent = `${doc.name} · Revision ${revision} · Target ${target}`
  byId('run-partial-confirm-input').textContent = sample
  renderPartialLaunch()
  byId('run-partial-confirm').focus()
})

byId('run-partial-dismiss').onclick = () => {
  invalidatePartialLaunch()
  byId('run-partial-start').focus()
}

byId('run-partial-confirm').onclick = action(async () => {
  const review = partial.review
  if (!review || partial.pending) return
  const active = () => partial.review === review && review.doc === state.doc && review.revision === state.revision &&
    review.target === state.selected && review.sample === byId('input').value && review.authority === session &&
    !state.dirty && !signingOut && !state.opening
  if (!active()) return invalidatePartialLaunch()
  const pending = new AbortController()
  partial.pending = pending
  const feedback = byId('run-partial-feedback')
  feedback.textContent = 'Submitting partial run…'
  renderPartialLaunch()
  let queued
  try {
    const response = await apiFetch(`/api/workflows/${encodeURIComponent(review.doc.id)}/partial-runs`, {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: review.body,
      signal: AbortSignal.any([pending.signal, AbortSignal.timeout(15_000)]),
    })
    if (!active()) return
    if (response.status >= 400 && response.status < 500) {
      const error = await response.json().catch(() => null)
      if (!active()) return
      invalidatePartialLaunch()
      message(error?.message ?? `Request failed (${response.status}).`, true)
      return
    }
    if (!response.ok) throw new Error('Partial run acknowledgement failed.')
    const acknowledgement = await response.json()
    if (!Number.isSafeInteger(acknowledgement?.run_id) || acknowledgement.run_id < 1 || acknowledgement.revision !== review.revision) {
      throw new Error('Invalid partial run acknowledgement.')
    }
    queued = acknowledgement
  } catch {
    if (!active()) return
    review.uncertain = true
    feedback.textContent = 'No confirmation received. Retry the same request or check run history.'
  } finally {
    if (active() && !queued) {
      partial.pending = null
      renderPartialLaunch()
    }
  }
  if (!active() || !queued) return
  try {
    await watch(queued.run_id, pending.signal)
    if (active()) message(`Partial run #${queued.run_id} submitted through ${review.target}.`)
  } catch {
    if (active()) message(`Partial run #${queued.run_id} was submitted. Open it in run history to retry viewing it.`, true)
  } finally {
    if (active()) invalidatePartialLaunch()
  }
})

byId('run').onclick = action(async () => {
  invalidatePartialLaunch()
  const button = byId('run')
  if (requestingRun) return
  const doc = state.doc
  const authority = session
  const active = () => state.doc === doc && session === authority && !signingOut && !state.opening
  requestingRun = true
  button.disabled = true
  try {
    const input = object(byId('input').value, 'Run input', workflowJson)
    if (drafts.active()) {
      if (!state.revision) return
    } else {
      await save()
    }
    if (!active()) return
    const queued = await request('/api/runs', { workflow_id: doc.id, revision: state.revision, input })
    if (!active()) return
    await watch(queued.run_id)
    if (active()) message(`Run #${queued.run_id} submitted.`)
  } finally {
    requestingRun = false
    button.disabled = false
    if (drafts.active()) drafts.render()
  }
})

function scope(id, optional = false) {
  const value = byId(id).value.trim()
  if (!value && optional) return null
  if (!/^[a-zA-Z0-9_-]{1,64}$/.test(value)) throw new Error('Use letters, numbers, underscores or hyphens for IDs.')
  return value
}

byId('agent-tool').onchange = () => {
  byId('tool-config').hidden = !byId('agent-tool').value
  byId('tool-argument').value = byId('agent-tool').value === 'math.sum' ? '[2,3]' : '"hello"'
}
function renderMemoryEditor() {
  const legacyLocal = !session && byId('agent-model').value === 'llama-local'
  byId('agent-profile').disabled = legacyLocal || memoryEditor.busy || session?.principal.role === 'profile'
  byId('memory-fields').disabled = legacyLocal || memoryEditor.busy
  byId('memory-retention-controls').hidden = !session
  byId('memory-expiry-control').hidden = !session || byId('memory-retention').value !== 'until'
  renderMemorySearch()
}

function renderMemorySearch() {
  byId('memory-search').hidden = !session
  byId('memory-search-mode-field').hidden = session?.principal.role !== 'profile'
  byId('memory-search-mode').disabled = memoryEditor.busy
  const results = byId('memory-search-results')
  results.hidden = !results.childElementCount
  results.setAttribute('aria-busy', String(Boolean(memorySearch.pending)))
  const busy = memoryEditor.busy || Boolean(memorySearch.pending)
  byId('memory-search-query').disabled = memoryEditor.busy
  byId('memory-search-submit').disabled = busy
  byId('memory-search-more').hidden = memorySearch.next === null
  byId('memory-search-more').disabled = busy
  for (const button of results.querySelectorAll('button')) button.disabled = busy
}

function semanticMemorySearch() {
  return session?.principal.role === 'profile' && byId('memory-search-mode').value === 'semantic'
}

function memorySearchStatus(count, semantic, indexState) {
  if (!semantic) return count ? `Showing ${count} matching ${count === 1 ? 'note' : 'notes'}.` : 'No matching notes.'
  const matches = count ? `Showing ${count} ${count === 1 ? 'note' : 'notes'} ranked by similarity.` : 'No indexed notes to show.'
  return indexState === 'indexing' ? `${matches} The semantic index is incomplete. Some notes may be missing.` : matches
}

function clearMemorySearch() {
  memorySearch.pending?.abort()
  memorySearch.pending = null
  memorySearch.next = null
  byId('memory-search-results').replaceChildren()
  byId('memory-search-status').textContent = ''
  renderMemorySearch()
}

function displayUtcTime(time, milliseconds, precise = false) {
  const date = new Date(milliseconds)
  if (Number.isSafeInteger(milliseconds) && Number.isFinite(date.getTime())) {
    time.dateTime = date.toISOString()
    time.textContent = precise ? time.dateTime.replace('T', ' ').replace('Z', ' UTC')
      : `${date.toLocaleString(undefined, { timeZone: 'UTC' })} UTC`
    return true
  }
  time.removeAttribute('datetime')
  time.textContent = ''
  return false
}

function showMemoryNote(note) {
  const time = byId('memory-stored-expiry')
  const timed = displayUtcTime(time, note?.expires_ms)
  byId('memory-value').value = note?.value ?? ''
  byId('memory-stored-policy').hidden = !note
  time.hidden = !timed
  byId('memory-stored-indefinite').hidden = timed
  byId('memory-retention').value = timed ? 'until' : 'keep'
  byId('memory-expiry').value = timed ? time.dateTime.slice(0, -1) : ''
  renderMemoryEditor()
}

function updateMemoryScope() {
  const profile = byId('agent-profile').value.trim()
  if (profile !== memoryEditor.profile) {
    memoryEditor.profile = profile
    byId('memory-search-query').value = ''
    clearMemorySearch()
  }
  const key = byId('memory-key').value.trim()
  const target = `Profile ${profile || '—'} · Memory ${key || '—'}`
  if (target !== memoryEditor.target) {
    memoryEditor.target = target
    byId('memory-scope').textContent = target
    showMemoryNote(null)
  }
}

byId('agent-profile').addEventListener('input', updateMemoryScope)
byId('memory-key').oninput = updateMemoryScope
byId('memory-retention').onchange = renderMemoryEditor

function memoryAction(operation, selectedKey) {
  return action(async (event) => {
    if (memoryEditor.busy || byId('memory-fields').disabled) return
    const profile = scope('agent-profile')
    if (selectedKey !== undefined) {
      byId('memory-key').value = selectedKey
      updateMemoryScope()
    }
    const key = scope('memory-key')
    const button = event.currentTarget
    const focused = document.activeElement === button
    memoryEditor.busy = true
    renderAgentSkills()
    try {
      await operation(`/api/memory/${profile}/${key}`, key, profile)
    } finally {
      memoryEditor.busy = false
      renderAgentSkills()
      if (focused && document.activeElement === document.body) button.focus()
    }
  })
}

async function loadMemory(path, key, profile) {
  try {
    showMemoryNote(await request(path, undefined, 'GET'))
    message(`Loaded memory ${key} for profile ${profile}.`)
  } catch (error) {
    if (error.cause?.error !== 'not_found') throw error
    showMemoryNote(null)
    message(`No active memory ${key} for profile ${profile}.`)
  }
}

byId('memory-load').onclick = memoryAction(loadMemory)

function memorySearchResult(note) {
  const item = document.createElement('li')
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = note.key
  button.onclick = memoryAction(loadMemory, note.key)
  const dates = document.createElement('div')
  dates.className = 'memory-search-dates'
  for (const [label, millis] of [['Updated ', note.updated_ms], ['Expires ', note.expires_ms]]) {
    const time = document.createElement('time')
    if (displayUtcTime(time, millis)) {
      const line = document.createElement('span')
      line.append(label, time)
      dates.append(line)
    }
  }
  item.append(button, dates)
  return item
}

async function searchMemory(more) {
  const semantic = semanticMemorySearch()
  if (!session || memoryEditor.busy || memorySearch.pending || (more && (semantic || memorySearch.next === null))) return
  const status = byId('memory-search-status')
  const queryField = byId('memory-search-query')
  const query = queryField.value
  const focus = document.activeElement
  if (!more) clearMemorySearch()
  const controller = new AbortController()
  memorySearch.pending = controller
  const results = byId('memory-search-results')
  let nextFocus = focus
  try {
    const profile = scope('agent-profile')
    if (new TextEncoder().encode(query).length > 256) throw new Error('Use at most 256 UTF-8 bytes for the search.')
    status.textContent = semantic ? 'Searching by similarity…' : 'Searching memory…'
    renderMemorySearch()
    const path = semantic ? '/api/memory-semantic-search' : '/api/memory-search'
    const page = await request(`${path}/${profile}`, {
      query, ...(more ? { after: memorySearch.next } : {}),
    }, 'POST', controller.signal)
    if (memorySearch.pending !== controller) return
    const entries = page.items.map(memorySearchResult)
    results.append(...entries)
    memorySearch.next = semantic ? null : page.next_after
    status.textContent = memorySearchStatus(results.childElementCount, semantic, page.index_state)
    nextFocus = entries[0]?.querySelector('button') ?? (more && memorySearch.next === null ? queryField : focus)
  } catch (error) {
    if (memorySearch.pending === controller) {
      status.textContent = semantic && error.cause?.error === 'semantic_unavailable'
        ? 'Semantic search is unavailable for this profile. Choose Literal text to search memory.'
        : error.message
    }
  } finally {
    if (memorySearch.pending === controller) {
      memorySearch.pending = null
      renderMemorySearch()
      if (document.activeElement === focus || document.activeElement === document.body) nextFocus?.focus()
    }
  }
}

byId('memory-search').onsubmit = (event) => {
  event.preventDefault()
  searchMemory(false)
}
byId('memory-search-query').oninput = clearMemorySearch
byId('memory-search-mode').onchange = clearMemorySearch
byId('memory-search-more').onclick = () => searchMemory(true)

byId('memory-save').onclick = memoryAction(async (path, key) => {
  const payload = { value: byId('memory-value').value }
  const mode = byId('memory-retention').value
  if (session && mode === 'until') {
    const date = byId('memory-expiry').value
    const expires_ms = date ? Date.parse(`${date}Z`) : NaN
    if (!Number.isSafeInteger(expires_ms)) throw new Error('Enter an expiry date and time in UTC.')
    payload.retention = { mode, expires_ms }
  } else if (session && mode === 'until_deleted') {
    payload.retention = { mode }
  }
  showMemoryNote(await request(path, payload, 'PUT'))
  message(`Saved memory ${key}.`)
})

function shareStatus(text) { byId('memory-share-status').textContent = text }

function renderShareControls() {
  const panel = byId('memory-share-panel')
  const busy = Boolean(memorySharing.pending)
  byId('memory-share-review').hidden = !memorySharing.review
  byId('memory-share-revoke').hidden = !memorySharing.revoke
  byId('memory-share-fields').disabled = busy
  for (const button of panel.querySelectorAll('button')) button.disabled = busy
  for (const button of panel.querySelectorAll('[data-use-shared]')) {
    button.hidden = !canUseSharedNote()
    button.disabled = busy || agentSending || agentSkill.busy
  }
  for (const direction of ['incoming', 'outgoing']) {
    byId(`memory-share-more-${direction}`).hidden = !memorySharing[direction]?.next_after
  }
}

function shareAction(operation) {
  return async (event) => {
    event?.preventDefault()
    if (!session?.memory_sharing || memorySharing.pending) return
    const focus = document.activeElement
    let next = focus
    const controller = new AbortController()
    memorySharing.pending = controller
    shareStatus('')
    renderShareControls()
    try {
      next = await operation(controller.signal) ?? focus
    } catch (error) {
      if (!controller.signal.aborted) shareStatus(error.message)
    } finally {
      memorySharing.pending = null
      renderShareControls()
      if (!controller.signal.aborted && (document.activeElement === focus || document.activeElement === document.body)) {
        next?.focus()
      }
    }
  }
}

function shareTime(expires) {
  const time = document.createElement('time')
  displayUtcTime(time, expires)
  return time
}

function grantPermission(usage) {
  return usage === 'read_and_local_turn' ? 'Read and permit local turns' : 'Read only'
}

function clearSharedReading() {
  byId('memory-share-reading').hidden = true
  byId('memory-share-value').textContent = ''
}

function shareEntry(direction, entry) {
  const incoming = direction === 'incoming'
  const share = incoming ? entry : entry.share
  const item = document.createElement('li')
  const button = document.createElement('button')
  button.type = 'button'
  const details = document.createElement('p')
  if (incoming) {
    button.textContent = `Open ${share.key} from ${share.owner}`
    button.onclick = shareAction(async (signal) => {
      clearSharedReading()
      const opened = await request(`${sharePath}/${share.id}`, undefined, 'GET', signal)
      if (signal.aborted) return
      byId('memory-share-reading').hidden = false
      byId('memory-share-reading-title').textContent = `${opened.share.key} · ${opened.share.owner}`
      const value = byId('memory-share-value')
      value.textContent = opened.value
      return value
    })
  } else {
    button.textContent = `Revoke access to ${share.key}`
    button.onclick = () => {
      memorySharing.revoke = entry
      byId('memory-share-revoke-scope').textContent = `${share.key} · ${entry.recipient} in ${entry.recipient_profile}`
      renderShareControls()
      byId('memory-share-revoke-confirm').focus()
    }
    details.append(`${entry.recipient} in ${entry.recipient_profile} · `)
  }
  details.append(`${grantPermission(share.usage)} · Expires `, shareTime(share.expires_ms))
  item.append(button, details)
  if (incoming && share.usage === 'read_and_local_turn') {
    const use = document.createElement('button')
    use.type = 'button'
    use.dataset.useShared = ''
    use.textContent = `Use ${share.key} from ${share.owner} in local turn`
    use.onclick = () => {
      if (!canUseSharedNote() || agentSending || memorySharing.pending) return
      if (share.expires_ms <= Date.now()) {
        shareStatus('This grant has expired. Refresh shares.')
        return
      }
      memorySharing.turn = share
      const details = byId('agent-shared-selection-details')
      details.replaceChildren(`${share.owner} / ${share.key} · Expires `, shareTime(share.expires_ms))
      renderAgentSkills()
      byId('agent-input').focus()
    }
    item.append(use)
  }
  return item
}

async function loadSharePage(direction, signal, more = false) {
  const after = more ? memorySharing[direction]?.next_after : null
  if (more && !after) return
  const path = direction === 'outgoing' ? `${sharePath}/outgoing` : sharePath
  const query = after ? `?after=${encodeURIComponent(after)}` : ''
  const page = await request(path + query, undefined, 'GET', signal)
  if (signal.aborted) return
  const list = byId(`memory-share-${direction}`)
  const items = page.items.map((entry) => shareEntry(direction, entry))
  if (!more) list.replaceChildren()
  list.append(...items)
  if (!list.childElementCount) {
    const empty = document.createElement('li')
    empty.textContent = direction === 'incoming' ? 'No received notes.' : 'No active sent grants.'
    list.append(empty)
  }
  memorySharing[direction] = page
  return items[0]?.querySelector('button') ?? byId('memory-share-refresh')
}

const refreshShareLists = shareAction(async (signal) => {
  clearSharedReading()
  memorySharing.turn = null
  renderAgentSkills()
  memorySharing.revoke = null
  await Promise.all([loadSharePage('incoming', signal), loadSharePage('outgoing', signal)])
  shareStatus('Shared memory refreshed.')
})

byId('memory-share-panel').ontoggle = () => {
  if (byId('memory-share-panel').open && !memorySharing.incoming) refreshShareLists()
}
byId('memory-share-refresh').onclick = refreshShareLists
for (const direction of ['incoming', 'outgoing']) {
  byId(`memory-share-more-${direction}`).onclick = shareAction((signal) => loadSharePage(direction, signal, true))
}

byId('memory-share-form').oninput = () => {
  memorySharing.review = null
  shareStatus('')
  renderShareControls()
}

byId('memory-share-form').onsubmit = shareAction(async (signal) => {
  memorySharing.review = null
  renderShareControls()
  const key = scope('memory-share-key')
  const recipient = scope('memory-share-recipient')
  const recipient_profile = scope('memory-share-destination')
  const usage = byId('memory-share-usage').value
  const expires_ms = Date.parse(`${byId('memory-share-expiry').value}Z`)
  if (!Number.isSafeInteger(expires_ms) || expires_ms <= Date.now()) throw new Error('Enter a future grant expiry in UTC.')
  if (recipient_profile === session.principal.profile) throw new Error('Choose a recipient in another profile.')
  const source = await request(`${sharePath}/source/${key}`, undefined, 'GET', signal)
  if (signal.aborted) return
  if (source.note.expires_ms && expires_ms > source.note.expires_ms) throw new Error('The grant must expire by the note deadline.')
  memorySharing.review = { key, revision: source.revision, recipient, recipient_profile, usage, expires_ms,
    request_key: crypto.randomUUID() }
  const fields = byId('memory-share-reviewed-fields')
  fields.replaceChildren()
  for (const [label, content] of [
    ['Source', `${session.principal.profile} / ${source.note.key}`], ['Revision', source.revision],
    ['Recipient', `${recipient} in ${recipient_profile}`], ['Permission', grantPermission(usage)],
    ['Grant expiry', shareTime(expires_ms)],
  ]) {
    const term = document.createElement('dt')
    term.textContent = label
    const value = document.createElement('dd')
    value.append(content)
    fields.append(term, value)
  }
  return byId('memory-share-confirm')
})

byId('memory-share-confirm').onclick = shareAction(async (signal) => {
  if (!memorySharing.review) return
  try {
    await request(sharePath, memorySharing.review, 'POST', signal)
  } catch (error) {
    if (error.cause?.error === 'conflict') memorySharing.review = null
    throw error
  }
  if (signal.aborted) return
  memorySharing.review = null
  shareStatus('Memory shared.')
  await loadSharePage('outgoing', signal)
  return byId('memory-share-refresh')
})

byId('memory-share-revoke-cancel').onclick = () => {
  memorySharing.revoke = null
  renderShareControls()
  byId('memory-share-refresh').focus()
}

byId('memory-share-revoke-confirm').onclick = shareAction(async (signal) => {
  const entry = memorySharing.revoke
  if (!entry) return
  await request(`${sharePath}/${entry.share.id}`, undefined, 'DELETE', signal)
  if (signal.aborted) return
  memorySharing.revoke = null
  shareStatus('Grant revoked.')
  await loadSharePage('outgoing', signal)
  return byId('memory-share-refresh')
})

function usesProfileInference() {
  return byId('agent-model').selectedOptions[0]?.dataset.transport === 'profile'
}

function allowsProfileModelContext() {
  return usesProfileInference() && byId('agent-model').selectedOptions[0].dataset.attachments === 'true'
}

function canUseSharedNote() {
  return Boolean(session?.memory_sharing && allowsProfileModelContext())
}

byId('agent-shared-selection-clear').onclick = () => {
  memorySharing.turn = null
  renderAgentSkills()
  byId('agent-input').focus()
}

function modelControls() {
  const local = byId('agent-model').value === 'llama-local'
  for (const id of ['agent-tool', 'tool-argument']) {
    byId(id).disabled = local
  }
  updateMemoryScope()
  renderAgentSkills()
}

function hasAgentSkillPanel() {
  return session?.principal.role === 'profile' &&
    (byId('agent-model').value === 'deterministic-local' || allowsProfileModelContext())
}

function skillCandidate() {
  const id = byId('agent-skill-choice').value
  return agentSkill.catalog.find(({ reference }) => reference.skill_id === id)
}

function renderAgentSkills() {
  const shared = Boolean(memorySharing.turn && canUseSharedNote())
  const enabled = hasAgentSkillPanel() && !shared
  const busy = agentSending || agentSkill.busy
  const picked = byId('agent-skill-choice').value
  byId('agent-skill-panel').hidden = !enabled
  byId('agent-skill-choice').disabled = busy
  byId('agent-skill-refresh').disabled = busy
  byId('agent-skill-review').disabled = busy || agentSkill.stale || !skillCandidate()
  byId('agent-skill-preview').hidden = !agentSkill.review
  byId('agent-skill-use').disabled = busy || !agentSkill.review || Boolean(agentSkill.selection)
  byId('agent-model').disabled = busy || memoryEditor.busy
  const profileModel = usesProfileInference()
  const profileContext = allowsProfileModelContext()
  renderMemoryEditor()
  renderShareControls()
  byId('agent-context-memory-control').hidden = !profileContext || shared
  byId('agent-context-memory-key').disabled = busy || !profileContext || shared
  byId('agent-shared-selection').hidden = !shared
  byId('agent-shared-selection-clear').disabled = busy
  byId('agent-session').disabled = (profileModel && busy) ||
    (byId('agent-model').value === 'llama-local' && !profileModel)
  byId('agent-model-receipt').hidden = !profileModel
  byId('agent-receipt-kind-field').hidden = !session?.memory_sharing
  byId('agent-receipt-kind').disabled = busy
  byId('agent-model-turn-key').disabled = busy
  byId('agent-model-turn-check').disabled = busy || !byId('agent-model-turn-key').value.trim()
  byId('agent-send').disabled = !byId('agent-model').value || busy ||
    (enabled && Boolean(picked) && !agentSkill.selection)
  const review = agentSkill.review
  byId('agent-skill-reviewed').textContent = review ? skillProvenance(review.selection) : ''
  byId('agent-skill-digest').textContent = review?.selection.reference.package_sha256 ?? ''
  byId('agent-skill-markdown').textContent = review?.markdown ?? ''
}

function skillProvenance({ reference, generation }) {
  return `${reference.skill_id} · Revision ${reference.revision} · Grant ${generation}`
}

function sameSkillReference(left, right) {
  return Boolean(left && right && left.skill_id === right.skill_id &&
    left.revision === right.revision && left.package_sha256 === right.package_sha256)
}

function clearReviewedSkill() {
  agentSkill.review = null
  agentSkill.selection = null
  agentSkill.stale = false
}

function staleAgentSkill() {
  clearReviewedSkill()
  agentSkill.stale = true
  byId('agent-skill-status').textContent = 'Skill access changed. Refresh skills and choose again.'
}

async function agentSkillAction(operation) {
  if (!hasAgentSkillPanel() || agentSkill.busy || agentSending) return
  agentSkill.busy = true
  renderAgentSkills()
  try {
    await operation()
  } finally {
    agentSkill.busy = false
    renderAgentSkills()
  }
}

async function loadAgentSkills() {
  const profile = encodeURIComponent(session.principal.profile)
  const choice = byId('agent-skill-choice')
  const needsChoice = Boolean(choice.value)
  agentSkill.catalog = await request(`/api/agents/${profile}/skills`)
  clearReviewedSkill()
  choice.replaceChildren(new Option('No skill', ''))
  for (const { title, reference } of agentSkill.catalog) {
    choice.add(new Option(`${title} · ${reference.skill_id} · r${reference.revision}`, reference.skill_id))
  }
  if (needsChoice) {
    const placeholder = new Option('Choose a skill or No skill', chooseSkillAgain)
    placeholder.disabled = true
    choice.add(placeholder, 0)
    choice.value = chooseSkillAgain
  }
  byId('agent-skill-status').textContent = agentSkill.catalog.length ? '' : 'No skills granted to this profile.'
}

byId('agent-skill-choice').onchange = () => {
  clearReviewedSkill()
  byId('agent-skill-status').textContent = ''
  renderAgentSkills()
}

byId('agent-skill-refresh').onclick = action(async () => {
  await agentSkillAction(loadAgentSkills)
  byId('agent-skill-choice').focus()
})
byId('agent-skill-review').onclick = action(async () => {
  const button = byId('agent-skill-review')
  const focused = document.activeElement === button
  await agentSkillAction(async () => {
    const entry = skillCandidate()
    if (!entry || agentSkill.stale) return
    const { reference, generation } = entry
    const profile = session.principal.profile
    const selection = { reference, generation }
    clearReviewedSkill()
    renderAgentSkills()
    byId('agent-skill-status').textContent = 'Loading reviewed revision…'
    try {
      const result = await request(`/api/agents/${encodeURIComponent(profile)}/skills/read`, selection)
      if (result.profile !== profile || !sameSkillReference(result.reference, reference) ||
          result.trust !== 'untrusted_skill_text' || typeof result.markdown !== 'string') {
        throw new Error('Skill revision could not be verified.')
      }
      agentSkill.review = { selection, markdown: result.markdown }
      byId('agent-skill-status').textContent = 'Review the text, then choose whether to use this revision.'
    } catch (error) {
      if (error.cause?.error === 'forbidden') staleAgentSkill()
      else byId('agent-skill-status').textContent = ''
      throw error
    }
  })
  if (focused && agentSkill.review && [document.body, button].includes(document.activeElement)) {
    byId('agent-skill-markdown').focus()
  }
})

byId('agent-skill-use').onclick = () => {
  if (agentSkill.busy || agentSending || !agentSkill.review) return
  agentSkill.selection = agentSkill.review.selection
  byId('agent-skill-status').textContent = 'Reviewed skill selected for local turns.'
  renderAgentSkills()
  byId('agent-input').focus()
}

function showRecordedSkill(selection) {
  byId('agent-skill-receipt').hidden = !selection
  byId('agent-skill-recorded').textContent = selection ? skillProvenance(selection) : ''
  byId('agent-skill-recorded-digest').textContent = selection?.reference.package_sha256 ?? ''
}

function renderSkillAdmin() {
  const { review, grant, busy } = skillAdmin
  const reference = review?.reference
  const published = Boolean(review?.published_by)
  for (const form of ['catalog', 'draft', 'inspect', 'grant']) {
    byId(`skill-admin-${form}-fields`).disabled = busy
  }
  byId('skill-admin-review').hidden = !review
  byId('skill-admin-reviewed').textContent = review ? `${review.title} · ${reference.skill_id} · r${reference.revision}` : ''
  byId('skill-admin-digest').textContent = reference?.package_sha256 ?? ''
  byId('skill-admin-source').textContent = review ? `${review.submitted_by} · ${review.source}` : ''
  byId('skill-admin-publication').textContent = published ? `Published by ${review.published_by}` : 'Draft'
  byId('skill-admin-markdown').textContent = review?.markdown ?? ''
  byId('skill-admin-publish').hidden = published
  byId('skill-admin-publish').disabled = busy || !review
  byId('skill-admin-access').hidden = !published
  byId('skill-admin-current').hidden = !grant
  byId('skill-admin-current-profile').textContent = grant?.profile ?? ''
  byId('skill-admin-generation').textContent = grant?.generation ?? ''
  byId('skill-admin-current-revision').textContent = grant?.reference ? `r${grant.reference.revision}` : 'No grant'
  byId('skill-admin-current-digest').textContent = grant?.reference?.package_sha256 ?? '—'
  byId('skill-admin-grant').disabled = busy || !grant || sameSkillReference(grant.reference, reference)
  byId('skill-admin-revoke').disabled = busy || !grant?.reference
}

async function skillAdminAction(operation, nextFocus, conflict) {
  if (session?.principal.role !== 'operator' || skillAdmin.busy) return
  skillAdmin.busy = true
  renderSkillAdmin()
  const status = byId('skill-admin-status')
  status.textContent = ''
  let completed = false
  try {
    status.textContent = await operation()
    completed = true
  } catch (error) {
    status.textContent = conflict && error.cause?.error === 'conflict' ? conflict : error.message
  } finally {
    skillAdmin.busy = false
    renderSkillAdmin()
  }
  if (completed && nextFocus) byId(nextFocus).focus()
}

function revisionNumber(id, minimum) {
  const value = byId(id).valueAsNumber
  if (!Number.isSafeInteger(value) || value < minimum) throw new Error('Enter a valid revision number.')
  return value
}

function rememberSkillReference(reference) {
  byId('skill-admin-saved-id').value = reference.skill_id
  byId('skill-admin-saved-revision').value = reference.revision
  byId('skill-admin-saved-digest').value = reference.package_sha256
}

async function inspectAdminSkill(reference) {
  const id = encodeURIComponent(reference.skill_id)
  const digest = encodeURIComponent(reference.package_sha256)
  const review = await request(`/api/skills/revisions/${id}/${reference.revision}?package_sha256=${digest}`)
  if (!sameSkillReference(review?.reference, reference) || typeof review.markdown !== 'string') {
    throw new Error('Skill revision could not be verified.')
  }
  skillAdmin.review = review
  return review.published_by ? 'Published revision loaded.' : 'Review the saved draft before publishing.'
}

function renderSkillRevisionCatalog() {
  const { page, cursors } = skillRevisionCatalog
  const list = byId('skill-admin-catalog-list')
  list.replaceChildren()
  for (const entry of page?.entries ?? []) {
    const { reference } = entry
    const item = document.createElement('li')
    const open = document.createElement('button')
    open.type = 'button'
    open.textContent = `${entry.title} · ${reference.skill_id} · r${reference.revision}`
    open.onclick = () => openAdminSkill(reference)
    const provenance = document.createElement('span')
    provenance.textContent = entry.published_by
      ? `Submitted by ${entry.submitted_by} · Published by ${entry.published_by}`
      : `Submitted by ${entry.submitted_by} · Draft`
    item.append(open, provenance)
    list.append(item)
  }
  byId('skill-admin-catalog-prev').disabled = cursors.length === 1
  byId('skill-admin-catalog-next').disabled = !page?.next_after
  byId('skill-admin-catalog-status').textContent = page?.entries.length
    ? `Page ${cursors.length} · ${page.entries.length} revisions`
    : page ? 'No revisions on this page.' : 'Refresh the catalog to view saved revisions.'
}

function loadSkillRevisionCatalog(cursors, focus = true) {
  return skillAdminAction(async () => {
    const after = cursors.at(-1)
    const query = after ? `?after=${encodeURIComponent(after)}` : ''
    const page = await request(`/api/skills/revisions${query}`)
    skillRevisionCatalog.page = page
    skillRevisionCatalog.cursors = cursors
    renderSkillRevisionCatalog()
    return ''
  }, focus ? 'skill-admin-catalog-list' : null)
}

byId('skill-admin-catalog').ontoggle = () => {
  if (byId('skill-admin-catalog').open && !skillRevisionCatalog.page) {
    return loadSkillRevisionCatalog([null], false)
  }
}
byId('skill-admin-catalog-refresh').onclick = () => loadSkillRevisionCatalog([null])
byId('skill-admin-catalog-prev').onclick = () => loadSkillRevisionCatalog(skillRevisionCatalog.cursors.slice(0, -1))
byId('skill-admin-catalog-next').onclick = () =>
  loadSkillRevisionCatalog([...skillRevisionCatalog.cursors, skillRevisionCatalog.page.next_after])

function openAdminSkill(reference) {
  return skillAdminAction(async () => {
    skillAdmin.review = null
    skillAdmin.grant = null
    renderSkillAdmin()
    rememberSkillReference(reference)
    return inspectAdminSkill(reference)
  }, 'skill-admin-markdown')
}

byId('skill-admin-draft').onsubmit = (event) => {
  event.preventDefault()
  return skillAdminAction(async () => {
    skillAdmin.review = null
    skillAdmin.grant = null
    renderSkillAdmin()
    const id = scope('skill-admin-id')
    const head = revisionNumber('skill-admin-head', 0)
    const reference = await request(`/api/skills/revisions?expected_head=${head}`, {
      manifest: { schema_version: 1, id, title: byId('skill-admin-title').value.trim() },
      markdown: byId('skill-admin-text').value,
    })
    skillRevisionCatalog.page = null
    skillRevisionCatalog.cursors = [null]
    renderSkillRevisionCatalog()
    rememberSkillReference(reference)
    byId('skill-admin-reopen').open = true
    return inspectAdminSkill(reference)
  }, 'skill-admin-markdown', 'The skill head changed. Verify the current head before creating another draft.')
}

byId('skill-admin-inspect').onsubmit = (event) => {
  event.preventDefault()
  return skillAdminAction(() => {
    skillAdmin.review = null
    skillAdmin.grant = null
    renderSkillAdmin()
    const digest = byId('skill-admin-saved-digest').value.trim()
    if (!/^[0-9a-f]{64}$/.test(digest)) throw new Error('Enter the 64-character package SHA-256.')
    return inspectAdminSkill({
      skill_id: scope('skill-admin-saved-id'),
      revision: revisionNumber('skill-admin-saved-revision', 1),
      package_sha256: digest,
    })
  }, 'skill-admin-markdown')
}

byId('skill-admin-publish').onclick = () => skillAdminAction(async () => {
  const review = skillAdmin.review
  if (!review || review.published_by) return ''
  const reference = review.reference
  skillAdmin.review = null
  const published = await request('/api/skills/publications', reference)
  if (!sameSkillReference(published, reference)) throw new Error('Publication could not be verified.')
  skillAdmin.review = { ...review, published_by: session.principal.id }
  const listed = skillRevisionCatalog.page?.entries.find((entry) => sameSkillReference(entry.reference, reference))
  if (listed) {
    listed.published_by = session.principal.id
    renderSkillRevisionCatalog()
  }
  return 'Revision published. Choose a profile to manage access.'
}, 'skill-admin-profile', 'Publication changed. Verify the current revision before publishing.')

function grantPath(profile, reference) {
  return `/api/skills/grants/${encodeURIComponent(profile)}/${encodeURIComponent(reference.skill_id)}`
}

byId('skill-admin-profile').oninput = () => {
  skillAdmin.grant = null
  byId('skill-admin-status').textContent = ''
  renderSkillAdmin()
}

byId('skill-admin-grant-form').onsubmit = (event) => {
  event.preventDefault()
  return skillAdminAction(async () => {
    skillAdmin.grant = null
    const review = skillAdmin.review
    if (!review?.published_by) return ''
    const profile = scope('skill-admin-profile')
    const grant = await request(grantPath(profile, review.reference))
    skillAdmin.grant = { ...grant, profile }
    return 'Current access loaded.'
  }, 'skill-admin-grant-meta')
}

function changeAdminGrant(operation) {
  return skillAdminAction(async () => {
    const { grant, review } = skillAdmin
    if (!grant || !review?.published_by) return ''
    const { profile, generation } = grant
    const { reference } = review
    const update = { operation, expected_generation: generation }
    if (operation === 'grant') {
      update.revision = reference.revision
      update.package_sha256 = reference.package_sha256
    }
    skillAdmin.grant = null
    const current = await request(grantPath(profile, reference), update, 'PUT')
    skillAdmin.grant = { ...current, profile }
    return operation === 'grant' ? 'Reviewed revision granted.' : 'Profile access revoked.'
  }, 'skill-admin-grant-meta', 'Profile access changed. Check current access before trying again.')
}

byId('skill-admin-grant').onclick = () => changeAdminGrant('grant')
byId('skill-admin-revoke').onclick = () => changeAdminGrant('revoke')

function profileModelPath(shared = false) {
  return `/api/agents/${scope('agent-profile')}/${scope('agent-session')}/${shared ? 'shared-model-turns' : 'model-turns'}`
}

function formatInferenceResult(text, usage) {
  return usage ? `${text}\n\n${JSON.stringify(usage)}` : text
}

function clearDelegation() {
  delegation?.controller.abort()
  clearTimeout(delegation?.timer)
  delegation = undefined
  byId('delegation-panel').hidden = true
  byId('delegation-tool').replaceChildren()
  byId('delegation-argument').value = ''
  for (const id of ['hint', 'reviewed-tool', 'manifest', 'preview', 'status', 'result', 'events']) {
    byId(`delegation-${id}`).replaceChildren()
  }
}

function renderDelegation(view) {
  const { review, receipt, busy } = view
  const running = receipt && ['queued', 'running'].includes(receipt.state)
  byId('delegation-review-details').hidden = !review
  byId('delegation-reviewed-tool').textContent = review?.tool ?? ''
  byId('delegation-manifest').textContent = review?.manifest_sha256 ?? ''
  byId('delegation-preview').textContent = review?.argument ?? ''
  for (const id of ['tool', 'argument', 'review']) byId(`delegation-${id}`).disabled = busy || Boolean(running)
  byId('delegation-approve').disabled = busy || Boolean(running)
  byId('delegation-receipt').hidden = !receipt
  byId('delegation-cancel').hidden = !running
  byId('delegation-cancel').disabled = busy
  byId('delegation-refresh').disabled = busy
  const result = byId('delegation-result')
  result.hidden = receipt?.result == null
  result.textContent = result.hidden ? '' : receipt.exactResult
  const status = byId('delegation-status')
  const label = receipt ? `Delegation #${receipt.id} · ${receipt.state}` : ''
  const text = view.message || label
  if (status.textContent !== text) status.textContent = text
}

function setDelegationTool(view) {
  const sum = byId('delegation-tool').value === 'math.sum'
  byId('delegation-hint').textContent = sum
    ? 'Enter up to 128 signed 64-bit integers as a JSON array.'
    : 'Enter a JSON string of up to 2,048 UTF-8 bytes.'
  byId('delegation-argument').value = sum ? '[2, 3]' : '"hello"'
  view.review = null
  view.message = ''
  renderDelegation(view)
}

async function openDelegation(path, key) {
  if (signingOut || session?.principal.role !== 'profile') return
  const base = `${path}/${key}/delegations`
  if (delegation?.base === base) return
  clearDelegation()
  const view = { base, controller: new AbortController(), catalog: [] }
  delegation = view
  try {
    const entries = await request(base, undefined, 'GET', view.controller.signal)
    if (delegation !== view) return
    view.catalog = entries.filter(entry => entry.descriptor.effect === 'pure' &&
      ['math.sum', 'text.uppercase'].includes(entry.tool))
    if (!view.catalog.length) return
    byId('delegation-tool').replaceChildren(...view.catalog.map(({ tool }) => new Option(tool, tool)))
    byId('delegation-panel').hidden = false
    setDelegationTool(view)
  } catch {
    // The scoped catalog requires an opted-in profile and a turn from this login.
    if (delegation === view) clearDelegation()
  }
}

function reviewedArgument(tool, source) {
  const value = JSON.parse(source)
  if (tool === 'text.uppercase') {
    if (typeof value === 'string' && new TextEncoder().encode(value).length <= 2048) return JSON.stringify(value)
    throw new Error('Enter a JSON string up to 2,048 UTF-8 bytes.')
  }
  // JSON.parse validates the grammar. Keep the original integer digits beyond JS's safe range.
  if (Array.isArray(value) && value.length <= 128) {
    const integers = source.trim().slice(1, -1).split(',').map(item => item.trim())
    const bound = 2n ** 63n
    if (!value.length || integers.every(item => /^-?\d+$/.test(item) && BigInt(item) >= -bound && BigInt(item) < bound)) {
      return value.length ? `[${integers.join(', ')}]` : '[]'
    }
  }
  throw new Error('Enter a JSON array of up to 128 signed 64-bit integers.')
}

byId('delegation-tool').onchange = () => setDelegationTool(delegation)
byId('delegation-argument').oninput = () => {
  delegation.review = null
  delegation.message = ''
  renderDelegation(delegation)
}
byId('delegation-review').onclick = () => {
  const view = delegation
  const entry = view.catalog.find(({ tool }) => tool === byId('delegation-tool').value)
  try {
    const argument = reviewedArgument(entry.tool, byId('delegation-argument').value)
    view.review = { tool: entry.tool, manifest_sha256: entry.manifest_sha256,
      argument, request_key: crypto.randomUUID() }
    view.message = ''
    renderDelegation(view)
    byId('delegation-approve').focus()
  } catch (error) {
    view.review = null
    view.message = error instanceof SyntaxError ? 'Enter a valid JSON argument.' : error.message
    renderDelegation(view)
  }
}

async function delegationReceipt(view, path, options) {
  const response = await apiFetch(path, { ...options, signal: view.controller.signal })
  const text = await response.text()
  // The receipt has a scalar result. Preserve its decimal representation before JSON rounds i64.
  const receipt = JSON.parse(text, (key, value, context) => {
    if (key !== 'result' || typeof value !== 'number') return value
    if (context) return context.source
    if (!Number.isSafeInteger(value)) throw new Error('This browser cannot display the full integer result.')
    return value
  })
  if (!response.ok) throw new Error(receipt.message ?? `Delegation request failed (${response.status}).`)
  receipt.exactResult = typeof receipt.result === 'string' ? receipt.result : JSON.stringify(receipt.result)
  return receipt
}

async function updateDelegation(view, operation, focus = false) {
  if (!view || view.busy) return
  clearTimeout(view.timer)
  view.busy = true
  view.message = ''
  renderDelegation(view)
  try {
    const receipt = await operation(view)
    if (delegation !== view) return
    const events = await request(`${view.base}/${receipt.id}/events`, undefined, 'GET', view.controller.signal)
    if (delegation !== view) return
    view.receipt = receipt
    if (receipt.request_key === view.review?.request_key) view.review = null
    byId('delegation-events').replaceChildren(...events.map(event => {
      const item = document.createElement('li')
      item.textContent = event.kind.replaceAll('_', ' ')
      return item
    }))
    if (['queued', 'running'].includes(receipt.state)) {
      view.timer = setTimeout(() => refreshDelegation(view), 500)
    }
  } catch (error) {
    if (delegation !== view) return
    if (view.receipt) view.receipt.result = null
    view.message = error.message
  } finally {
    if (delegation === view) {
      view.busy = false
      renderDelegation(view)
      if (focus && view.receipt) byId('delegation-refresh').focus()
    }
  }
}

function refreshDelegation(view, cancel = false) {
  return updateDelegation(view, () => delegationReceipt(view,
    `${view.base}/${view.receipt.id}${cancel ? '/cancel' : ''}`,
    { method: cancel ? 'POST' : 'GET' }), cancel)
}

byId('delegation-approve').onclick = () => updateDelegation(delegation, view => {
  const { argument, ...approval } = view.review
  const metadata = JSON.stringify({ ...approval, approved: true })
  return delegationReceipt(view, view.base, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: `${metadata.slice(0, -1)},"argument":${argument}}`,
  })
}, true)
byId('delegation-refresh').onclick = () => refreshDelegation(delegation)
byId('delegation-cancel').onclick = () => refreshDelegation(delegation, true)

function showModelTurn(turn) {
  const label = { running: 'Running', succeeded: 'Saved', cancelled: 'Cancelled',
    failed: 'Failed', interrupted: 'Interrupted' }[turn.state]
  byId('agent-model-turn-state').textContent = `Turn #${turn.id} · ${label}`
  byId('agent-result').textContent = turn.result ? formatInferenceResult(turn.result.text, turn.result.usage) : ''
  showRecordedSkill(turn.context?.skill)
  showRecordedMemory(turn.context?.memory)
  byId('agent-shared-receipt').hidden = true
  if (turn.state === 'succeeded') openDelegation(profileModelPath(), turn.request_key)
  message(turn.state === 'succeeded' ? 'Local inference completed.' : `Model turn: ${label.toLowerCase()}.`)
}

function showSharedModelTurn(turn, keepLiveText = false) {
  const label = { running: 'Running', succeeded: 'Completed', cancelled: 'Cancelled',
    failed: 'Failed', interrupted: 'Interrupted' }[turn.state]
  const source = turn.provenance
  byId('agent-model-turn-state').textContent = `Shared turn #${turn.id} · ${label}`
  if (!keepLiveText) byId('agent-result').textContent = ''
  showRecordedSkill(null)
  showRecordedMemory(null)
  byId('agent-shared-recorded').textContent = `${source.owner} / ${source.key}`
  byId('agent-shared-recorded-revision').textContent = source.revision
  byId('agent-shared-recorded-grant').textContent = source.grant_id
  displayUtcTime(byId('agent-shared-recorded-deadline'), turn.deadline_ms)
  byId('agent-shared-recorded-outcome').textContent = turn.completion?.finish ?? turn.reason ?? label
  const usage = turn.completion?.usage
  byId('agent-shared-recorded-usage').textContent = usage
    ? `${usage.prompt_tokens ?? '—'} input · ${usage.completion_tokens ?? '—'} output`
    : 'Unavailable'
  byId('agent-shared-receipt').hidden = false
  message(keepLiveText ? 'Local inference completed.' : 'Shared turn receipt loaded.')
}

function showRecordedMemory(memory) {
  const time = byId('agent-memory-recorded-time')
  const expires = displayUtcTime(byId('agent-memory-recorded-expiry'), memory?.expires_ms)
  byId('agent-memory-receipt').hidden = !memory
  byId('agent-memory-recorded').textContent = memory?.key ?? ''
  byId('agent-memory-expiry-label').hidden = !expires
  byId('agent-memory-expiry-value').hidden = !expires
  if (memory) {
    const updated = new Date(memory.updated_ms)
    time.dateTime = updated.toISOString()
    time.textContent = updated.toLocaleString()
  } else {
    time.removeAttribute('datetime')
    time.textContent = ''
  }
}

function clearModelTurnOutput() {
  clearDelegation()
  byId('agent-model-turn-state').textContent = ''
  byId('agent-result').textContent = ''
  showRecordedSkill(null)
  showRecordedMemory(null)
  byId('agent-shared-receipt').hidden = true
}

byId('agent-model-turn-key').oninput = () => {
  clearModelTurnOutput()
  renderAgentSkills()
}
byId('agent-receipt-kind').onchange = clearModelTurnOutput
byId('agent-session').oninput = () => {
  if (!usesProfileInference()) return
  byId('agent-model-turn-key').value = ''
  clearModelTurnOutput()
  renderAgentSkills()
}
byId('agent-model-turn-check').onclick = action(async () => {
  if (!usesProfileInference() || agentSending) return
  const key = scope('agent-model-turn-key')
  const shared = Boolean(session?.memory_sharing && byId('agent-receipt-kind').value === 'shared')
  clearDelegation()
  agentSending = true
  renderAgentSkills()
  try {
    const turn = await request(`${profileModelPath(shared)}/${key}`, undefined, 'GET')
    if (shared) showSharedModelTurn(turn)
    else showModelTurn(turn)
  } finally {
    agentSending = false
    renderAgentSkills()
  }
})

async function infer(prompt, focusCancel, skill, sharedNote) {
  clearDelegation()
  const profile = usesProfileInference()
  const shared = Boolean(sharedNote)
  if (shared && (!canUseSharedNote() || sharedNote.expires_ms <= Date.now())) {
    throw new Error('The selected grant is unavailable. Refresh shares before trying again.')
  }
  const path = profile ? profileModelPath(shared) : '/api/inference'
  const turnState = byId('agent-model-turn-state')
  const memory = !shared && allowsProfileModelContext() ? scope('agent-context-memory-key', true) : null
  const payload = profile ? {
    request_key: crypto.randomUUID(), input: prompt,
    ...(shared ? { grant_id: sharedNote.id } : {
      ...(memory ? { recall_key: memory } : {}), ...(skill ? { skill } : {}),
    }),
  } : { prompt }
  if (profile) {
    byId('agent-receipt-kind').value = shared ? 'shared' : 'private'
    byId('agent-model-turn-key').value = payload.request_key
    turnState.textContent = 'Starting…'
  }
  const controller = new AbortController()
  inference = controller
  const cancel = byId('agent-cancel')
  cancel.hidden = false
  if (focusCancel) cancel.focus()
  const output = byId('agent-result')
  output.textContent = ''
  let turnId
  try {
    const response = await apiFetch(path, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload), signal: controller.signal,
    })
    if (!response.ok) {
      const detail = await response.json().catch(() => null)
      if (profile && response.status >= 400 && response.status < 500) {
        byId('agent-model-turn-key').value = ''
      }
      throw new Error(detail?.message ?? `Local inference request failed (${response.status}).`, { cause: detail })
    }
    if (profile && response.status === 200) {
      const { turn } = await response.json()
      if (shared) showSharedModelTurn(turn)
      else showModelTurn(turn)
      return
    }
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader()
    let buffer = ''
    let terminal
    try {
      for (;;) {
        const { value, done } = await reader.read()
        if (done) break
        buffer += value
        const lines = buffer.split('\n')
        buffer = lines.pop()
        for (const line of lines) {
          const event = JSON.parse(line)
          if (event.type === 'started') {
            turnId = event.turn_id
            turnState.textContent = `Turn #${turnId} · Running`
          }
          if (event.type === 'text') output.textContent += event.text
          if (event.type === 'error') throw new Error(event.message, { cause: event })
          if (event.type === 'finished') terminal = event
        }
      }
      if (!terminal) throw new Error('Local stream closed before completion.')
      output.textContent = formatInferenceResult(output.textContent, terminal.usage)
      if (profile) turnState.textContent = shared ? `Shared turn #${turnId} · Completed` : `Turn #${turnId} · Saved`
      if (profile && !shared && !controller.signal.aborted) {
        openDelegation(path, payload.request_key)
      }
      message('Local inference completed.')
      if (profile && (shared || skill || memory)) {
        try {
          const receipt = await apiFetch(`${path}/${payload.request_key}`, { signal: controller.signal })
          if (!receipt.ok) throw new Error('Receipt unavailable')
          const turn = await receipt.json()
          if (shared) showSharedModelTurn(turn, true)
          else showModelTurn(turn)
        } catch {
          message('Local inference completed. Check turn for context provenance.')
        }
      }
    } finally {
      await reader.cancel()
    }
  } catch (error) {
    if (profile) {
      output.textContent = ''
      if (!byId('agent-model-turn-key').value) turnState.textContent = 'Turn was not admitted.'
      else if (controller.signal.aborted) turnState.textContent = 'Cancellation requested. Check the saved state.'
      else if (turnId && error.cause?.type === 'error' && error.cause.code !== 'storage') {
        turnState.textContent = `Turn #${turnId} · Failed`
      } else turnState.textContent = 'Stream ended. Check the saved state.'
    }
    if (!controller.signal.aborted) throw error
    message('Local prompt cancelled.')
  } finally {
    inference = undefined
    if (document.activeElement === cancel) byId('agent-input').focus()
    cancel.hidden = true
  }
}

byId('agent-model').onchange = () => {
  memorySharing.turn = null
  byId('agent-memory-editor').open = byId('agent-model').value !== 'llama-local'
  byId('agent-skill-choice').value = ''
  byId('agent-context-memory-key').value = ''
  clearReviewedSkill()
  byId('agent-skill-status').textContent = ''
  clearModelTurnOutput()
  modelControls()
}
byId('agent-cancel').onclick = () => inference?.abort()
byId('agent-send').onclick = action(async () => {
  const button = byId('agent-send')
  if (button.disabled) return
  const focused = document.activeElement === button
  agentSending = true
  renderAgentSkills()
  const shared = memorySharing.turn
  const skill = !shared && hasAgentSkillPanel() ? agentSkill.selection : null
  try {
    if (byId('agent-model').value === 'llama-local') {
      clearModelTurnOutput()
      await infer(byId('agent-input').value, focused, skill, shared)
      return
    }
    const id = byId('agent-tool').value
    let tool = null
    if (id) {
      try {
        tool = { id, argument: JSON.parse(byId('tool-argument').value) }
      } catch {
        throw new Error('Tool argument must be valid JSON.')
      }
    }
    const turn = await request(`/api/agents/${scope('agent-profile')}/${scope('agent-session')}/turns`, {
      request_key: crypto.randomUUID(), input: byId('agent-input').value,
      recall_key: scope('memory-key', true), tool,
      ...(skill ? { skill } : {}),
    })
    byId('agent-result').textContent = JSON.stringify({
      profile: turn.profile, session: turn.session, ...turn.reply,
    }, null, 2)
    showRecordedSkill(turn.skill)
    byId('effect-turn').value = turn.id
    message(`Recorded turn #${turn.id}.`)
  } catch (error) {
    if (skill && error.cause?.error === 'forbidden') staleAgentSkill()
    throw error
  } finally {
    if (shared) memorySharing.turn = null
    agentSending = false
    renderAgentSkills()
  }
})

function showEffect(record) {
  effect = record
  byId('effect-result').textContent = JSON.stringify(record, null, 2)
  const waiting = record.state === 'awaiting_approval'
  byId('effect-approve').hidden = !waiting
  byId('effect-deny').hidden = !waiting
  byId('effect-refresh').hidden = false
}

byId('effect-request').onclick = action(async () => {
  if (state.partialRun || state.handlerRun || effectPending) return
  const button = byId('effect-request')
  const run_id = byId('effect-run').valueAsNumber
  const turn_id = byId('effect-turn').valueAsNumber
  const reservation = scope('effect-reservation')
  if (![run_id, turn_id].every((id) => Number.isSafeInteger(id) && id > 0)) {
    throw new Error('Enter valid run and turn IDs.')
  }
  const previous = effectRequest
  const request_key = previous?.run_id === run_id && previous?.turn_id === turn_id &&
    previous?.reservation === reservation ? previous.request_key : crypto.randomUUID()
  effectRequest = { run_id, turn_id, reservation, request_key }
  effectPending = true
  button.disabled = true
  try {
    showEffect(await request('/api/effects', effectRequest))
    effectRequest = undefined
  } finally {
    effectPending = false
    button.disabled = Boolean(state.partialRun || state.handlerRun)
  }
})
byId('effect-approve').onclick = action(async () => showEffect(await request(`/api/effects/${effect.id}/approve`, {})))
byId('effect-deny').onclick = action(async () => showEffect(await request(`/api/effects/${effect.id}/cancel`, {})))
byId('effect-refresh').onclick = action(async () => showEffect(await request(`/api/effects/${effect.id}`)))

async function loadAgentCatalog(profileOnly) {
  const [models, tools, effects] = await Promise.all([
    request('/api/models'), request('/api/tools'), profileOnly ? { enabled: false } : request('/api/effects'),
  ])
  for (const model of models) {
    const option = new Option(model.id, model.id)
    if (model.turn_transport) option.dataset.transport = model.turn_transport
    if (model.context_attachments === true) option.dataset.attachments = 'true'
    byId('agent-model').add(option)
  }
  for (const tool of tools) byId('agent-tool').add(new Option(tool.id, tool.id))
  byId('effect-panel').hidden = !effects.enabled
  modelControls()
}

async function loadMcpCatalog() {
  if (session?.principal.role !== 'operator') return
  const snapshot = await request('/api/mcp/catalog')
  if (!snapshot) return
  const { catalog, sha256 } = snapshot
  byId('mcp-peer').textContent = catalog.peer
  byId('mcp-protocol').textContent = catalog.protocol
  byId('mcp-denied').textContent = String(catalog.denied)
  byId('mcp-sha').textContent = sha256
  const tools = byId('mcp-tools')
  tools.replaceChildren()
  for (const tool of catalog.tools) {
    const row = document.createElement('li')
    const name = document.createElement('strong')
    name.textContent = tool.name
    const digest = document.createElement('code')
    digest.textContent = tool.schema_sha256
    row.append(name, digest)
    tools.append(row)
  }
  byId('mcp-catalog').hidden = false
}

function refreshPreviewPanel() {
  const { arguments: reviewed, receipt, busy, attempted } = mcpPreview
  const remaining = mcpPreview.deadline - performance.now()
  const expired = receipt && remaining <= 0
  const unused = receipt && receipt.consumed_ms === null
  byId('mcp-preview-fields').disabled = Boolean(busy || receipt)
  byId('mcp-preview-review').hidden = !reviewed
  byId('mcp-preview-args').textContent = reviewed ? JSON.stringify(reviewed, null, 2) : ''
  byId('mcp-preview-approve').hidden = Boolean(receipt)
  byId('mcp-preview-approve').disabled = Boolean(busy) || !reviewed
  byId('mcp-preview-receipt').hidden = !receipt
  byId('mcp-preview-id').textContent = receipt?.id ?? ''
  byId('mcp-preview-digest').textContent = receipt?.arguments_sha256 ?? ''
  const expires = byId('mcp-preview-expires')
  expires.dateTime = receipt ? new Date(receipt.expires_ms).toISOString() : ''
  expires.textContent = receipt ? new Date(receipt.expires_ms).toLocaleString() : ''
  byId('mcp-preview-run').disabled = Boolean(busy || attempted || expired || !unused)
  byId('mcp-preview-refresh').disabled = Boolean(busy) || !receipt
  byId('mcp-preview-reset').disabled = Boolean(busy)

  let status = ''
  if (receipt) {
    if (receipt.outcome === 'confirmed') status = 'Fixture call confirmed.'
    else if (receipt.outcome === 'failed') status = 'Fixture call failed. Approval consumed.'
    else if (receipt.consumed_ms !== null) status = 'Approval consumed. Outcome pending.'
    else if (expired) status = 'Approval expired.'
    else if (attempted) status = 'Invocation requested. Refresh the receipt to check its state.'
    else status = 'Approved. Ready to run once.'
  }
  byId('mcp-preview-status').textContent = busy || status

  clearTimeout(mcpPreview.timer)
  if (unused && !expired) {
    mcpPreview.timer = setTimeout(refreshPreviewPanel, remaining + 1)
  }
}

async function previewAction(status, operation) {
  if (mcpPreview.busy) return
  mcpPreview.busy = status
  refreshPreviewPanel()
  try {
    await operation()
  } finally {
    mcpPreview.busy = ''
    refreshPreviewPanel()
  }
}

byId('mcp-preview-form').oninput = () => {
  if (mcpPreview.receipt || mcpPreview.busy) return
  mcpPreview.arguments = null
  refreshPreviewPanel()
}
byId('mcp-preview-form').onsubmit = action((event) => {
  event.preventDefault()
  const { fixture, receipt, busy } = mcpPreview
  if (!fixture || receipt || busy) return
  const text = byId('mcp-preview-text').value
  const limit = byId('mcp-preview-limit').valueAsNumber
  if (!text || [...text].length > fixture.max_text_chars) {
    throw new Error(`Enter between 1 and ${fixture.max_text_chars} characters.`)
  }
  if (!Number.isInteger(limit) || limit < 1 || limit > fixture.max_limit) {
    throw new Error(`Enter a whole-number limit from 1 to ${fixture.max_limit}.`)
  }
  mcpPreview.arguments = { text, limit }
  refreshPreviewPanel()
})
byId('mcp-preview-approve').onclick = action(async () => {
  const { fixture, arguments: reviewed, receipt } = mcpPreview
  if (!fixture || !reviewed || receipt) return
  await previewAction('Approving fixture call…', async () => {
    const started = performance.now()
    const approved = await request('/api/mcp/pure/approvals', {
      tool: fixture.tool, schema_sha256: fixture.schema_sha256, arguments: reviewed,
    })
    mcpPreview.receipt = approved
    mcpPreview.deadline = started + approved.expires_ms - approved.approved_ms
  })
})
byId('mcp-preview-run').onclick = action(async () => {
  const { arguments: reviewed, receipt, attempted } = mcpPreview
  if (!reviewed || !receipt || attempted || receipt.consumed_ms !== null || performance.now() >= mcpPreview.deadline) return
  await previewAction('Running approved fixture…', async () => {
    mcpPreview.attempted = true
    try {
      const response = await request(`/api/mcp/pure/approvals/${receipt.id}/invoke`, reviewed)
      mcpPreview.receipt = response.receipt
      const result = byId('mcp-preview-result')
      result.textContent = JSON.stringify(response.result, null, 2)
      result.hidden = false
    } catch (error) {
      if (error.cause?.receipt) mcpPreview.receipt = error.cause.receipt
      throw error
    }
  })
})
byId('mcp-preview-refresh').onclick = action(async () => {
  const { receipt } = mcpPreview
  if (!receipt) return
  await previewAction('Refreshing receipt…', async () => {
    mcpPreview.receipt = await request(`/api/mcp/pure/approvals/${receipt.id}`)
    if (mcpPreview.receipt.consumed_ms === null) mcpPreview.attempted = false
  })
})
byId('mcp-preview-reset').onclick = () => {
  if (mcpPreview.busy) return
  mcpPreview.arguments = null
  mcpPreview.receipt = null
  mcpPreview.attempted = false
  byId('mcp-preview-result').hidden = true
  byId('mcp-preview-result').textContent = ''
  refreshPreviewPanel()
  byId('mcp-preview-text').focus()
}

async function loadMcpPreview() {
  if (session?.principal.role !== 'operator') return
  const fixture = await request('/api/mcp/pure')
  if (!fixture) return
  mcpPreview.fixture = fixture
  byId('mcp-preview-tool').textContent = fixture.tool
  byId('mcp-preview-schema').textContent = fixture.schema_sha256
  byId('mcp-preview-limit').max = fixture.max_limit
  byId('mcp-preview').hidden = false
  refreshPreviewPanel()
}

async function startWorkspace() {
  const profileOnly = session?.principal.role === 'profile'
  byId('memory-search-mode').value = 'literal'
  byId('signin').hidden = true
  byId('sign-out').hidden = !session
  byId('memory-share-panel').hidden = !session?.memory_sharing
  if (profileOnly) {
    byId('workspace').dataset.role = 'profile'
    document.querySelector('.workbench').hidden = true
    document.querySelector('.library').hidden = true
    byId('node-controls').hidden = true
    byId('agent-profile').value = session.principal.profile
    goals.attach(session.principal.profile)
    kanban.attach(session.principal.profile)
    routines.attach(session.principal.profile)
    byId('memory-share-profile').textContent = `Profile ${session.principal.profile}`
    message(`Signed in to profile ${session.principal.profile}.`)
  } else {
    if (session?.principal.role === 'operator') {
      schedules.attach()
      webhooks.attach()
      portability.attach()
      retention.attach()
      failureHandlers.attach()
      byId('skill-admin').hidden = false
      renderSkillAdmin()
      workflowMcp.capability = await request('/api/mcp/workflow')
    }
    const saved = await listWorkflows()
    const editable = saved.find(entry => entry.schema_version <= editorIr && (entry.schema_version < 3 || exactNumbers))
    if (editable) await openWorkflow(editable.id)
    else newDocument()
  }
  byId('workflow-actions').hidden = profileOnly
  byId('workspace').hidden = false
  await loadAgentCatalog(profileOnly)
  if (profileOnly) await agentSkillAction(loadAgentSkills)
  await Promise.all([loadMcpCatalog(), loadMcpPreview()])
}

byId('signin-form').onsubmit = action(async (event) => {
  event.preventDefault()
  const button = byId('sign-in')
  button.disabled = true
  try {
    session = await request('/api/session', {
      id: byId('operator-id').value.trim(), token: byId('operator-token').value,
    })
    await startWorkspace()
  } finally {
    byId('operator-token').value = ''
    button.disabled = false
  }
})

byId('sign-out').onclick = action(async () => {
  signingOut = true
  drafts.render()
  resetInspection()
  invalidatePartialLaunch()
  renderPartialLaunch()
  goals.reset()
  kanban.reset()
  routines.reset()
  schedules.reset()
  webhooks.reset()
  portability.reset()
  retention.reset()
  failureHandlers.reset()
  stopStream()
  inference?.abort()
  clearMemorySearch()
  clearDelegation()
  memorySharing.pending?.abort()
  clearSharedReading()
  try {
    await request('/api/session', undefined, 'DELETE')
    location.reload()
  } catch (error) {
    signingOut = false
    drafts.render()
    renderPartialLaunch()
    if (session?.principal.role === 'profile') {
      goals.attach(session.principal.profile)
      kanban.attach(session.principal.profile)
      routines.attach(session.principal.profile)
    }
    if (session?.principal.role === 'operator') {
      schedules.attach()
      webhooks.attach()
      portability.attach()
      retention.attach()
      failureHandlers.attach()
      failureHandlers.publication(state.doc, state.dirty ? null : state.revision)
    }
    throw error
  }
})

try {
  const { required } = await request('/api/session')
  if (required) {
    byId('signin').hidden = false
    byId('workflow-actions').hidden = true
    message('Sign in to open the local workspace.')
  } else {
    await startWorkspace()
  }
} catch (error) {
  message(error.message, true)
}
