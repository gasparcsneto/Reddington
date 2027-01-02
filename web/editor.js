import { profileGoals } from './profile-goals.js'
import { profileKanban } from './profile-kanban.js'
import { profileRoutines } from './profile-routines.js'
import { workflowSchedules } from './workflow-schedules.js'
import { workflowWebhooks } from './workflow-webhooks.js'
import { modelProviders } from './model-providers.js'
import { visualExplorer } from './visual-explorer.js'
import { studioViews } from './studio-views.js'
import { agentProfiles, agentToolSelection } from './agent-profiles.js'
import { workspaceStudio } from './workspace.js'
import { checkpointStudio } from './checkpoints.js'
import { sideChatStudio } from './side-chat.js'
import { skillRegistry } from './skill-registry.js'
import { mcpConnectors } from './mcp-connectors.js'
import { workflowResilience } from './workflow-resilience.js'
import { workflowTemplates } from './workflow-templates.js'
import { studioLive } from './studio-live.js'
import { modelCompare } from './model-compare.js'
import { canvasErgonomics } from './canvas-ergonomics.js'
import { commandPalette, NODE_KINDS } from './command-palette.js'
import { modelDiscovery } from './model-discovery.js'
import { studioAnalytics } from './studio-analytics.js'
import { modelPicker } from './model-picker.js'
import { workflowHistory } from './workflow-history.js'
import { nodePinning } from './node-pinning.js'
import { promptLibrary } from './prompt-library.js'
import { evalSuites } from './eval-suites.js'
import { workspaceVariables } from './workspace-variables.js'
import { knowledgeBase } from './knowledge-base.js'
import { publishedApps } from './published-apps.js'
import { workflowGenerate } from './workflow-generate.js'
import { runReplay } from './run-replay.js'
import { crewStudio } from './crew-studio.js'
import { routerStudio } from './router-studio.js'
import { workspaceBundle } from './workspace-bundle.js'
import { humanInputStudio } from './human-input-studio.js'
import { preflightHealth } from './preflight-health.js'
import { codeStudio } from './code-studio.js'
import { canvasAnnotations } from './canvas-annotations.js'
import { loopStudio } from './loop-studio.js'
import { guardrailStudio } from './guardrail-studio.js'
import { mediaStudio } from './media-studio.js'
import { workspaceFiles } from './workspace-files.js'
import { outputSchemaStudio } from './output-schema.js'
import { triggerRuntime } from './trigger-runtime.js'
import { closeRunDiagnostics } from './run-diagnostics.js'
import { waitWebhookButton } from './wait-webhook.js'
import { workflowDrafts } from './workflow-drafts.js'
import { partialRunButton } from './partial-run.js'
import { notifyStudio } from './notify-studio.js'
import { notificationsFeed } from './notifications-feed.js'
import { runDiff } from './run-diff.js'
import { cacheStudio } from './cache-studio.js'
import { curlImport } from './curl-import.js'
import { describePages, fillPagination, readPagination, showPaginationFields } from './http-pagination.js'
import { cacheManager } from './cache-manager.js'
import { webExtractStudio } from './web-extract-studio.js'
import { edgeInsert } from './edge-insert.js'
import { runProfiler } from './run-profiler.js'
import { dataTableStudio } from './data-table-studio.js'
import { tablesManager } from './tables-manager.js'
import { canvasGroups, COLLAPSED_GROUP_HEIGHT } from './canvas-groups.js'
import { nodePalette } from './node-palette.js'
import { systemHealth } from './system-health.js'
import { expressionPicker } from './expression-picker.js'
import { dlqStudio } from './dlq-studio.js'
import { runLimits } from './run-limits.js'
import { cloudroomChat } from './cloudroom-chat.js'
import { credentialProfiles } from './credential-profiles.js'
import { modelArena } from './model-arena.js'
import { tokenStreams } from './token-stream.js'
import { workflowTests } from './workflow-tests.js'
import { agentTrace } from './agent-trace.js'
import { auditFeed } from './audit-feed.js'
import { integrationsHub } from './integrations-hub.js'
import { n8nShell } from './n8n-shell.js'
import { workflowFavorites } from './workflow-favorites.js'

const byId = (id) => document.getElementById(id)
const goals = profileGoals(request)
const kanban = profileKanban(request)
const routines = profileRoutines(request)
const state = { doc: null, revision: null, selected: null, selection: new Set(), dirty: false, run: null, stream: null, traces: [] }
const schedules = workflowSchedules(request, () => ({ id: state.doc?.id, revision: state.revision }))
const webhooks = workflowWebhooks(request, () => ({ id: state.doc?.id, revision: state.revision }))
const providers = modelProviders(request)
const agents = agentProfiles(request)
let live
const scoped = path => live ? live.withWorkspace(path) : path
const draftWorkspace = () => live?.workspaceId() ?? 'default'
const drafts = workflowDrafts({
  request,
  read: readWorkflowApi,
  section: byId('workflow-draft-section'),
  list: byId('workflow-draft-list'),
  status: byId('workflow-draft-status'),
  currentWorkspace: draftWorkspace,
  restore: restoreWorkflowDraft,
})
const nodeAgentTools = agentToolSelection(byId('agent-node-tool-preset'), byId('agent-node-tools'),
  { canInherit: true, request, scoped })
const favorites = workflowFavorites(() => JSON.stringify([
  session?.principal?.role ?? 'local',
  session?.principal?.id ?? null,
  live?.workspaceId() ?? 'default',
]))
const workspace = workspaceStudio(request, scoped)
const checkpoints = checkpointStudio(request, scoped)
const sideChat = sideChatStudio(request, scoped)
const skills = skillRegistry(request)
const connectors = mcpConnectors(request)
const resilience = workflowResilience({ request })
const templates = workflowTemplates({ request, scoped })
const views = studioViews()
const compare = modelCompare({ request, providers, agents })
const picker = modelPicker(providers)
let discovery
let analytics
let history
let pinning
let prompts
let evals
let variables
let knowledge
let published
let generator
let replay
let agentStepTrace
let audit
let integrations
let crew
let router
let humanInput
let codeNode
let loopNode
let guardrailNode
let mediaNode
let notifyNode
let notifications
let runDiffModal
let cacheNode
let curlNode
let cacheStore
let webExtractNode
let dataTableNode
let tablesStore
let canvasGroupFrames
let foldedNodes = new Map()
let foldedDocument
let studioHealth
let edgeInsertUi
let profiler
let files
let triggerNode
let outputSchema
let annotations
let preflight
let bundle
let ergonomics
let mapper
let dlq
let limits
let credentials
let cloudroom
let arena
let tokenPreview
let workflowTestLab
let workflowCatalog = []
let workflowCatalogScope = null
let failedNodeHalo = null
document.querySelector('[data-studio-view="split"]')?.addEventListener('click', () => {
  requestAnimationFrame(() => fitGraph())
})
const explorer = visualExplorer({
  request,
  scoped,
  favorites,
  onFavoritesChanged: renderWorkflowLists,
  onAdd: (entry) => addExplorerNode(entry),
  onOpenWorkflow: (id) => openWorkflow(id),
  onCreateCheckpoint: async (draft) => {
    await checkpoints.create({
      ...draft,
      workflow_id: state.doc?.id,
      permission_mode: byId('permission-mode').value,
      chat_summary: byId('chat-prompt').value.trim() || undefined,
    })
    await explorer.refresh()
  },
  onTeleportCheckpoint: async (checkpoint) => {
    const providersList = providers.providers().filter(item => item.enabled)
    const target = providersList.find(item => item.id !== checkpoint.provider_id) ?? providersList[0]
    if (!target) throw new Error('Register another provider before teleporting.')
    const result = await checkpoints.teleport(checkpoint.id, {
      provider_id: target.id,
      classification: target.classification,
      locality: target.locality,
      label: `${checkpoint.label} → ${target.classification}/${target.locality}`,
    })
    message(`Prepared handoff for ${checkpoint.label} to ${result.checkpoint.provider_id}; no run started.`)
    await explorer.refresh()
  },
  onResumeCheckpoint: async (checkpoint) => {
    if (!confirm('Continue after this checkpoint using its original workflow revision? Remaining steps can have side effects.')) return
    try {
      const result = await checkpoints.resume(checkpoint.id)
      message(`Checkpoint continuation #${result.run_id}${result.reused ? ' already exists' : ' queued'}.`)
      if (state.doc?.id === checkpoint.workflow_id) await watch(result.run_id)
      await explorer.refresh()
    } catch (error) {
      message(error.message, true)
    }
  },
  onExportCheckpoint: async (checkpoint) => {
    const bundle = await checkpoints.exportBundle(checkpoint.id)
    const encoded = JSON.stringify(bundle, null, 2)
    byId('checkpoint-import-json').value = encoded
    try { await navigator.clipboard.writeText(encoded) } catch { /* clipboard may be unavailable */ }
    message(`Exported teleport bundle for ${checkpoint.label}.`)
  },
  onImportCheckpoint: async (bundle) => {
    await checkpoints.importBundle(bundle)
    await explorer.refresh()
  },
  onCreateAgent: async (draft) => {
    await agents.create(draft)
    fillAgentSelects()
  },
  onCreateRoutine: async (draft) => {
    await workspace.createRoutine(draft)
    await renderWorkspacePanels()
  },
  onCreateMemory: async (draft) => {
    await workspace.createMemory(draft)
    await renderWorkspacePanels()
  },
  onRunRoutine: async (id) => {
    const result = await workspace.runRoutine(id)
    await inspectRoutineResult(result)
  },
  onSaveSkill: async (draft) => {
    const { editing, ...payload } = draft
    if (editing) {
      const { id, ...update } = payload
      await skills.editContent(id, update)
    } else {
      await skills.create(payload)
    }
    await explorer.refresh()
  },
  onToggleSkill: async (skill) => {
    await skills.setEnabled(skill.id, !skill.enabled)
    await explorer.refresh()
  },
  onSkillVersions: async (skill, host) => {
    // Version history written by operators and by agents (skill_create / skill_update).
    host.querySelector('.skill-versions')?.remove()
    const list = document.createElement('ul')
    list.className = 'skill-versions'
    for (const version of await skills.versions(skill.id)) {
      const item = document.createElement('li')
      const label = document.createElement('span')
      label.textContent = `v${version.version} · ${version.author}${version.note ? ` · ${version.note}` : ''}`
      const restore = document.createElement('button')
      restore.type = 'button'
      restore.textContent = 'Restore'
      restore.onclick = async event => {
        event.stopPropagation()
        await skills.rollback(skill.id, version.version)
        await explorer.refresh()
        message(`Skill ${skill.id} restored to v${version.version}.`)
      }
      item.append(label, restore)
      list.append(item)
    }
    if (!list.children.length) list.textContent = 'No versions recorded yet.'
    host.append(list)
  },
  onSaveConnector: async (draft) => {
    await connectors.create(draft)
    await explorer.refresh()
  },
  onCheckConnector: async (connector) => {
    const result = await connectors.check(connector.id)
    await explorer.refresh()
    // The check asked the server: say what it answered, or why it did not.
    if (result.ok && result.contacted) message(`${connector.name}: the server answered with ${result.tools ?? 0} tools.`)
    else message(`${connector.name}: ${(result.issues ?? []).join('; ') || 'not healthy'}.`, !result.ok)
  },
  onPlanRoutine: async (id) => {
    const result = await workspace.planRoutine(id)
    await inspectRoutineResult(result)
  },
  onUseTemplate: async (template) => {
    try {
      const created = await templates.instantiate(template.id)
      useDocument(created.workflow.workflow, created.workflow.revision)
      await listWorkflows()
      await explorer.refresh()
      message(`Loaded template ${template.name}.`)
    } catch (error) {
      message(error.message, true)
      throw error
    }
  },
  onOpenAnalytics: () => analytics?.open(),
  onOpenHistory: async (id) => {
    if (id && state.doc?.id !== id) await openWorkflow(id)
    await history.open()
  },
  onOpenPrompts: () => prompts?.open(),
  onOpenVariables: () => variables?.open(),
  renderVariables: host => variables?.renderExplorer(host),
  onOpenKnowledge: () => knowledge?.open(),
  renderKnowledge: host => knowledge?.renderExplorer(host),
  onOpenFiles: () => files?.openExplorer(),
  renderFiles: host => {
    files?.refresh().then(() => files.renderExplorer(host)).catch(() => files?.renderExplorer(host))
  },
  onOpenCache: () => cacheStore?.open(),
  renderCache: host => {
    cacheStore?.refresh().then(() => cacheStore.renderExplorer(host)).catch(() => cacheStore?.renderExplorer(host))
  },
  onOpenTables: () => tablesStore?.open(),
  renderTables: host => {
    tablesStore?.refresh().then(() => tablesStore.renderExplorer(host)).catch(() => tablesStore?.renderExplorer(host))
  },
  onOpenPublished: () => published?.refresh(),
  renderPublished: host => published?.renderExplorer(host),
  onOpenCredentials: () => credentials?.refresh(),
  renderCredentials: host => {
    credentials?.refresh().then(() => credentials.renderExplorer(host)).catch(() => credentials?.renderExplorer(host))
  },
  onOpenTests: () => workflowTestLab?.open(),
  renderTests: host => {
    workflowTestLab?.refresh().then(() => workflowTestLab.renderExplorer(host)).catch(() => workflowTestLab?.renderExplorer(host))
  },
  renderAudit: host => audit?.refresh(host),
  onOpenIntegrations: () => integrations?.refresh(document.getElementById('explorer-list')),
  renderIntegrations: host => integrations?.refresh(host),
  onOpenEvals: () => evals?.open(),
  onUsePrompt: (template) => {
    prompts?.select(template.id)
    try {
      prompts?.insertIntoNode(template)
    } catch {
      prompts?.open()
    }
  },
})
discovery = modelDiscovery({
  request,
  scoped,
  onImported: async () => {
    await providers.attach()
    picker.refresh()
    fillAgentSelects()
    await explorer.refresh()
  },
})
analytics = studioAnalytics({
  request,
  scoped,
  onInspectRun: async (run) => {
    explorer.showTab('workflows')
    await openWorkflow(run.workflow_id)
    await watch(run.run_id)
    await replay.open(run.run_id)
  },
})
byId('analytics-open')?.addEventListener('click', () => {
  explorer.showTab('analytics')
  analytics.open()
})
pinning = nodePinning({
  getSelected: () => selectedNode(),
  getRun: () => state.runView,
  markDirty,
  draw,
  message,
})
history = workflowHistory({
  request,
  getWorkflowId: () => state.doc?.id,
  onRestored: async (restored) => {
    useDocument(restored.revision.workflow, restored.revision.revision)
    await listWorkflows()
    await explorer.refresh()
    message(`Restored from v${restored.restored_from}.`)
  },
})
byId('version-history-open')?.addEventListener('click', () => history.open())
function applyPromptTemplate(node, template) {
  const user = template.user_template ?? ''
  const system = template.system_prompt ?? ''
  if (node.kind === 'llm') {
    byId('llm-prompt').value = [system, user].filter(Boolean).join('\n\n')
    storeLlm()
  } else if (node.kind === 'agent') {
    byId('agent-node-instructions').value = system
    byId('agent-node-prompt').value = user
    storeAgent()
  } else if (node.kind === 'compare') {
    byId('compare-prompt').value = [system, user].filter(Boolean).join('\n\n')
    storeCompare()
  }
  renderInspector()
  draw()
}
prompts = promptLibrary({
  request,
  scoped,
  getSelectedNode: () => selectedNode(),
  applyTemplate: applyPromptTemplate,
  markDirty,
  message,
})
evals = evalSuites({
  request,
  scoped,
  providers,
  promptLibrary: prompts,
  message,
})
byId('chat-open-prompts')?.addEventListener('click', () => prompts.open())
byId('chat-open-evals')?.addEventListener('click', () => evals.open())
variables = workspaceVariables({ request, scoped, message })
byId('chat-open-variables')?.addEventListener('click', () => variables.open())
knowledge = knowledgeBase({ request, scoped, message })
byId('chat-open-knowledge')?.addEventListener('click', () => knowledge.open())
crew = crewStudio({ providers, picker, skills })
router = routerStudio({ providers, picker })
humanInput = humanInputStudio({
  request,
  scoped,
  message,
  getRun: () => state.runView,
  selectNode: (id) => jumpToNode(id),
  watchRun: (id) => watch(id),
})
codeNode = codeStudio({ request, scoped, message })
loopNode = loopStudio({ providers, picker })
guardrailNode = guardrailStudio({ request, scoped, message })
files = workspaceFiles({ request, scoped, message })
mediaNode = mediaStudio({ request, scoped, message, files })
mediaNode.bindDropzone()
notifyNode = notifyStudio({ request, scoped, message })
notifications = notificationsFeed({ request, scoped, message })
cacheNode = cacheStudio({ request, scoped, message })
curlNode = curlImport({ request, commit: () => storeInspector(), message })
byId('http-page-mode')?.addEventListener('change', showPaginationFields)
cacheStore = cacheManager({ request, scoped, message })
webExtractNode = webExtractStudio({ request, scoped, message })
dataTableNode = dataTableStudio({ request, scoped, message })
tablesStore = tablesManager({ request, scoped, message })
profiler = runProfiler({
  request,
  message,
  getRunId: () => state.runView?.id ?? state.run,
  jumpToNode,
})
runDiffModal = runDiff({
  request,
  message,
  highlightNodes: (ids) => {
    for (const element of document.querySelectorAll('.graph-node')) {
      element.classList.toggle('diff-changed', ids.includes(element.dataset.node))
    }
    const first = ids[0]
    if (first) jumpToNode(first)
  },
})
files.bindComposer('chat-attach', 'chat-file-input')
files.bindComposer('side-chat-attach', 'side-chat-file-input')
outputSchema = outputSchemaStudio()
published = publishedApps({
  request,
  scoped,
  message,
  getWorkflow: () => state.doc,
  saveWorkflow: async () => {
    if (state.dirty || !state.revision) await save()
  },
})
generator = workflowGenerate({
  request,
  scoped,
  message,
  getWorkflow: () => state.doc,
  getWorkspaceId: () => live?.currentWorkspace()?.id ?? 'default',
  providers,
  applyWorkflow: (workflow) => applyGeneratedWorkflow(workflow),
})
nodePalette()
n8nShell({
  request,
  getMapper: () => mapper,
  getWorkflow: () => state.doc,
  getSelected: () => selectedNode(),
  getWorkspaceId: () => live?.currentWorkspace()?.id ?? 'default',
  views,
  commit: () => storeInspector(),
  message,
  runUpTo: action(async nodeId => {
    // One at a time: a second click while the first is being sent starts nothing.
    if (state.runningUpTo) return
    state.runningUpTo = true
    try {
      await executeWorkflow(nodeId)
    } finally {
      state.runningUpTo = false
    }
  }),
})
studioHealth = systemHealth({ request, message, getWorkspaceId: () => live?.currentWorkspace()?.id ?? 'default' })
mapper = expressionPicker({
  request,
  scoped,
  getWorkflow: () => state.doc,
  getSelected: () => selectedNode(),
  getWorkspaceId: () => live?.currentWorkspace()?.id ?? 'default',
  getDataVersion: () => [state.revision, state.run, state.runView?.state,
    state.runView?.steps?.filter(step => step.state === 'succeeded').length],
  message,
})
mapper.attach()
limits = runLimits({ request, getWorkflow: () => state.doc, markDirty })
dlq = dlqStudio({
  request,
  scoped,
  message,
  getWorkflows: () => workflowCatalog,
  getWorkflow: () => state.doc,
  saveWorkflow: async () => {
    if (state.dirty || !state.revision) await save()
  },
  openWorkflow,
  inspectFailedNode: (nodeId) => {
    failedNodeHalo = nodeId
    if (nodeId) jumpToNode(nodeId)
    draw()
  },
  markDirty,
})
dlq.refresh().catch(() => {})
credentials = credentialProfiles({ request, scoped, message })
const streams = tokenStreams({ apiFetch, request })
tokenPreview = streams
arena = modelArena({
  streams,
  request,
  scoped,
  providers,
  message,
  getSelectedNode: () => selectedNode(),
  applyCandidate: applyArenaCandidate,
})
workflowTestLab = workflowTests({
  request,
  scoped,
  message,
  getWorkflow: () => state.doc,
  saveWorkflow: async () => {
    if (state.dirty || !state.revision) await save()
  },
  watchRun: (id) => watch(id),
  openReplay: (id) => replay.open(id),
})
cloudroom = cloudroomChat({
  streams,
  apiFetch,
  request,
  scoped,
  message,
  getWorkflowId: () => state.doc?.id,
  // Harness providers are offered to chat threads only; the chat keeps those this server defines.
  getProviders: () => providers.providers().filter(item => item.enabled),
  onTraceNode: (nodeId) => focusTraceNode(nodeId),
  onOpenWorkflow: (id) => openWorkflow(id),
  inspectRun: inspectDiagnosticTimeline,
  observeRun: observeDiagnosticRun,
  onOpenRun: async (id, workflow) => {
    const workspace = draftWorkspace()
    if (state.doc?.id !== workflow) await openWorkflow(workflow)
    if (state.doc?.id !== workflow || workspace !== draftWorkspace()) return
    views.apply('split')
    await watch(id)
  },
})
credentials.refresh().catch(() => {})
cloudroom.refresh().catch(() => {})
workflowTestLab.refresh().catch(() => {})
preflight = preflightHealth({
  request,
  scoped,
  getGraph: () => state.doc,
  getWorkspaceId: () => live?.currentWorkspace()?.id ?? live?.workspaceId?.() ?? 'default',
  jumpToNode,
  message,
})
agentStepTrace = agentTrace({ request })
audit = auditFeed({
  request,
  scoped,
  isActive: host => host.id !== 'explorer-list' ||
    document.querySelector('#explorer-tabs button[aria-pressed="true"]')?.textContent === 'Audit',
})
integrations = integrationsHub({
  request,
  scoped,
  message,
  onOpenWorkflow: id => openWorkflow(id),
  onAddNode: action(config => {
    if (!state.doc) throw new Error('Open a workflow first.')
    addNode(config)
    message(`Added a ${config.kind} node. Review its parameters in the node editor.`)
  }),
})
replay = runReplay({
  request,
  getDoc: () => state.doc,
  getRun: () => state.runView,
  selectNode: (id) => {
    const node = state.doc?.nodes.find(item => item.id === id)
    if (node) select(node)
  },
  pinOutput: (nodeId, output) => pinReplayOutput(nodeId, output),
  draw,
  message,
  onOpen: () => {
    views.apply('canvas')
    requestAnimationFrame(() => fitGraph())
  },
  onStep: (step) => {
    crew?.renderReplay(step)
    router?.renderReplay(step)
    humanInput?.renderReplay(step)
    agentStepTrace?.renderReplay(replay?.workspace() ? null : step, replay?.lastRunId?.() ?? state.runView?.id ?? state.run)
  },
})
byId('chat-open-replay')?.addEventListener('click', () => replay.open())
byId('open-visual-replay')?.addEventListener('click', () => replay.open())
byId('node-editor-expression-preview').before(partialRunButton({
  request,
  getContext: () => {
    const run = state.runView
    const revision = state.revision
    const workspace = draftWorkspace()
    const target = state.selected
    if (unsavedEdits()) throw new Error('Save the current workflow revision before using saved inputs.')
    if (!run || state.run !== run.id || !target || !revision || run.workflow_id !== state.doc?.id) return null
    return { source: run.id, run, revision, workspace, target,
      isCurrent: () => !unsavedEdits() && state.run === run.id &&
        state.revision === revision && draftWorkspace() === workspace && state.selected === target }
  },
  onStarted: id => watch(id).catch(error => message(error.message, true)),
  message,
}))
triggerNode = triggerRuntime({
  apiFetch,
  request,
  scoped,
  message,
  getRole: () => session?.principal?.role ?? 'operator',
  getDoc: () => state.doc,
  getRevision: () => state.revision,
  saveWorkflow: async () => {
    if (state.dirty || !state.revision) await save()
  },
  watchRun: (id) => watch(id),
  openReplay: inspectDiagnosticTimeline,
  observeRun: observeDiagnosticRun,
  draw,
  onCompareToggle: (runId, checked) => runDiffModal?.toggle(runId, checked),
})
let inference
let effect
let effectRequest
let session
let signingOut = false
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
const graphEvents = new Set(['step.branch_selected', 'step.skipped', 'step.join_ready', 'step.batch_checkpoint'])
const waitEvents = new Set(['step.wait_armed', 'step.wait_elapsed', 'step.wait_resumed'])
const maxWaitMs = 86_400_000
const maxBatchSize = 64
const exactNumbers = typeof JSON.rawJSON === 'function' && JSON.parse('1.0', (_, value, context) => context?.source) === '1.0'
const mcpStepEvents = new Set(['step.approval_required', 'step.mcp_approved', 'step.mcp_reserved', 'step.mcp_approval_expired'])
const svg = 'http://www.w3.org/2000/svg'
const canvas = byId('canvas')
const wires = byId('wires')
const graph = byId('nodes')
bundle = workspaceBundle({ request, live: { currentWorkspace: () => live?.currentWorkspace?.() }, message })
byId('chat-export-bundle')?.addEventListener('click', () => bundle.exportBundle().catch(error => message(error.message, true)))
byId('chat-import-bundle')?.addEventListener('click', () => bundle.openImport())
live = studioLive({
  request,
  apiFetch: (...args) => apiFetch(...args),
  graph: () => graph,
  onWorkspaceChanging: () => {
    closeRunDiagnostics()
    if (state.runRead?.workspace) resetRun()
    if (replay?.workspace()) replay.close()
  },
  onWorkspaceChange: async (_id, workspaceView) => {
    await explorer.refresh()
    await prompts.refresh()
    await evals.refresh()
    await workspace.refresh()
    await checkpoints.refresh()
    await refreshSideChat()
    await cloudroom?.refresh()
    await renderWorkspacePanels()
    const saved = await listWorkflows()
    drafts.refresh().catch(() => {})
    if (!saved.some(entry => entry.id === state.doc?.id)) {
      newDocument()
      if (workspaceView?.default_permission_mode) {
        byId('permission-mode').value = workspaceView.default_permission_mode
        if (state.doc) state.doc.permission_mode = workspaceView.default_permission_mode
      }
    }
  },
  onApprovalsChange: async (_pending, item, action) => {
    if (item && action === 'approve') await watch(item.run_id)
    else if (item) {
      await watch(item.run_id)
    }
    await refreshPermissionApprovals(state.run)
  },
})
const viewport = document.querySelector('.canvas-viewport')
const view = { scale: 1, x: 0, y: 0 }
const minScale = 0.4
const maxScale = 2.4
const snapRadius = 28
const pointers = new Map()
let spacePan = false
let panDrag = null
let marquee = null
let pinch = null
let connecting = null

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

function readWorkflowApi(path) {
  return request(path, undefined, 'GET', undefined, workflowJson)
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

function bumpSchema(version) {
  if (!state.doc || state.doc.schema_version >= version) return
  const previousVersion = state.doc.schema_version
  state.doc.schema_version = version
  if (previousVersion < 5) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: edge.to_port ?? 'main' }))
  }
  if (previousVersion < 3) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: edge.from_port ?? 'main' }))
  }
}

function markDirty() {
  state.dirty = true
  byId('revision-label').textContent = state.revision ? `Revision ${state.revision} · edited` : 'Draft'
  ergonomics?.renderMinimap()
  if (!state.doc || session?.can?.edit === false || session?.principal?.role === 'viewer') return
  const snapshot = {
    ...state.doc,
    name: byId('workflow-name').value.trim() || state.doc.name,
    permission_mode: byId('permission-mode').value,
  }
  const signature = documentText(snapshot)
  if (signature === (state.saved ?? state.opened)) return
  drafts.schedule({ workspace: draftWorkspace(), id: state.doc.id }, state.revision, workflowJson(signature), signature)
}

function showRevision() {
  byId('revision-label').textContent = state.revision ? `Revision ${state.revision}` : 'Draft'
}

function joinPortOffset(index) {
  return 70 + index * 22
}

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value))
}

function applyView() {
  canvas.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`
  const label = byId('zoom-level')
  if (label) label.textContent = `${Math.round(view.scale * 100)}%`
  ergonomics?.renderMinimap()
}

function clientToCanvas(clientX, clientY) {
  const rect = viewport.getBoundingClientRect()
  return {
    x: (clientX - rect.left - view.x) / view.scale,
    y: (clientY - rect.top - view.y) / view.scale,
  }
}

function zoomAt(clientX, clientY, nextScale) {
  const rect = viewport.getBoundingClientRect()
  const px = clientX - rect.left
  const py = clientY - rect.top
  const canvasX = (px - view.x) / view.scale
  const canvasY = (py - view.y) / view.scale
  view.scale = clamp(nextScale, minScale, maxScale)
  view.x = px - canvasX * view.scale
  view.y = py - canvasY * view.scale
  applyView()
}

function zoomBy(factor) {
  const rect = viewport.getBoundingClientRect()
  zoomAt(rect.left + rect.width / 2, rect.top + rect.height / 2, view.scale * factor)
}

function resetView() {
  view.scale = 1
  view.x = 0
  view.y = 0
  applyView()
}

function jumpToNode(id) {
  const node = state.doc?.nodes.find(item => item.id === id)
  if (!node) return
  views.apply('canvas')
  const group = foldedNodes.get(id)
  if (group) canvasGroupFrames.focusDisclosure(group.id)
  else if (state.selected !== node.id) select(node)
  else renderInspector()
  const pos = group ?? point(node)
  const rect = viewport.getBoundingClientRect()
  view.x = rect.width / 2 - (pos.x + (group ? group.width / 2 : 100)) * view.scale
  view.y = rect.height / 2 - (pos.y + 40) * view.scale
  applyView()
}

function focusTraceNode(id) {
  const node = state.doc?.nodes.find(item => item.id === id)
  if (!node) return
  if (views.mode() === 'chat') views.apply('split')
  const group = foldedNodes.get(id)
  if (group) canvasGroupFrames.focusDisclosure(group.id)
  else if (state.selected !== node.id) select(node)
  else renderInspector()
  const pos = group ?? point(node)
  const rect = viewport.getBoundingClientRect()
  view.x = rect.width / 2 - (pos.x + (group ? group.width / 2 : 100)) * view.scale
  view.y = rect.height / 2 - (pos.y + 40) * view.scale
  applyView()
  viewport?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  if (!group) document.querySelector('.inspector')?.scrollIntoView({ block: 'nearest' })
}

function fitGraph() {
  if (!state.doc?.nodes?.length || !viewport) return
  const rect = viewport.getBoundingClientRect()
  if (rect.width < 40 || rect.height < 40) return
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity
  for (const node of state.doc.nodes) {
    if (foldedNodes.has(node.id)) continue
    const pos = point(node)
    minX = Math.min(minX, pos.x)
    minY = Math.min(minY, pos.y)
    maxX = Math.max(maxX, pos.x + 190)
    maxY = Math.max(maxY, pos.y + 130)
  }
  for (const group of state.doc.groups ?? []) {
    minX = Math.min(minX, group.x)
    minY = Math.min(minY, group.y)
    maxX = Math.max(maxX, group.x + group.width)
    maxY = Math.max(maxY, group.y + (group.collapsed ? COLLAPSED_GROUP_HEIGHT : group.height))
  }
  const pad = 72
  const scale = clamp(
    Math.min((rect.width - pad * 2) / Math.max(1, maxX - minX), (rect.height - pad * 2) / Math.max(1, maxY - minY), 1),
    minScale,
    maxScale,
  )
  view.scale = scale
  view.x = pad - minX * scale
  view.y = pad - minY * scale
  applyView()
}

function outputAnchor(node, port) {
  const pos = point(node)
  const y = pos.y + (port === 'true' ? 19 : port === 'false' ? 43 : 30)
  return { x: pos.x + 152, y }
}

function inputAnchor(node, port) {
  const pos = point(node)
  if (node.kind === 'join') {
    const index = Math.max(0, (node.inputs ?? []).indexOf(port))
    return { x: pos.x, y: pos.y + joinPortOffset(index) }
  }
  return { x: pos.x, y: pos.y + 30 }
}

function wirePath(from, to) {
  const bend = Math.max(40, Math.abs(to.x - from.x) * .45)
  return `M${from.x},${from.y} C${from.x + bend},${from.y} ${to.x - bend},${to.y} ${to.x},${to.y}`
}

function drawWires() {
  wires.replaceChildren()
  const byId = new Map(state.doc.nodes.map(node => [node.id, node]))
  const groupPorts = new Map()
  const projected = []
  // Give each boundary connection a stable slot in the stored edge order.
  function reserve(group, side) {
    if (!group) return null
    if (!groupPorts.has(group)) groupPorts.set(group, { input: 0, output: 0 })
    return { group, side, slot: groupPorts.get(group)[side]++ }
  }
  function anchor(port) {
    const { group, side, slot } = port
    const count = groupPorts.get(group)[side]
    return {
      x: group.x + (side === 'output' ? group.width : 0),
      y: group.y + 8 + (COLLAPSED_GROUP_HEIGHT - 16) * (slot + 1) / (count + 1),
    }
  }
  for (const edge of state.doc.edges) {
    const source = byId.get(edge.from)
    const target = byId.get(edge.to)
    if (!source || !target) continue
    const fromGroup = foldedNodes.get(source.id)
    const toGroup = foldedNodes.get(target.id)
    if (fromGroup && fromGroup === toGroup) continue
    projected.push({ edge, source, target, from: reserve(fromGroup, 'output'), to: reserve(toGroup, 'input') })
  }
  for (const { edge, source, target, from, to } of projected) {
    const start = from ? anchor(from) : outputAnchor(source, edge.from_port)
    const end = to ? anchor(to) : inputAnchor(target, edge.to_port)
    const wire = document.createElementNS(svg, 'path')
    wire.setAttribute('d', wirePath(start, end))
    if (edge.from_port) wire.dataset.branch = edge.from_port
    if (edge.to_port) wire.dataset.toPort = edge.to_port
    if (from) wire.dataset.fromGroup = from.group.id
    if (to) wire.dataset.toGroup = to.group.id
    wires.append(wire)
  }
  if (connecting?.preview) wires.append(connecting.preview)
  edgeInsertUi?.drawButtons()
}

function makePort(node, role, port, className) {
  const dot = document.createElement('span')
  dot.className = className
  dot.dataset.role = role
  dot.dataset.port = port
  dot.dataset.node = node.id
  dot.setAttribute('aria-hidden', 'true')
  dot.addEventListener('pointerdown', (event) => {
    if (event.button !== 0 || connecting) return
    event.preventDefault()
    event.stopPropagation()
    startConnect(node, role, port, event)
  })
  return dot
}

function drawJoinPorts(element, node) {
  element.querySelectorAll('.join-port, .join-input-port').forEach(item => item.remove())
  element.style.minHeight = `${joinPortOffset(node.inputs.length - 1) + 12}px`
  node.inputs.forEach((port, index) => {
    const top = joinPortOffset(index)
    const label = document.createElement('span')
    label.className = 'join-port'
    label.dataset.port = port
    label.style.top = `${top - 6}px`
    label.textContent = port
    const dot = makePort(node, 'input', port, 'port port-input join-input-port')
    dot.style.top = `${top - 6}px`
    element.append(label, dot)
  })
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

// Set while the canvas is redrawn for a run event and a field of the node editor has the focus.
let holdInspector = false

function typingInNodeEditor() {
  const active = document.activeElement
  return Boolean(active?.matches?.('input, textarea, select') && byId('node-editor-modal')?.contains(active))
}

// Selection is local canvas state, not part of a workflow document. The
// primary node owns the inspector; the others move with it.
function selectOnlyId(id) {
  state.selected = id
  state.selection = new Set(id ? [id] : [])
}

function paintSelection() {
  for (const element of graph.children) {
    const id = element.dataset.node
    if (!id) continue
    element.setAttribute('aria-pressed', String(state.selection.has(id)))
    element.dataset.primarySelected = String(id === state.selected)
  }
}

function select(node, { additive = false, keepGroup = false } = {}) {
  let next = new Set(state.selection)
  let primary = node.id
  if (additive) {
    if (next.has(node.id)) {
      // The inspector has always required one active node.
      if (next.size === 1) return
      next.delete(node.id)
      primary = state.selected === node.id ? [...next].at(-1) : state.selected
    } else {
      next.add(node.id)
    }
  } else if (!keepGroup || !next.has(node.id)) {
    next = new Set([node.id])
  }
  const changed = state.selected !== primary
  if (changed) storeInspector()
  state.selected = primary
  state.selection = next
  paintSelection()
  if (changed) renderInspector()
  if (additive) message(`${next.size} node(s) selected. Drag to move them together.`)
}

function selectAllNodes() {
  if (!state.doc?.nodes.length) return
  if (!state.selected) selectOnlyId(state.doc.nodes[0].id)
  state.selection = new Set(state.doc.nodes.map(node => node.id))
  paintSelection()
  message(`${state.selection.size} node(s) selected. Drag to move them together.`)
}

// Only contract ordinary linear chains. Do not guess how to remove a
// routing, join or root node, nor how to rewire a selected fan-out.
function deleteSelectedLinearNodes() {
  if (!state.doc || state.selection.size < 2) throw new Error('Select at least two linear nodes.')
  const ids = new Set(state.selection)
  const chosen = state.doc.nodes.filter(node => ids.has(node.id))
  const forbidden = new Set(['manual', 'trigger', 'condition', 'switch', 'join', 'mcp_pure'])
  if (chosen.length !== ids.size || chosen.some(node => forbidden.has(node.kind))) {
    throw new Error('A selected root or routing node cannot be removed as part of a group.')
  }
  const incoming = new Map()
  const outgoing = new Map()
  for (const node of chosen) {
    const ins = state.doc.edges.filter(edge => edge.to === node.id)
    const outs = state.doc.edges.filter(edge => edge.from === node.id)
    if (ins.length !== 1 || outs.length > 1) {
      throw new Error('Every selected node must have one input and at most one output.')
    }
    incoming.set(node.id, ins[0])
    outgoing.set(node.id, outs[0])
  }
  const visited = new Set()
  const replacements = new Map()
  const parents = new Map(state.doc.nodes.map(node => [node.id, node]))
  let firstSource = null
  for (const node of chosen) {
    const entry = incoming.get(node.id)
    if (ids.has(entry.from)) continue
    firstSource ??= entry.from
    let cursor = node.id
    let exit
    while (ids.has(cursor)) {
      if (visited.has(cursor)) throw new Error('The selected nodes are not independent linear chains.')
      visited.add(cursor)
      exit = outgoing.get(cursor)
      if (!exit) break
      cursor = exit.to
    }
    if (exit) {
      replacements.set(entry, edgeFrom(entry.from, exit.to, entry.from_port, exit.to_port))
    } else if (['condition', 'switch'].includes(parents.get(entry.from)?.kind)) {
      throw new Error('Removing this chain would leave a routing output without its destination.')
    }
  }
  if (visited.size !== ids.size) throw new Error('The selected nodes are not independent linear chains.')
  if (!window.confirm(`Delete ${chosen.length} selected linear nodes? Expression references to them will not be rewritten. You can undo this edit before saving.`)) return
  ergonomics?.record()
  state.doc.nodes = state.doc.nodes.filter(node => !ids.has(node.id))
  state.doc.edges = state.doc.edges.flatMap(edge => {
    if (replacements.has(edge)) return [replacements.get(edge)]
    return ids.has(edge.from) || ids.has(edge.to) ? [] : [edge]
  })
  selectOnlyId(firstSource ?? state.doc.nodes[0]?.id ?? null)
  markDirty()
  draw()
  message(`Deleted ${chosen.length} selected nodes. Undo is available.`)
}

function singleNodeAction() {
  if (state.selection.size > 1) throw new Error('Select one node for this action. Multiple selection is for moving nodes together.')
}

// Compute one bounded delta for the selection, not one clamp per node. A
// group reaching a canvas edge retains its relative positions.
function moveSelectedNodes(origins, dx, dy) {
  if (origins.length === 1) {
    const { node, element, before } = origins[0]
    moveNode(element, node, before.x + dx, before.y + dy)
    return
  }
  const xs = origins.map(item => item.before.x)
  const ys = origins.map(item => item.before.y)
  const boundedX = Math.max(Math.min(0, 8 - Math.min(...xs)), Math.min(Math.max(0, 1138 - Math.max(...xs)), Math.round(dx)))
  const boundedY = Math.max(Math.min(0, 8 - Math.min(...ys)), Math.min(Math.max(0, 730 - Math.max(...ys)), Math.round(dy)))
  for (const { node, element, before } of origins) {
    node.position = { x: before.x + boundedX, y: before.y + boundedY }
    place(element, node)
  }
  drawWires()
  markDirty()
}

function selectedOrigins() {
  const elements = new Map([...graph.querySelectorAll('.graph-node')].map(element => [element.dataset.node, element]))
  return state.doc.nodes.filter(node => state.selection.has(node.id) && elements.has(node.id))
    .map(node => ({ node, element: elements.get(node.id), before: { ...point(node) } }))
}

function draw() {
  if (!state.doc) return
  const previousFolded = foldedDocument === state.doc ? foldedNodes : new Map()
  foldedNodes = canvasGroupFrames?.foldedNodes() ?? new Map()
  foldedDocument = state.doc
  if (foldedNodes.size) {
    if (connecting && (foldedNodes.has(connecting.node.id)
      || connecting.targets.some(port => foldedNodes.has(port.dataset.node)))) finishConnect(false)
    for (const id of foldedNodes.keys()) {
      if (!previousFolded.has(id)) state.selection.delete(id)
    }
    if (foldedNodes.has(state.selected)) {
      state.selected = [...state.selection].find(id => !foldedNodes.has(id))
        ?? state.doc.nodes.find(node => !foldedNodes.has(node.id))?.id ?? null
      if (state.selected) state.selection.add(state.selected)
    }
  }
  graph.replaceChildren()
  for (const node of state.doc.nodes) {
    if (foldedNodes.has(node.id)) continue
    const element = document.createElement('button')
    element.type = 'button'
    element.className = node.id === failedNodeHalo ? 'graph-node dlq-failed' : 'graph-node'
    element.dataset.node = node.id
    element.dataset.kind = node.kind
    if (node.disabled) element.dataset.deactivated = 'true'
    element.setAttribute('aria-pressed', String(state.selection.has(node.id)))
    element.dataset.primarySelected = String(node.id === state.selected)
    const name = document.createElement('strong')
    name.textContent = node.id
    const kind = document.createElement('span')
    kind.textContent = { manual: 'Manual trigger', set: 'Set fields', mcp_pure: 'MCP preview', condition: 'Condition', wait: 'Timed wait', join: 'Join branches', batch: 'Batch items', llm: 'LLM model', agent: 'Agent', trigger: 'Trigger', memory: 'Memory', checkpoint: 'Checkpoint', switch: 'Switch', subworkflow: 'Subworkflow', mcp_tool: 'MCP tool', compare: 'Compare / Arena', http: 'HTTP request', transform: 'Transform', knowledge: 'Knowledge', crew: 'Crew', router: 'Router', human_input: 'Human input', code: 'Code', loop: 'Loop', guardrail: 'Guardrail', media: 'Media / File', notify: 'Notify / Alert', cache: 'Cache / TTL', web_extract: 'Web Extract', data_table: 'Data Table' }[node.kind]
    element.append(name, kind)
    if (node.notes) {
      element.title = node.notes
      if (node.notes_in_flow) {
        const note = document.createElement('span')
        note.className = 'node-note'
        note.dataset.note = 'true'
        const line = node.notes.trim().split('\n')[0]
        note.textContent = [...line].length > 90 ? [...line].slice(0, 89).join('') + '…' : line
        element.append(note)
      }
    }
    const badges = document.createElement('span')
    badges.className = 'node-badges'
    const mode = node.permission_mode || state.doc.permission_mode || 'auto'
    const modeBadge = document.createElement('span')
    modeBadge.className = 'node-badge'
    modeBadge.textContent = mode.replaceAll('_', ' ')
    badges.append(modeBadge)
    if (node.model?.provider_id) {
      const provider = providers.providers().find(item => item.id === node.model.provider_id)
      const providerBadge = document.createElement('span')
      providerBadge.className = 'node-badge'
      providerBadge.textContent = provider?.name ?? node.model.provider_id
      badges.append(providerBadge)
      if (provider) {
        for (const value of [provider.classification, provider.locality]) {
          const tag = document.createElement('span')
          tag.className = `node-badge node-badge-${value}`
          tag.textContent = value
          badges.append(tag)
        }
      }
    }
    if (node.kind === 'agent' || node.agent_id) {
      const profile = agents.profile(node.agent?.profile_id || node.agent_id)
      const agentBadge = document.createElement('span')
      agentBadge.className = 'node-badge'
      agentBadge.textContent = profile?.name ?? node.agent_id ?? node.agent?.profile_id ?? 'agent'
      badges.append(agentBadge)
      const harnessBadge = document.createElement('span')
      harnessBadge.className = 'node-badge'
      harnessBadge.textContent = (node.agent?.harness || profile?.harness || 'agent').replaceAll('_', ' ')
      badges.append(harnessBadge)
      const providerId = node.agent?.provider_id || profile?.provider_id
      const provider = providers.providers().find(item => item.id === providerId)
      if (providerId) {
        const providerBadge = document.createElement('span')
        providerBadge.className = 'node-badge'
        providerBadge.textContent = provider?.name ?? providerId
        badges.append(providerBadge)
      }
      const classification = node.agent?.routing_classification || profile?.routing_classification || provider?.classification
      if (classification) {
        const tag = document.createElement('span')
        tag.className = `node-badge node-badge-${classification}`
        tag.textContent = classification
        badges.append(tag)
      }
    }
    if (node.kind === 'trigger') {
      for (const text of triggerNode?.badges(node) ?? ['MANUAL']) {
        const triggerBadge = document.createElement('span')
        triggerBadge.className = 'node-badge'
        triggerBadge.textContent = text
        badges.append(triggerBadge)
      }
    }
    if (node.kind === 'memory') {
      const memoryBadge = document.createElement('span')
      memoryBadge.className = 'node-badge'
      const binding = node.memory ?? {}
      memoryBadge.textContent = `${binding.operation ?? 'read'} · ${binding.namespace ?? 'studio'}${binding.key ? `/${binding.key}` : ''}`
      badges.append(memoryBadge)
    }
    if (node.kind === 'checkpoint') {
      const binding = node.checkpoint ?? {}
      const checkpointBadge = document.createElement('span')
      checkpointBadge.className = 'node-badge'
      checkpointBadge.textContent = binding.label ?? 'checkpoint'
      badges.append(checkpointBadge)
      const target = binding.target_provider_id || binding.target_agent_id || binding.target_classification || binding.target_locality
      if (target) {
        const targetBadge = document.createElement('span')
        targetBadge.className = 'node-badge'
        targetBadge.textContent = [binding.target_provider_id, binding.target_agent_id, binding.target_classification, binding.target_locality].filter(Boolean).join(' · ')
        badges.append(targetBadge)
      }
    }
    if (node.kind === 'switch') {
      const binding = node.switch ?? { rules: [], default_branch: 'default' }
      const switchBadge = document.createElement('span')
      switchBadge.className = 'node-badge'
      switchBadge.textContent = `${binding.rules?.length ?? 0} rules · ${switchOutputBranches(binding).join(', ')}`
      badges.append(switchBadge)
    }
    if (node.kind === 'subworkflow') {
      const binding = node.subworkflow ?? {}
      const workflow = (explorer.catalog()?.workflows ?? []).find(item => item.id === binding.workflow_id)
      const subBadge = document.createElement('span')
      subBadge.className = 'node-badge'
      subBadge.textContent = `${workflow?.name ?? binding.workflow_id ?? 'workflow'} · depth ${binding.max_depth ?? 4}`
      badges.append(subBadge)
    }
    if (node.kind === 'mcp_tool') {
      const connector = connectors.connector(node.mcp_tool?.connector_id)
      const mcpBadge = document.createElement('span')
      mcpBadge.className = 'node-badge'
      mcpBadge.textContent = connector?.name ?? node.mcp_tool?.connector_id ?? 'MCP'
      badges.append(mcpBadge)
    }
    if (node.kind === 'compare') {
      for (const text of compare.badges(node)) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'http') {
      const httpBadge = document.createElement('span')
      httpBadge.className = 'node-badge'
      httpBadge.textContent = `${node.http?.method ?? 'GET'} · ${node.http?.url ?? 'url'}`
      badges.append(httpBadge)
    }
    if (node.kind === 'transform') {
      const transformBadge = document.createElement('span')
      transformBadge.className = 'node-badge'
      transformBadge.dataset.badge = 'transform-operation'
      transformBadge.textContent = node.transform?.operation ?? 'pick'
      badges.append(transformBadge)
    }
    if (node.kind === 'knowledge') {
      const knowledgeBadge = document.createElement('span')
      knowledgeBadge.className = 'node-badge'
      const binding = node.knowledge ?? {}
      knowledgeBadge.textContent = binding.operation === 'ingest'
        ? `ingest · ${binding.title ?? 'document'}`
        : `search · top ${binding.top_k ?? 5}`
      badges.append(knowledgeBadge)
    }
    if (node.kind === 'crew') {
      for (const text of crew?.badges(node) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'router') {
      for (const text of router?.badges(node) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'human_input') {
      for (const text of humanInput?.badges(node, state.runView) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'code') {
      for (const text of codeNode?.badges(node) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
      if (state.runView?.steps?.some(step => step.node_id === node.id && step.state === 'waiting_human')) {
        element.classList.add('human-waiting')
      }
    }
    if (node.kind === 'loop') {
      for (const text of loopNode?.badges(node) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'guardrail') {
      for (const text of guardrailNode?.badges(node) ?? []) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'media') {
      for (const text of mediaNode?.badges(node, state.runView) ?? ['NO FILE']) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'notify') {
      for (const text of notifyNode?.badges(node) ?? ['IN-APP']) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'cache') {
      for (const text of cacheNode?.badges(node, state.runView) ?? ['CACHE • GET']) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'web_extract') {
      for (const text of webExtractNode?.badges(node) ?? ['WEB • MD']) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    if (node.kind === 'data_table') {
      for (const text of dataTableNode?.badges(node) ?? ['TABLE • INSERT']) {
        const badge = document.createElement('span')
        badge.className = 'node-badge'
        badge.textContent = text
        badges.append(badge)
      }
    }
    const schemaBadge = outputSchema?.badge(state.runView?.steps?.find(step => step.node_id === node.id)?.output)
    if (schemaBadge) {
      const badge = document.createElement('span')
      badge.className = `node-badge ${schemaBadge.includes('✓') ? 'schema-badge-ok' : 'schema-badge-bad'}`
      badge.textContent = schemaBadge
      badges.append(badge)
    }
    if (node.model?.skill_id) {
      const skillBadge = document.createElement('span')
      skillBadge.className = 'node-badge'
      skillBadge.textContent = node.model.skill_id
      badges.append(skillBadge)
    }
    if (node.pin_enabled) {
      const pinBadge = document.createElement('span')
      pinBadge.className = 'node-badge node-badge-pin'
      pinBadge.textContent = 'PIN'
      badges.append(pinBadge)
    }
    if (node.disabled) {
      const offBadge = document.createElement('span')
      offBadge.className = 'node-badge node-badge-off'
      offBadge.textContent = 'OFF'
      offBadge.title = 'Deactivated: a run skips this node and hands on what it received'
      badges.append(offBadge)
    }
    element.append(badges)
    const switchPorts = node.kind === 'switch'
      ? ['input', ...switchOutputBranches(node.switch)]
      : null
    const ports = switchPorts ?? { manual: ['output'], trigger: ['output'], condition: ['input', 'true', 'false'], join: ['output'] }[node.kind] ?? ['input', 'output']
    if (node.on_error === 'route_error' && !ports.includes('error')) ports.push('error')
    for (const port of ports) {
      const role = port === 'input' ? 'input' : 'output'
      const name = port === 'input' || port === 'output' ? 'main' : port
      element.append(makePort(node, role, name, `port port-${port}`))
    }
    if (node.kind === 'join') drawJoinPorts(element, node)
    if (node.kind === 'condition') {
      for (const branch of ['true', 'false']) {
        const label = document.createElement('span')
        label.className = `branch-label branch-label-${branch}`
        label.textContent = branch === 'true' ? 'True' : 'False'
        element.append(label)
      }
    }
    if (node.kind === 'switch') {
      for (const branch of ports.filter(port => port !== 'input')) {
        const label = document.createElement('span')
        label.className = 'branch-label'
        label.textContent = branch
        element.append(label)
      }
    }
    place(element, node)
    let dragged = false
    element.addEventListener('click', action((event) => {
      // Pointer capture sends a click after dragging; do not collapse the
      // group then. A synthetic click from a hover action still selects one.
      if (dragged && event.detail > 0) {
        dragged = false
        return
      }
      const additive = event.shiftKey || event.metaKey || event.ctrlKey
      select(node, { additive })
      if (!additive && node.kind === 'human_input') humanInput?.openTaskForNode(node.id)
    }))
    element.addEventListener('keydown', action((event) => {
      const direction = { ArrowLeft: [-12, 0], ArrowRight: [12, 0], ArrowUp: [0, -12], ArrowDown: [0, 12] }
      if (!event.altKey || !direction[event.key]) return
      event.preventDefault()
      select(node, { keepGroup: true })
      ergonomics?.record()
      const [x, y] = direction[event.key]
      moveSelectedNodes(selectedOrigins(), x, y)
      if (state.doc.groups?.some(group => group.collapsed)) {
        draw()
        const group = foldedNodes.get(node.id)
        if (group) canvasGroupFrames.focusDisclosure(group.id)
        else graph.querySelector(`[data-node="${CSS.escape(node.id)}"]`)?.focus({ preventScroll: true })
      }
    }))
    element.addEventListener('pointerdown', action((start) => {
      // Modified clicks toggle membership rather than starting a drag. Buttons
      // drawn on the node keep their own clicks, and Space still pans.
      dragged = false
      if (start.button !== 0 || start.shiftKey || start.metaKey || start.ctrlKey
        || start.target.closest('.port, .node-leaf-add, .node-hover-actions') || spacePan) return
      select(node, { keepGroup: true })
      const origins = selectedOrigins()
      element.setPointerCapture(start.pointerId)
      element.onpointermove = (move) => {
        const dx = (move.clientX - start.clientX) / view.scale
        const dy = (move.clientY - start.clientY) / view.scale
        if (!dragged && Math.abs(dx) + Math.abs(dy) <= 4) return
        if (!dragged) {
          ergonomics?.record()
          dragged = true
        }
        moveSelectedNodes(origins, dx, dy)
      }
      element.onlostpointercapture = () => {
        element.onpointermove = null
        if (dragged && state.doc.groups?.some(group => group.collapsed)) draw()
      }
    }))
    graph.append(element)
  }
  canvasGroupFrames?.render()
  annotations?.render()
  drawWires()
  if (!holdInspector) renderInspector()
  resilience.paint()
  replay?.paint()
  profiler?.paint()
}

function selectedNode() {
  return state.doc.nodes.find((node) => node.id === state.selected)
}

function applyArenaCandidate({ provider_id, model_id }) {
  const node = selectedNode()
  if (!node) {
    message('Select an llm, agent, router, or crew node on the Canvas.', true)
    return false
  }
  if (node.kind === 'crew' && !(node.crew?.members ?? []).length) {
    message('Add a crew member before applying an Arena candidate.', true)
    return false
  }
  ergonomics?.record()
  if (node.kind === 'llm') {
    node.model = {
      ...(node.model ?? { prompt: 'Respond using the workflow input.', output_field: 'reply' }),
      provider_id,
      ...(model_id ? { model_id } : {}),
    }
    bumpSchema(7)
  } else if (node.kind === 'agent') {
    node.agent = { ...(node.agent ?? { output_field: 'reply' }), provider_id }
    bumpSchema(8)
  } else if (node.kind === 'router') {
    const chain = [...(node.router?.provider_chain ?? [])]
    if (!chain.includes(provider_id)) chain.unshift(provider_id)
    node.router = {
      ...(node.router ?? { strategy: 'fallback_chain', output_field: 'reply' }),
      default_provider_id: provider_id,
      provider_chain: chain,
    }
    bumpSchema(17)
  } else if (node.kind === 'crew') {
    const members = [...(node.crew?.members ?? [])]
    members[0] = { ...members[0], provider_id }
    node.crew = { ...(node.crew ?? {}), members }
    bumpSchema(16)
  } else {
    message('Select an llm, agent, router, or crew node on the Canvas.', true)
    return false
  }
  markDirty()
  draw()
  renderInspector()
  message(`Applied ${provider_id} to ${node.id}. Undo restores the previous binding.`)
  return true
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
  const editable = Boolean(selected && selected.kind !== 'manual' && selected.kind !== 'trigger')
  const mcp = selected?.mcp
  const condition = selected?.predicate
  const isSet = selected?.kind === 'set'
  const isJoin = selected?.kind === 'join'
  byId('node-title').textContent = selected?.id ?? 'Inspector'
  const fields = byId('fields')
  fields.value = isSet ? JSON.stringify(selected.fields, null, 2) : ''
  fields.disabled = !isSet
  byId('set-fields-control').hidden = !isSet
  byId('condition-fields').hidden = !condition
  const grouped = GROUP_TESTS.has(condition?.op)
  byId('condition-path-control').hidden = grouped
  byId('condition-path').value = condition && !grouped ? JSON.stringify(condition.path) : ''
  byId('condition-op').value = condition?.op ?? 'exists'
  byId('condition-literal-control').hidden = !condition || grouped || BARE_TESTS.has(condition.op)
  byId('condition-literal').value = condition && 'value' in condition ? JSON.stringify(condition.value) : ''
  byId('condition-tests-control').hidden = !grouped
  byId('condition-tests').value = grouped ? JSON.stringify(condition.tests, null, 2) : ''
  byId('wait-control').hidden = selected?.kind !== 'wait'
  byId('wait-mode').value = selected?.wait_for_signal ? 'signal' : selected?.wait_until_ms ? 'date' : 'duration'
  byId('wait-signal-limit').value = selected?.wait_for_signal && selected.wait_until_ms ? 'date' : selected?.wait_for_signal && selected.wait_ms ? 'duration' : 'none'
  byId('wait-duration').value = selected?.wait_ms ?? 1000
  byId('wait-until').value = selected?.wait_until_ms ? new Date(selected.wait_until_ms).toISOString().slice(0, -1) : ''
  showNodeVersion(selected)
  showWaitSettings()
  byId('batch-fields').hidden = selected?.kind !== 'batch'
  byId('batch-path').value = selected?.item_path ? JSON.stringify(selected.item_path) : ''
  byId('batch-size').value = selected?.batch_size ?? ''
  byId('node-permission-control').hidden = !selected
  byId('node-permission-mode').value = selected?.permission_mode ?? ''
  byId('llm-fields').hidden = selected?.kind !== 'llm'
  byId('agent-fields').hidden = selected?.kind !== 'agent'
  byId('trigger-fields').hidden = selected?.kind !== 'trigger'
  byId('memory-node-fields').hidden = selected?.kind !== 'memory'
  byId('checkpoint-fields').hidden = selected?.kind !== 'checkpoint'
  byId('switch-fields').hidden = selected?.kind !== 'switch'
  byId('subworkflow-fields').hidden = selected?.kind !== 'subworkflow'
  byId('mcp-tool-fields').hidden = selected?.kind !== 'mcp_tool'
  compare.fillInspector(selected)
  pinning.fillInspector(selected)
  byId('http-fields').hidden = selected?.kind !== 'http'
  byId('transform-fields').hidden = selected?.kind !== 'transform'
  knowledge?.fillInspector(selected)
  crew?.fillInspector(selected)
  router?.fillInspector(selected)
  humanInput?.fillInspector(selected)
  codeNode?.fillInspector(selected)
  loopNode?.fillInspector(selected)
  guardrailNode?.fillInspector(selected)
  mediaNode?.fillInspector(selected)
  notifyNode?.fillInspector(selected)
  if (selected?.kind === 'notify') credentials?.fillInspector('notify', selected.notify?.credential_profile_id)
  cacheNode?.fillInspector(selected)
  webExtractNode?.fillInspector(selected)
  if (selected?.kind === 'web_extract') credentials?.fillInspector('web_extract', selected.web_extract?.credential_profile_id)
  dataTableNode?.fillInspector(selected)
  outputSchema?.fillInspector(selected)
  if (selected?.kind === 'http') fillHttpInspector(selected)
  if (selected?.kind === 'transform') fillTransformInspector(selected)
  renderHttpTrace(selected)
  renderTransformTrace(selected)
  byId('routine-inspector').hidden = !(selected?.kind === 'trigger' || selected?.kind === 'memory')
  byId('resilience-fields').hidden = !selected || selected.kind === 'manual' || selected.kind === 'trigger'
  byId('node-max-retries').value = selected?.retry?.max_retries ?? ''
  byId('node-backoff-ms').value = selected?.retry?.backoff_ms ?? ''
  byId('node-on-error').value = selected?.on_error ?? 'fail'
  byId('node-item-settings').hidden = !state.doc?.item_mode
  byId('node-execute-once').checked = !!selected?.execute_once
  byId('node-always-output-data').checked = !!selected?.always_output_data
  resilience.renderInspector(selected?.id)
  if (selected?.kind === 'agent') {
    fillAgentSelects()
    const binding = selected.agent ?? {}
    byId('agent-node-profile').value = binding.profile_id ?? selected.agent_id ?? ''
    byId('agent-node-harness').value = binding.harness ?? ''
    byId('agent-node-provider').value = binding.provider_id ?? ''
    byId('agent-node-fallback').value = binding.fallback_provider_id ?? ''
    byId('agent-node-class').value = binding.routing_classification ?? ''
    byId('agent-node-locality').value = binding.routing_locality ?? ''
    byId('agent-node-skills').value = (binding.skill_ids ?? []).join(', ')
    byId('agent-node-instructions').value = binding.system_instructions ?? ''
    byId('agent-node-prompt').value = binding.prompt ?? ''
    byId('agent-node-depth').value = binding.max_depth ?? ''
    nodeAgentTools.fill(binding.allowed_tools)
    byId('agent-node-tool-turns').value = binding.max_tool_iterations ?? ''
    byId('agent-node-sandbox').value = binding.sandbox ?? ''
    loadAgentToolCatalog()
    byId('agent-node-output').value = binding.output_field ?? 'reply'
    renderAgentTrace(selected.id, state.traces)
  }
  agentStepTrace?.renderInspector(selected, state.runView?.id ?? state.run)
  if (selected?.kind === 'trigger') {
    const binding = selected.trigger ?? { trigger_type: 'manual' }
    byId('trigger-type').value = binding.trigger_type ?? 'manual'
    const [zone, line] = splitScheduleZone(binding.schedule ?? '')
    byId('trigger-schedule').value = line
    byId('trigger-timezone').value = zone
    byId('trigger-timezone-label').hidden = (binding.trigger_type ?? 'manual') !== 'schedule'
    byId('trigger-path').value = binding.path ?? ''
    byId('trigger-method').value = binding.method ?? 'POST'
    byId('trigger-secret').value = binding.secret_env ?? ''
    byId('trigger-response-mode').value = binding.response_mode ?? ''
    byId('trigger-response-label').hidden = binding.trigger_type !== 'webhook'
    byId('trigger-webhook-options').hidden = binding.trigger_type !== 'webhook'
    byId('trigger-auth').value = binding.options?.auth ?? ''
    byId('trigger-signature-header').value = binding.options?.signature_header ?? ''
    byId('trigger-signature-time').value = binding.options?.signature_time ?? ''
    byId('trigger-signature-time-label').hidden = binding.options?.auth !== 'signature'
    // A form that signs the time has headers of its own: there is none to name.
    byId('trigger-signature-header-label').hidden = binding.options?.auth !== 'signature' || Boolean(binding.options?.signature_time)
    byId('trigger-allowed-ips').value = (binding.options?.allowed_ips ?? []).join(', ')
    byId('trigger-allowed-origins').value = (binding.options?.allowed_origins ?? []).join(', ')
    byId('trigger-raw-body').checked = binding.options?.raw_body === true
    byId('trigger-accept-files').checked = binding.options?.files === true
    fillRoutineSelect()
    triggerNode?.fillInspector(selected)
  }
  if (selected?.kind === 'checkpoint') {
    fillCheckpointSelects()
    const binding = selected.checkpoint ?? {}
    byId('checkpoint-label').value = binding.label ?? ''
    byId('checkpoint-action').value = binding.action ?? 'save'
    byId('checkpoint-provider').value = binding.target_provider_id ?? ''
    byId('checkpoint-agent').value = binding.target_agent_id ?? ''
    byId('checkpoint-class').value = binding.target_classification ?? ''
    byId('checkpoint-locality').value = binding.target_locality ?? ''
  }
  if (selected?.kind === 'memory') {
    const binding = selected.memory ?? {}
    byId('memory-node-operation').value = binding.operation ?? 'read'
    byId('memory-node-namespace').value = binding.namespace ?? 'studio'
    byId('memory-node-key').value = binding.key ?? ''
    byId('memory-node-value').value = binding.value !== undefined ? JSON.stringify(binding.value) : ''
    byId('memory-node-query').value = binding.query ?? ''
    byId('memory-node-scope').value = binding.scope ?? 'workspace'
    byId('memory-node-tags').value = (binding.tags ?? []).join(', ')
    fillRoutineSelect()
  }
  if (selected?.kind === 'switch') {
    const binding = selected.switch ?? { rules: [], default_branch: 'default' }
    byId('switch-rules').value = JSON.stringify(binding.rules ?? [], null, 2)
    byId('switch-default').value = binding.default_branch ?? 'default'
    byId('switch-item-routing-control').hidden = !state.doc.item_mode
    byId('switch-item-routing').value = binding.item_routing ?? ''
    renderSwitchTrace(selected.id)
  }
  if (selected?.kind === 'subworkflow') {
    const binding = selected.subworkflow ?? {}
    byId('subworkflow-id').value = binding.workflow_id ?? ''
    byId('subworkflow-map').value = binding.input_map ? JSON.stringify(binding.input_map, null, 2) : ''
    byId('subworkflow-mode').value = binding.permission_mode ?? ''
    byId('subworkflow-depth').value = binding.max_depth ?? 4
    renderSubworkflowTrace(selected.id)
  }
  if (selected?.kind === 'mcp_tool') {
    fillSelect('mcp-tool-connector', connectors.connectors().map(item => [item.id, `${item.name} · ${item.transport}`]), 'Select a connector')
    byId('mcp-tool-connector').value = selected.mcp_tool?.connector_id ?? ''
    byId('mcp-tool-name').value = selected.mcp_tool?.tool_name ?? ''
    byId('mcp-tool-arguments').value = selected.mcp_tool?.arguments ? JSON.stringify(selected.mcp_tool.arguments, null, 2) : ''
    byId('mcp-tool-timeout').value = selected.mcp_tool?.timeout_ms ?? ''
    byId('mcp-tool-fail').checked = Boolean(selected.mcp_tool?.fail_on_error)
  }
  if (selected?.kind === 'llm') {
    const binding = selected.model ?? {}
    picker.refresh()
    byId('llm-provider').value = binding.provider_id ?? ''
    picker.renderBadges(byId('llm-provider'))
    byId('llm-model').value = binding.model_id ?? ''
    byId('llm-skill').value = binding.skill_id ?? ''
    byId('llm-prompt').value = binding.prompt ?? ''
    byId('llm-prompt-path').value = binding.prompt_path ? JSON.stringify(binding.prompt_path) : ''
    byId('llm-output').value = binding.output_field ?? 'reply'
  }
  byId('mcp-node-fields').hidden = !mcp
  byId('mcp-node-text').value = mcp?.arguments.text ?? ''
  byId('mcp-node-limit').value = mcp?.arguments.limit ?? ''
  byId('mcp-node-limit').max = workflowMcp.capability?.max_limit ?? ''
  byId('mcp-node-text').disabled = !workflowMcp.capability
  byId('mcp-node-limit').disabled = !workflowMcp.capability
  byId('add-mcp-node').hidden = !workflowMcp.capability || state.doc.schema_version >= 3
  byId('add-mcp-node').disabled = state.doc.nodes.some((node) => node.kind === 'mcp_pure')
  byId('add-condition').hidden = state.doc.schema_version === 2
  byId('add-wait-node').hidden = state.doc.schema_version === 2
  byId('add-join-node').hidden = state.doc.schema_version === 2
  byId('add-batch-node').hidden = state.doc.schema_version === 2
  byId('add-llm-node').hidden = state.doc.schema_version === 2
  byId('add-agent-node').hidden = state.doc.schema_version === 2
  byId('add-trigger-node').hidden = state.doc.schema_version === 2
  byId('add-memory-node').hidden = state.doc.schema_version === 2
  byId('add-checkpoint-node').hidden = state.doc.schema_version === 2
  byId('add-switch-node').hidden = state.doc.schema_version === 2
  byId('add-subworkflow-node').hidden = state.doc.schema_version === 2
  byId('add-compare-node').hidden = state.doc.schema_version === 2
  byId('add-http-node').hidden = state.doc.schema_version === 2
  byId('add-transform-node').hidden = state.doc.schema_version === 2
  byId('add-knowledge-node').hidden = state.doc.schema_version === 2
  byId('add-crew-node').hidden = state.doc.schema_version === 2
  byId('add-router-node').hidden = state.doc.schema_version === 2
  byId('add-human-input-node').hidden = state.doc.schema_version === 2
  byId('add-code-node').hidden = state.doc.schema_version === 2
  byId('add-loop-node').hidden = state.doc.schema_version === 2
  byId('add-guardrail-node').hidden = state.doc.schema_version === 2
  byId('add-media-node').hidden = state.doc.schema_version === 2
  byId('add-notify-node').hidden = state.doc.schema_version === 2
  byId('add-cache-node').hidden = state.doc.schema_version === 2
  byId('add-web-extract-node').hidden = state.doc.schema_version === 2
  byId('add-data-table-node').hidden = state.doc.schema_version === 2
  const previous = byId('previous')
  previous.replaceChildren()
  byId('previous-control').hidden = isJoin
  previous.disabled = !editable || isJoin
  previous.setAttribute('aria-describedby', 'port-types')
  byId('port-types').textContent = isJoin ? 'Named inputs · JSON object output'
    : condition ? 'JSON object · True and False outputs' : editable ? 'Input and output · JSON object' : 'Output · JSON object'
  const incoming = state.doc.edges.find((edge) => edge.to === selected?.id)
  const sourceNode = incoming ? state.doc.nodes.find(node => node.id === incoming.from) : null
  const switchBranches = sourceNode?.kind === 'switch'
    ? switchOutputBranches(sourceNode.switch, sourceNode.on_error)
    : []
  const sourcePort = byId('source-port')
  sourcePort.replaceChildren()
  if (switchBranches.length) {
    for (const branch of switchBranches) sourcePort.add(new Option(branch, branch))
    byId('source-port-control').hidden = isJoin
    sourcePort.value = incoming?.from_port ?? switchBranches[0]
  } else {
    sourcePort.add(new Option('True', 'true'))
    sourcePort.add(new Option('False', 'false'))
    byId('source-port-control').hidden = isJoin || !['true', 'false'].includes(incoming?.from_port)
    sourcePort.value = incoming?.from_port === 'false' ? 'false' : 'true'
  }
  if (editable && !isJoin) {
    if (!incoming) previous.add(new Option('Select a source', ''))
    for (const node of availableSources(selected)) {
      previous.add(new Option(node.id, node.id))
    }
    previous.value = incoming?.from ?? ''
  }
  renderJoin(isJoin ? selected : null)
  byId('remove-node').disabled = !editable
  byId('node-notes').value = selected?.notes ?? ''
  byId('node-notes').disabled = !editable || !selected
  byId('node-notes-in-flow').checked = selected?.notes_in_flow === true
  byId('node-notes-in-flow').disabled = !editable || !selected
  byId('node-deactivated').checked = selected?.disabled === true
  byId('node-deactivated').disabled = !editable || !selected || CANNOT_DEACTIVATE.includes(selected.kind)
  byId('duplicate-node').disabled = !editable || !selected || CANNOT_COPY.includes(selected.kind)
  mapper?.attach()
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
  byId('join-item-merge-field').hidden = !state.doc?.item_mode
  byId('join-item-merge').value = node.item_merge_by_index ? 'position' : 'append'
  byId('join-legacy-output-field').hidden = !!state.doc?.item_mode
  byId('join-legacy-output').value = node.join_first_produced ? 'first' : 'all'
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
      for (const fromPort of source.kind === 'condition' ? ['true', 'false'] : source.kind === 'switch' ? switchOutputBranches(source.switch, source.on_error) : ['main']) {
        selectSource.add(new Option(`${source.id} · ${fromPort}`, `${source.id}:${fromPort}`))
      }
    }
    const edge = state.doc.edges.find(edge => edge.to === node.id && edge.to_port === port)
    if (edge) selectSource.value = `${edge.from}:${edge.from_port}`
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
  live?.stopLive()
  tokenPreview?.stopRun()
}

function resetRun() {
  stopStream()
  state.run = null
  state.runRead = null
  state.runView = null
  resetWorkflowMcp()
  const pill = byId('run-state')
  pill.textContent = 'Ready'
  pill.dataset.state = 'ready'
  byId('cancel-run').hidden = true
  byId('replay-run').hidden = true
  byId('result').textContent = 'Select a run or execute the workflow.'
  byId('events').replaceChildren()
  renderWaits([])
  renderBatches([])
  state.traces = []
  const traces = byId('delegation-trace-list')
  if (traces) traces.replaceChildren()
  const switchList = byId('switch-trace-list')
  if (switchList) switchList.replaceChildren()
  const subList = byId('subworkflow-trace-list')
  if (subList) subList.replaceChildren()
  const planPreview = byId('plan-preview')
  if (planPreview) planPreview.textContent = 'Plan previews appear here.'
}

function applyGeneratedWorkflow(workflow) {
  if (!workflow?.nodes?.length) throw new Error('Generated workflow is empty.')
  ergonomics?.record()
  const next = {
    ...workflow,
    id: state.doc?.id ?? workflow.id,
    schema_version: workflow.schema_version ?? 18,
    permission_mode: workflow.permission_mode ?? state.doc?.permission_mode ?? 'auto',
  }
  state.doc = next
  selectOnlyId(next.nodes[0]?.id ?? null)
  byId('workflow-name').value = next.name
  byId('workflow-item-mode').checked = !!next.item_mode
  byId('permission-mode').value = next.permission_mode ?? 'auto'
  markDirty()
  draw()
  ergonomics?.renderMinimap()
  fitGraph()
}

function pinReplayOutput(nodeId, output) {
  const node = state.doc?.nodes.find(item => item.id === nodeId)
  if (!node) throw new Error('Replay step node is not on the canvas.')
  ergonomics?.record()
  node.pinned_output = output
  node.pin_enabled = true
  selectOnlyId(node.id)
  markDirty()
  pinning?.fillInspector?.(node)
  draw()
  message(`Pinned replay output for ${node.id}.`)
}

// A workflow document as text with its keys in order: tells an edit from a save that changes nothing.
function documentText(doc) {
  // The canvas keeps empty lists of groups and notes; the server leaves them out.
  const { groups, annotations, ...rest } = doc
  const whole = { ...rest, ...(groups?.length ? { groups } : {}), ...(annotations?.length ? { annotations } : {}) }
  return JSON.stringify(whole, (_, value) => (value && typeof value === 'object' && !Array.isArray(value) && !JSON.isRawJSON?.(value)
    ? Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]))
    : value))
}

function unsavedEdits() {
  if (!state.doc || !state.dirty) return false
  return documentText(state.doc) !== (state.saved ?? state.opened)
}

// Asked before another document takes the place of one with edits that were not saved.
function leaveDocument() {
  if (!state.doc) return true
  try { storeInspector() } catch { /* a field that cannot be stored is an edit too */ return window.confirm('This workflow has a field that could not be stored. Leave it without saving?') }
  return !unsavedEdits() || window.confirm(`"${state.doc.name}" has changes that were not saved. Leave it without saving?`)
}

function useDocument(doc, revision) {
  resetRun()
  state.doc = doc
  state.saved = revision ? documentText(doc) : null
  state.opened = documentText(doc)
  replay?.close()
  resilience.clear(graph)
  state.revision = revision
  selectOnlyId(doc.nodes[0]?.id ?? null)
  state.dirty = false
  byId('workflow-name').value = doc.name
  byId('workflow-item-mode').checked = !!doc.item_mode
  byId('permission-mode').value = doc.permission_mode ?? 'auto'
  dlq?.fillErrorWorkflowSelect()
  limits?.fill()
  syncRunLabel()
  showRevision()
  workflowTestLab?.refresh().catch(() => {})
  draw()
  ergonomics?.resetHistory()
  ergonomics?.renderMinimap()
  byId('runs').replaceChildren()
  if (views.mode() === 'split') requestAnimationFrame(() => fitGraph())
}

function newDocument() {
  const suffix = Date.now().toString(36)
  useDocument({
    schema_version: 1, id: `workflow-${suffix}`, name: 'New workflow',
    permission_mode: live?.currentWorkspace()?.default_permission_mode ?? 'auto',
    nodes: [
      { id: 'trigger', kind: 'manual', position: { x: 60, y: 105 } },
      { id: 'result', kind: 'set', fields: { status: 'ready' }, position: { x: 284, y: 105 } },
    ],
    edges: [{ from: 'trigger', to: 'result' }],
  }, null)
  message('Edit the graph or run it with the sample input.')
}

function restoreWorkflowDraft(draft) {
  if (!leaveDocument()) return false
  if (draft.current_revision !== draft.base_revision) {
    throw new Error('The saved workflow has a newer revision. The draft is still recorded.')
  }
  if (draft.document.schema_version >= 3 && !exactNumbers) {
    throw new Error('This browser cannot safely restore exact numbers in the draft.')
  }
  useDocument(draft.document, draft.base_revision)
  state.saved = draft.saved_document ? documentText(draft.saved_document) : null
  state.dirty = true
  byId('revision-label').textContent = draft.base_revision ? `Revision ${draft.base_revision} · draft` : 'Draft'
  refreshHistory().catch(error => message(error.message, true))
  message('Opened workflow draft.')
  return true
}

function executionScope(path, workspace) {
  return workspace ? `${path}?workspace_id=${encodeURIComponent(workspace)}` : path
}

async function openWorkflow(id, isCurrent = () => true, workspace) {
  if (!isCurrent() || !leaveDocument()) return
  const revision = await readWorkflowApi(executionScope(`/api/workflows/${id}`, workspace))
  if (!isCurrent()) return
  if (revision.workflow.schema_version >= 3 && !exactNumbers) {
    const feature = { 3: 'conditions', 4: 'timed workflows', 5: 'workflows with named inputs', 6: 'workflows with batches', 7: 'workflows with LLM models' }[revision.workflow.schema_version]
    message(`Use the workflow API for ${feature} in browsers without exact JSON number support.`, true)
    return
  }
  useDocument(revision.workflow, revision.revision)
  await refreshHistory()
  await listWorkflows()
  message(`Opened revision ${revision.revision}.`)
}

async function listWorkflows() {
  const scope = favorites.currentScope()
  const entries = await request(scoped('/api/workflows'), undefined, 'GET')
  if (scope !== favorites.currentScope()) return entries
  workflowCatalog = entries
  workflowCatalogScope = scope
  dlq?.fillErrorWorkflowSelect()
  renderWorkflowLists()
  return entries
}

function renderWorkflowLists() {
  if (workflowCatalogScope !== favorites.currentScope()) return
  const favoriteIds = favorites.read()
  const entries = favorites.first(workflowCatalog, favoriteIds)
  const workflowSelect = byId('cloudroom-workflow')
  if (workflowSelect) {
    const current = workflowSelect.value || state.doc?.id || ''
    workflowSelect.replaceChildren()
    for (const entry of entries) {
      const option = document.createElement('option')
      option.value = entry.id
      option.textContent = favoriteIds.has(entry.id) ? `★ ${entry.name}` : entry.name
      workflowSelect.append(option)
    }
    if ([...workflowSelect.options].some(option => option.value === current)) workflowSelect.value = current
  }
  const nav = byId('workflows')
  nav.replaceChildren()
  for (const entry of entries) {
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = favoriteIds.has(entry.id) ? `★ ${entry.name}` : entry.name
    button.setAttribute('aria-current', String(state.doc?.id === entry.id))
    button.onclick = action(() => openWorkflow(entry.id))
    nav.append(button)
  }
}

async function refreshHistory() {
  if (!state.revision) return
  const items = await request(`/api/workflows/${state.doc.id}/runs`)
  const container = byId('runs')
  container.replaceChildren()
  for (const run of items) {
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = `#${run.id} · ${run.state.replaceAll('_', ' ')}`
    button.setAttribute('aria-current', String(state.run === run.id))
    button.onclick = action(() => watch(run.id))
    const replayButton = document.createElement('button')
    replayButton.type = 'button'
    replayButton.textContent = 'Replay'
    replayButton.onclick = action(async () => {
      await watch(run.id)
      await replay.open(run.id)
    })
    container.append(button, replayButton)
  }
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

// The comparisons of a condition node. The first four are as old as the
// node; the others, and several tests at once, need schema 32.
const FIRST_TESTS = new Set(['exists', 'eq', 'gt', 'lt'])
const BARE_TESTS = new Set(['exists', 'missing', 'empty', 'not_empty'])
const WHOLE_TESTS = new Set(['gt', 'gte', 'lt', 'lte'])
const TEXT_TESTS = new Set(['starts_with', 'ends_with', 'matches'])
const VALUE_TESTS = new Set(['eq', 'ne', 'contains', 'not_contains'])
const GROUP_TESTS = new Set(['all', 'any'])
const CONDITION_TESTS_SCHEMA = 32
const MAX_CONDITION_TESTS = 16

// One test, checked the way the server checks it.
function conditionTest(op, path, value, label = 'Comparison') {
  if (BARE_TESTS.has(op)) return { op, path }
  const bytes = typeof value === 'string' ? new TextEncoder().encode(value).length : 0
  const integer = Number.isSafeInteger(value) && !Object.is(value, -0)
  if (WHOLE_TESTS.has(op)) {
    if (!integer) throw new Error(label + ': enter an exact JSON integer for this comparison.')
  } else if (TEXT_TESTS.has(op)) {
    if (typeof value !== 'string' || !bytes || bytes > 256) throw new Error(label + ': enter a text of 1 to 256 UTF-8 bytes, in JSON quotes.')
  } else if (VALUE_TESTS.has(op)) {
    const comparable = value === null || typeof value === 'boolean' || typeof value === 'string' && bytes <= 256 || integer
    if (!comparable) throw new Error(label + ': compare with null, a boolean, text up to 256 UTF-8 bytes, or an exact integer.')
  } else {
    throw new Error(label + ': unknown comparison `' + op + '`.')
  }
  return { op, path, value }
}

function conditionLiteral(source) {
  try {
    const value = JSON.parse(source)
    // 1.0 and 1e2 are not written as exact integers.
    return typeof value === 'number' && !/^-?(0|[1-9]\d*)$/.test(source.trim()) ? Number.NaN : value
  } catch {
    throw new Error('Enter a comparison value in JSON.')
  }
}

function conditionTests(source) {
  let tests
  try {
    tests = JSON.parse(source)
  } catch {
    throw new Error('Enter the tests as a JSON list.')
  }
  if (!Array.isArray(tests) || !tests.length || tests.length > MAX_CONDITION_TESTS) {
    throw new Error('Enter 1 to ' + MAX_CONDITION_TESTS + ' tests.')
  }
  return tests.map((test, index) => {
    const label = 'Test ' + (index + 1)
    if (!test || typeof test !== 'object' || Array.isArray(test)) throw new Error(label + ': write it as {"op": …, "path": […], "value": …}.')
    if (GROUP_TESTS.has(test.op)) throw new Error(label + ': a test is one comparison, not a group of tests.')
    const extra = Object.keys(test).filter(key => !['op', 'path', 'value'].includes(key))
    if (extra.length) throw new Error(label + ': unknown field `' + extra[0] + '`.')
    const path = readKeyPath(JSON.stringify(test.path ?? null), label + ': enter the field path as a JSON list of keys.')
    if (BARE_TESTS.has(test.op) && 'value' in test) throw new Error(label + ': this comparison takes no value.')
    return conditionTest(test.op, path, test.value, label)
  })
}

function storePredicate() {
  const node = selectedNode()
  if (node?.kind !== 'condition') return
  const op = byId('condition-op').value
  const predicate = GROUP_TESTS.has(op)
    ? { op, tests: conditionTests(byId('condition-tests').value) }
    : conditionTest(
        op,
        readKeyPath(byId('condition-path').value, 'Enter the field path as a JSON list of keys.'),
        BARE_TESTS.has(op) ? undefined : conditionLiteral(byId('condition-literal').value.trim()),
      )
  if (JSON.stringify(predicate) !== JSON.stringify(node.predicate)) {
    node.predicate = predicate
    if (!FIRST_TESTS.has(op)) bumpSchema(CONDITION_TESTS_SCHEMA)
    markDirty()
  }
}

function storeInspector() {
  storeFields()
  storePredicate()
  storeNodeVersion()
  storeWait()
  storeJoinNames()
  storeBatch()
  storeLlm()
  storeAgent()
  storeTrigger()
  storeMemory()
  storeCheckpoint()
  storeSwitch()
  storeSubworkflow()
  storeMcpTool()
  storeCompare()
  storeHttp()
  storeTransform()
  storeKnowledge()
  storeCrew()
  storeRouter()
  storeHumanInput()
  storeCode()
  storeLoop()
  storeGuardrail()
  storeMedia()
  storeNotify()
  storeCache()
  storeWebExtract()
  storeDataTable()
  storeOutputSchema()
  storeNotes()
  storeResilience()
  storeNodePermission()
  pinning.storeInspector()
}

function storeCompare() {
  const node = selectedNode()
  if (node?.kind !== 'compare') return
  const next = compare.readInspector()
  if (JSON.stringify(node.compare) !== JSON.stringify(next)) ergonomics?.record()
  node.compare = next
  bumpSchema(13)
  markDirty()
}

function readJsonField(id, fallback) {
  const raw = byId(id)?.value.trim()
  if (!raw) return fallback
  return JSON.parse(raw)
}

function showHttpItemLimit() {
  byId('http-max-mutating-items-row').hidden =
    !state.doc?.item_mode || byId('http-method').value === 'GET'
}

byId('http-method')?.addEventListener('change', showHttpItemLimit)

function fillHttpInspector(node) {
  const binding = node.http ?? {}
  curlNode?.reset(node.id)
  byId('http-method').value = binding.method ?? 'GET'
  byId('http-url').value = binding.url ?? ''
  byId('http-headers').value = JSON.stringify(binding.headers ?? {}, null, 2)
  byId('http-query').value = JSON.stringify(binding.query_params ?? {}, null, 2)
  byId('http-body-json').value = binding.body_json ? JSON.stringify(binding.body_json, null, 2) : ''
  byId('http-body-text').value = binding.body_text ?? ''
  const form = Object.keys(binding.body_form ?? {}).length > 0
  const parts = (binding.body_multipart ?? []).length > 0
  byId('http-body-form').value = form ? JSON.stringify(binding.body_form, null, 2) : ''
  byId('http-body-multipart').value = parts ? JSON.stringify(binding.body_multipart, null, 2) : ''
  byId('http-forms').open = form || parts
  byId('http-auth-env').value = binding.auth_env_var ?? ''
  byId('http-timeout').value = binding.timeout_ms ?? 10000
  byId('http-max-mutating-items').value = binding.max_mutating_items ?? ''
  showHttpItemLimit()
  byId('http-allow-private').checked = Boolean(binding.allow_private_hosts)
  fillPagination(binding.pagination)
  byId('http-keep-file').checked = Boolean(binding.response_file)
  byId('http-keep-name').value = binding.response_file?.filename ?? ''
  byId('http-response-file').open = Boolean(binding.response_file)
  credentials?.fillInspector('http', binding.credential_profile_id)
}

function storeHttp() {
  const node = selectedNode()
  if (node?.kind !== 'http') return
  const next = {
    method: byId('http-method').value,
    url: byId('http-url').value.trim(),
    timeout_ms: Number(byId('http-timeout').value || 10000),
    allow_private_hosts: byId('http-allow-private').checked,
  }
  const maxMutatingItems = byId('http-max-mutating-items').value
  if (state.doc?.item_mode && next.method !== 'GET' && maxMutatingItems) {
    next.max_mutating_items = Number(maxMutatingItems)
  }
  const headers = readJsonField('http-headers', {})
  const query = readJsonField('http-query', {})
  if (headers && Object.keys(headers).length) next.headers = headers
  if (query && Object.keys(query).length) next.query_params = query
  const bodyJson = byId('http-body-json').value.trim()
  const bodyText = byId('http-body-text').value
  const bodyForm = readJsonField('http-body-form', null)
  const bodyParts = readJsonField('http-body-multipart', null)
  if (bodyForm !== null && (typeof bodyForm !== 'object' || Array.isArray(bodyForm))) {
    throw new Error('Form fields must be a JSON object of names and values.')
  }
  if (bodyParts !== null && !Array.isArray(bodyParts)) throw new Error('Multipart parts must be a JSON list of parts.')
  const hasForm = Boolean(bodyForm) && Object.keys(bodyForm).length > 0
  const hasParts = Boolean(bodyParts) && bodyParts.length > 0
  // A request has one body. A form filled in beside another body is said, not dropped.
  const filled = [bodyJson && 'Body JSON', bodyText && 'Body text', hasForm && 'Form fields', hasParts && 'Multipart parts'].filter(Boolean)
  if (filled.length > 1 && (hasForm || hasParts)) {
    throw new Error(`A request has one body, and ${filled.join(' and ')} are filled in. Clear all but one.`)
  }
  if (bodyJson) next.body_json = JSON.parse(bodyJson)
  else if (bodyText) next.body_text = bodyText
  else if (hasForm) next.body_form = bodyForm
  else if (hasParts) next.body_multipart = bodyParts
  const auth = byId('http-auth-env').value.trim()
  if (auth) next.auth_env_var = auth
  const credential = byId('http-credential-profile')?.value.trim()
  if (credential) next.credential_profile_id = credential
  const pagination = readPagination()
  if (pagination) next.pagination = pagination
  const keepName = byId('http-keep-name').value.trim()
  if (byId('http-keep-file').checked) {
    if (pagination) throw new Error('A response kept as a file cannot be asked for page after page. Turn one of the two off.')
    next.response_file = keepName ? { filename: keepName } : {}
  } else if (keepName) {
    throw new Error('A file name is filled in, but "Keep the response as a file" is not ticked. Tick it or clear the name.')
  }
  if (JSON.stringify(node.http) !== JSON.stringify(next)) ergonomics?.record()
  node.http = next
  bumpSchema(14)
  markDirty()
}

// List operations arrived with workflow schema 27; the older ones need 14.
const LIST_OPERATIONS = new Set(['sort', 'limit', 'dedupe', 'summarize', 'split_out'])
// Dates, hashes, encodings and two-list operations arrived with schema 28.
const VALUE_OPERATIONS = new Set(['date_now', 'date_format', 'date_add', 'date_diff', 'date_extract', 'date_round', 'hash', 'encode', 'uuid', 'merge_lists', 'compare_lists'])
const READS_VALUE = new Set(['date_format', 'date_add', 'date_diff', 'date_extract', 'date_round', 'hash', 'encode'])
const WRITES_DATE = new Set(['date_now', 'date_format', 'date_add', 'date_round'])
const TWO_LISTS = new Set(['merge_lists', 'merge_sql', 'compare_lists'])
// Stopping a run with an error and answering a webhook arrived with schema 29.
const FLOW_OPERATIONS = new Set(['stop_error', 'respond'])

// Only the fields the chosen operation reads are shown.
function showTransformFields(operation) {
  for (const label of document.querySelectorAll('#transform-fields [data-transform-ops]')) {
    label.hidden = !label.dataset.transformOps.split(' ').includes(operation)
  }
  byId('transform-keys-label').textContent = operation === 'dedupe' ? 'Compare by fields JSON (empty: whole item)'
    : TWO_LISTS.has(operation) ? 'Match rows on fields JSON' : 'Pick keys JSON'
  byId('transform-array-path-label').textContent = TWO_LISTS.has(operation) ? 'First list path JSON' : 'Array path JSON'
  byId('transform-other-path-label').textContent = operation === 'date_diff' ? 'End date path JSON' : 'Second list path JSON'
  byId('transform-value-path-label').textContent = operation === 'date_diff' ? 'Start date path JSON'
    : operation === 'hash' ? 'Path of what to hash, JSON' : operation === 'encode' ? 'Text path JSON'
    : operation === 'respond' ? 'Body from path JSON (or write the body above)' : 'Date path JSON'
  byId('transform-template-label').textContent = { stop_error: 'Error message', respond: 'Body text (or give a path below)' }[operation] ?? 'Template'
  byId('transform-field-label').textContent = { sort: 'Sort by field (empty: the item itself)', split_out: 'List field to split' }[operation] ?? 'Filter field'
  // The file fields belong to a respond step sent as a file, and a file is the whole answer.
  const file = operation === 'respond' && byId('transform-content-type').value === 'file'
  byId('transform-file-fields').hidden = !file
  if (file) for (const id of ['transform-template', 'transform-value-path']) document.querySelector(`#transform-fields label[for="${id}"]`).hidden = true
}

byId('transform-content-type')?.addEventListener('change', () => showTransformFields(byId('transform-operation').value))

// The inspector is stored on save and on selection, so the fields follow the choice here.
byId('transform-operation')?.addEventListener('change', event => {
  const operation = event.target.value
  // A list goes back where it came from unless a name is given: drop the older default name.
  if ((LIST_OPERATIONS.has(operation) || operation === 'merge_lists') && byId('transform-output').value.trim() === 'transformed') byId('transform-output').value = ''
  showTransformFields(operation)
  // The canvas is not redrawn while the node editor is open; keep the node's badge true.
  const badge = document.querySelector('#nodes .graph-node[data-primary-selected="true"] [data-badge="transform-operation"]')
  if (badge) badge.textContent = operation
})

function fillTransformInspector(node) {
  const binding = node.transform ?? {}
  byId('transform-operation').value = binding.operation ?? 'pick'
  byId('transform-keys').value = binding.keys ? JSON.stringify(binding.keys) : ''
  byId('transform-mapping').value = binding.mapping ? JSON.stringify(binding.mapping, null, 2) : ''
  byId('transform-template').value = binding.operation === 'merge_sql' ? '' : binding.template ?? ''
  byId('transform-sql').value = binding.operation === 'merge_sql' ? binding.template ?? '' : ''
  byId('transform-array-path').value = binding.array_path ? JSON.stringify(binding.array_path) : ''
  byId('transform-field').value = binding.field ?? ''
  byId('transform-matcher').value = binding.matcher ?? 'equals'
  byId('transform-value').value = binding.value === undefined ? '' : JSON.stringify(binding.value)
  byId('transform-defaults').value = binding.defaults ? JSON.stringify(binding.defaults, null, 2) : ''
  byId('transform-output').value = binding.output_field ?? (LIST_OPERATIONS.has(binding.operation) || binding.operation === 'merge_lists' ? '' : 'transformed')
  byId('transform-order').value = binding.order ?? 'asc'
  byId('transform-count').value = binding.count ?? 10
  byId('transform-from').value = binding.from ?? 'first'
  byId('transform-group-by').value = binding.group_by ?? ''
  byId('transform-aggregations').value = binding.aggregations ? JSON.stringify(binding.aggregations, null, 2) : ''
  byId('transform-value-path').value = binding.value_path ? JSON.stringify(binding.value_path) : ''
  byId('transform-other-path').value = binding.other_path ? JSON.stringify(binding.other_path) : ''
  byId('transform-mode').value = binding.mode ?? 'append'
  byId('transform-amount').value = binding.amount ?? 1
  byId('transform-unit').value = { seconds: 'second', minutes: 'minute', hours: 'hour', days: 'day', weeks: 'week', months: 'month', years: 'year' }[binding.unit] ?? binding.unit ?? 'day'
  byId('transform-part').value = binding.part ?? 'year'
  byId('transform-rounding').value = binding.rounding ?? 'down'
  byId('transform-format').value = binding.format ?? ''
  byId('transform-utc-offset').value = binding.utc_offset ?? ''
  byId('transform-algorithm').value = binding.algorithm ?? 'sha256'
  byId('transform-encoding').value = binding.encoding ?? 'hex'
  byId('transform-key-env').value = binding.key_env ?? ''
  byId('transform-codec').value = binding.codec ?? 'base64_encode'
  byId('transform-status-code').value = binding.status_code ?? 200
  byId('transform-content-type').value = binding.content_type ?? ''
  byId('transform-headers').value = binding.headers ? JSON.stringify(binding.headers, null, 2) : ''
  byId('transform-file-id').value = binding.file_id ?? ''
  byId('transform-file-inline').checked = binding.file_inline === true
  showTransformFields(binding.operation ?? 'pick')
}

function storeKnowledge() {
  const node = selectedNode()
  if (node?.kind !== 'knowledge') return
  const next = knowledge.readInspector()
  if (JSON.stringify(node.knowledge) !== JSON.stringify(next)) ergonomics?.record()
  node.knowledge = next
  bumpSchema(15)
  markDirty()
}

function storeCrew() {
  const node = selectedNode()
  if (node?.kind !== 'crew') return
  const next = crew.readInspector()
  if (JSON.stringify(node.crew) !== JSON.stringify(next)) ergonomics?.record()
  node.crew = next
  bumpSchema(16)
  markDirty()
}

function storeRouter() {
  const node = selectedNode()
  if (node?.kind !== 'router') return
  const next = router.readInspector()
  if (JSON.stringify(node.router) !== JSON.stringify(next)) ergonomics?.record()
  node.router = next
  bumpSchema(17)
  markDirty()
}

function storeHumanInput() {
  const node = selectedNode()
  if (node?.kind !== 'human_input') return
  const next = humanInput.readInspector()
  if (JSON.stringify(node.human_input) !== JSON.stringify(next)) ergonomics?.record()
  node.human_input = next
  bumpSchema(18)
  markDirty()
}

function storeCode() {
  const node = selectedNode()
  if (node?.kind !== 'code') return
  const next = codeNode.readInspector()
  if (JSON.stringify(node.code) !== JSON.stringify(next)) ergonomics?.record()
  node.code = next
  bumpSchema(19)
  markDirty()
}

function storeLoop() {
  const node = selectedNode()
  if (node?.kind !== 'loop') return
  const next = loopNode.readInspector()
  if (JSON.stringify(node.loop) !== JSON.stringify(next)) ergonomics?.record()
  node.loop = next
  bumpSchema(20)
  markDirty()
}

function storeGuardrail() {
  const node = selectedNode()
  if (node?.kind !== 'guardrail') return
  const next = guardrailNode.readInspector()
  if (JSON.stringify(node.guardrail) !== JSON.stringify(next)) ergonomics?.record()
  node.guardrail = next
  bumpSchema(21)
  markDirty()
}

function storeMedia() {
  const node = selectedNode()
  if (node?.kind !== 'media') return
  const next = mediaNode.readInspector()
  if (JSON.stringify(node.media) !== JSON.stringify(next)) ergonomics?.record()
  node.media = next
  bumpSchema(22)
  markDirty()
}

function storeNotify() {
  const node = selectedNode()
  if (node?.kind !== 'notify') return
  const next = notifyNode.readInspector()
  if (JSON.stringify(node.notify) !== JSON.stringify(next)) ergonomics?.record()
  node.notify = next
  bumpSchema(23)
  markDirty()
}

function storeCache() {
  const node = selectedNode()
  if (node?.kind !== 'cache') return
  const next = cacheNode.readInspector()
  if (JSON.stringify(node.cache) !== JSON.stringify(next)) ergonomics?.record()
  node.cache = next
  bumpSchema(24)
  markDirty()
}

function storeWebExtract() {
  const node = selectedNode()
  if (node?.kind !== 'web_extract') return
  const next = webExtractNode.readInspector()
  if (JSON.stringify(node.web_extract) !== JSON.stringify(next)) ergonomics?.record()
  node.web_extract = next
  bumpSchema(25)
  markDirty()
}

function storeDataTable() {
  const node = selectedNode()
  if (node?.kind !== 'data_table') return
  const next = dataTableNode.readInspector()
  if (JSON.stringify(node.data_table) === JSON.stringify(next)) return
  ergonomics?.record()
  node.data_table = next
  bumpSchema(26)
  markDirty()
}

function storeOutputSchema() {
  const node = selectedNode()
  if (!node || !['llm', 'agent', 'router'].includes(node.kind)) return
  const before = JSON.stringify({ output_schema: node.output_schema, repair_on_invalid: node.repair_on_invalid })
  outputSchema.readInspector(node)
  const after = JSON.stringify({ output_schema: node.output_schema, repair_on_invalid: node.repair_on_invalid })
  if (before !== after) {
    ergonomics?.record()
    if (node.output_schema || node.repair_on_invalid) bumpSchema(20)
    markDirty()
  }
}

function storeTransform() {
  const node = selectedNode()
  if (node?.kind !== 'transform') return
  const operation = byId('transform-operation').value
  const next = { operation }
  if (operation === 'pick') next.keys = readJsonField('transform-keys', [])
  if (operation === 'rename') next.mapping = readJsonField('transform-mapping', {})
  if (operation === 'template') next.template = byId('transform-template').value
  if (operation === 'filter_array') {
    next.array_path = readJsonField('transform-array-path', ['items'])
    next.field = byId('transform-field').value.trim()
    next.matcher = byId('transform-matcher').value
    const value = byId('transform-value').value.trim()
    if (value) next.value = JSON.parse(value)
  }
  if (operation === 'merge') next.defaults = readJsonField('transform-defaults', {})
  if (operation === 'merge_sql') {
    next.array_path = readJsonField('transform-array-path', [])
    next.other_path = readJsonField('transform-other-path', [])
    next.template = byId('transform-sql').value.trim()
    if (!next.template) throw new Error('Write a read-only SQL query.')
  }
  if (LIST_OPERATIONS.has(operation)) {
    next.array_path = readJsonField('transform-array-path', ['items'])
    const field = byId('transform-field').value.trim()
    if (operation === 'sort') {
      if (field) next.field = field
      next.order = byId('transform-order').value
    }
    if (operation === 'limit') {
      next.count = Number(byId('transform-count').value) || 1
      next.from = byId('transform-from').value
    }
    if (operation === 'dedupe') {
      const keys = readJsonField('transform-keys', null)
      if (Array.isArray(keys) && keys.length) next.keys = keys
    }
    if (operation === 'summarize') {
      const group = byId('transform-group-by').value.trim()
      if (group) next.group_by = group
      next.aggregations = readJsonField('transform-aggregations', [{ function: 'count', as: 'count' }])
    }
    if (operation === 'split_out') next.field = field
  }
  if (VALUE_OPERATIONS.has(operation)) {
    const optional = (id) => byId(id).value.trim()
    if (READS_VALUE.has(operation)) next.value_path = readJsonField('transform-value-path', [])
    if (operation === 'date_diff' || TWO_LISTS.has(operation)) next.other_path = readJsonField('transform-other-path', [])
    if (TWO_LISTS.has(operation)) {
      next.array_path = readJsonField('transform-array-path', ['items'])
      const keys = readJsonField('transform-keys', null)
      if (Array.isArray(keys) && keys.length) next.keys = keys
    }
    if (operation === 'merge_lists') next.mode = byId('transform-mode').value
    if (operation === 'date_add') next.amount = Math.trunc(Number(byId('transform-amount').value) || 0)
    if (['date_add', 'date_diff', 'date_round'].includes(operation)) next.unit = byId('transform-unit').value
    if (operation === 'date_extract') next.part = byId('transform-part').value
    if (operation === 'date_round') next.rounding = byId('transform-rounding').value
    if (WRITES_DATE.has(operation) && optional('transform-format')) next.format = optional('transform-format')
    if ((WRITES_DATE.has(operation) || operation === 'date_extract' || operation === 'date_diff') && optional('transform-utc-offset')) next.utc_offset = optional('transform-utc-offset')
    if (operation === 'hash') {
      next.algorithm = byId('transform-algorithm').value
      next.encoding = byId('transform-encoding').value
      if (optional('transform-key-env')) next.key_env = optional('transform-key-env')
    }
    if (operation === 'encode') next.codec = byId('transform-codec').value
  }
  if (operation === 'stop_error') {
    const message = byId('transform-template').value.trim()
    if (!message) throw new Error('Write the error message the run stops with.')
    next.template = message
  }
  if (operation === 'respond') {
    // A file is the whole answer: the body fields are hidden then, and not read.
    const asFile = byId('transform-content-type').value === 'file'
    const body = asFile ? '' : byId('transform-template').value
    const path = asFile ? '' : byId('transform-value-path').value.trim()
    if (body.trim() && path) throw new Error('Give the body as text or as a path, not both.')
    if (body.trim()) next.template = body
    if (path) next.value_path = readJsonField('transform-value-path', [])
    const status = Math.trunc(Number(byId('transform-status-code').value) || 200)
    if (status !== 200) next.status_code = status
    if (byId('transform-content-type').value) next.content_type = byId('transform-content-type').value
    if (asFile) {
      const file = byId('transform-file-id').value.trim()
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(file)) throw new Error('Give the file to answer with: the id of a file in the File Vault. A placeholder is not taken.')
      next.file_id = file
      if (byId('transform-file-inline').checked) next.file_inline = true
    }
    const headers = readJsonField('transform-headers', null)
    if (headers && typeof headers === 'object' && Object.keys(headers).length) next.headers = headers
  }
  const output = byId('transform-output').value.trim()
  if (output && !FLOW_OPERATIONS.has(operation)) next.output_field = output
  showTransformFields(operation)
  if (JSON.stringify(node.transform) !== JSON.stringify(next)) ergonomics?.record()
  node.transform = next
  bumpSchema(operation === 'merge_sql' ? 32 : FLOW_OPERATIONS.has(operation) ? 29 : VALUE_OPERATIONS.has(operation) ? 28 : LIST_OPERATIONS.has(operation) ? 27 : 14)
  markDirty()
}

function renderHttpTrace(node) {
  const panel = byId('http-node-trace')
  if (!panel) return
  if (node?.kind !== 'http') {
    panel.textContent = 'Select a run to inspect this HTTP node.'
    return
  }
  const step = state.runView?.steps?.find(item => item.node_id === node.id)
  const pages = describePages(step?.output)
  panel.textContent = step
    ? (pages ? pages + '\n' : '') + JSON.stringify({ state: step.state, output: step.output, failure: step.failure }, null, 2)
    : 'Select a run to inspect this HTTP node.'
}

function renderTransformTrace(node) {
  const panel = byId('transform-node-trace')
  if (!panel) return
  if (node?.kind !== 'transform') {
    panel.textContent = 'Select a run to inspect this transform node.'
    return
  }
  const step = state.runView?.steps?.find(item => item.node_id === node.id)
  panel.textContent = step
    ? JSON.stringify({ state: step.state, output: step.output, failure: step.failure }, null, 2)
    : 'Select a run to inspect this transform node.'
}

// A note says what a node is for. It is kept with the node and a run does not read it.
function storeNotes() {
  const node = selectedNode()
  if (!node) return
  const text = byId('node-notes').value
  if (!text.trim()) {
    byId('node-notes-in-flow').checked = false
    if (node.notes !== undefined || node.notes_in_flow) {
      delete node.notes
      delete node.notes_in_flow
      markDirty()
    }
    return
  }
  if ([...text].length > 2000) throw new Error('A note is at most 2000 characters.')
  const shown = byId('node-notes-in-flow').checked
  if (node.notes === text && Boolean(node.notes_in_flow) === shown) return
  node.notes = text
  if (shown) node.notes_in_flow = true
  else delete node.notes_in_flow
  // Notes on a node arrived with the options of schema 31.
  bumpSchema(31)
  markDirty()
}

function storeResilience() {
  const node = selectedNode()
  if (!node || node.kind === 'manual' || node.kind === 'trigger') return
  const retries = byId('node-max-retries').value
  const backoff = byId('node-backoff-ms').value
  const onError = byId('node-on-error').value
  if (retries === '' && backoff === '') {
    if (node.retry) {
      delete node.retry
      markDirty()
    }
  } else {
    const maxRetries = Number(retries || 0)
    const backoffMs = Number(backoff || 0)
    if (!Number.isInteger(maxRetries) || maxRetries < 0 || maxRetries > 4) throw new Error('Max retries must be an integer from 0 to 4.')
    if (!Number.isInteger(backoffMs) || backoffMs < 0 || backoffMs > 5000) throw new Error('Retry backoff must be an integer from 0 to 5000 ms.')
    node.retry = { max_retries: maxRetries, backoff_ms: backoffMs }
    markDirty()
  }
  if (!onError || onError === 'fail') {
    if (node.on_error) {
      delete node.on_error
      markDirty()
    }
  } else if (node.on_error !== onError) {
    node.on_error = onError
    markDirty()
  }
  if (node.retry || node.on_error) bumpSchema(12)
  if (state.doc.item_mode) {
    for (const [id, field] of [
      ['node-execute-once', 'execute_once'],
      ['node-always-output-data', 'always_output_data'],
    ]) {
      const enabled = byId(id).checked
      if (enabled === !!node[field]) continue
      if (enabled) node[field] = true
      else delete node[field]
      markDirty()
    }
  }
}

function storeNodePermission() {
  const node = selectedNode()
  if (!node) return
  const value = byId('node-permission-mode').value
  if (!value) {
    if (node.permission_mode) {
      delete node.permission_mode
      markDirty()
    }
    return
  }
  if (node.permission_mode !== value) {
    node.permission_mode = value
    markDirty()
  }
}

function storeLlm() {
  const node = selectedNode()
  if (node?.kind !== 'llm') return
  const provider = byId('llm-provider').value
  if (!provider) throw new Error('Select a registered model provider.')
  const prompt = byId('llm-prompt').value.trim()
  const pathText = byId('llm-prompt-path').value.trim()
  const path = pathText ? readKeyPath(pathText, 'Enter the prompt path as a JSON list of keys.') : null
  if (!prompt && !path) throw new Error('Enter a prompt, a prompt path, or both.')
  const output = byId('llm-output').value.trim() || 'reply'
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(output)) throw new Error('Use an output field with 1–64 letters, digits, hyphens or underscores.')
  const skill = byId('llm-skill').value.trim()
  if (skill && !/^[A-Za-z0-9_-]{1,64}$/.test(skill)) throw new Error('Use a skill ID with 1–64 letters, digits, hyphens or underscores.')
  const model = byId('llm-model').value.trim()
  node.model = {
    provider_id: provider,
    ...(model ? { model_id: model } : {}),
    ...(skill ? { skill_id: skill } : {}),
    ...(prompt ? { prompt } : {}),
    ...(path ? { prompt_path: path } : {}),
    output_field: output,
  }
  markDirty()
}

function fillSelect(id, values, placeholder) {
  const select = byId(id)
  if (!select) return
  const current = select.value
  select.replaceChildren()
  select.add(new Option(placeholder, ''))
  for (const [value, label] of values) select.add(new Option(label, value))
  if ([...select.options].some(option => option.value === current)) select.value = current
}

function fillAgentSelects() {
  const profiles = agents.profiles().map(profile => [profile.id, `${profile.name} · ${profile.harness.replaceAll('_', ' ')}`])
  const providerOptions = providers.providers().map(provider => [provider.id, `${provider.name} · ${provider.classification} · ${provider.locality}`])
  fillSelect('agent-node-profile', profiles, 'Inline agent')
  fillSelect('agent-node-provider', providerOptions, 'Profile default')
  fillSelect('agent-node-fallback', providerOptions, 'None')
  picker.refresh()
  fillSelect('agent-create-provider', providerOptions, 'Auto route')
  fillSelect('agent-create-fallback', providerOptions, 'None')
}

function storeAgent() {
  const node = selectedNode()
  if (node?.kind !== 'agent') return
  const profile = byId('agent-node-profile').value
  const skills = byId('agent-node-skills').value.split(',').map(item => item.trim()).filter(Boolean)
  if (skills.some(id => !/^[A-Za-z0-9_-]{1,64}$/.test(id))) throw new Error('Use skill IDs with 1–64 letters, digits, hyphens or underscores.')
  const output = byId('agent-node-output').value.trim() || 'reply'
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(output)) throw new Error('Use an output field with 1–64 letters, digits, hyphens or underscores.')
  const depth = byId('agent-node-depth').value.trim()
  const agentTools = nodeAgentTools.read()
  const toolTurns = byId('agent-node-tool-turns').value.trim()
  const sandbox = byId('agent-node-sandbox').value
  const prompt = byId('agent-node-prompt').value.trim()
  const instructions = byId('agent-node-instructions').value.trim()
  node.agent_id = profile || undefined
  node.agent = {
    ...(profile ? { profile_id: profile } : {}),
    ...(byId('agent-node-harness').value ? { harness: byId('agent-node-harness').value } : {}),
    ...(byId('agent-node-provider').value ? { provider_id: byId('agent-node-provider').value } : {}),
    ...(byId('agent-node-fallback').value ? { fallback_provider_id: byId('agent-node-fallback').value } : {}),
    ...(byId('agent-node-class').value ? { routing_classification: byId('agent-node-class').value } : {}),
    ...(byId('agent-node-locality').value ? { routing_locality: byId('agent-node-locality').value } : {}),
    ...(skills.length ? { skill_ids: skills } : {}),
    ...(instructions ? { system_instructions: instructions } : {}),
    ...(prompt ? { prompt } : {}),
    // The form has no field for these three; a node that has them keeps them.
    ...(!prompt && node.agent?.prompt_path?.length ? { prompt_path: node.agent.prompt_path } : {}),
    ...(node.agent?.timeout_ms ? { timeout_ms: node.agent.timeout_ms } : {}),
    ...(node.agent?.allowed_skills ? { allowed_skills: node.agent.allowed_skills } : {}),
    ...(depth ? { max_depth: Number(depth) } : {}),
    ...(agentTools === undefined ? {} : { allowed_tools: agentTools }),
    ...(toolTurns ? { max_tool_iterations: Number(toolTurns) } : {}),
    ...(sandbox ? { sandbox } : {}),
    output_field: output,
  }
  if (!node.agent.profile_id && !node.agent.provider_id && !node.agent.harness) {
    throw new Error('Select an agent profile, harness, or provider.')
  }
  markDirty()
}

// A schedule such as "TZ=America/Sao_Paulo 0 9 * * *" as its zone and its line.
function splitScheduleZone(schedule) {
  const found = /^(?:CRON_)?TZ=(\S+)\s+(.*)$/.exec(schedule.trim())
  return found ? [found[1], found[2]] : ['', schedule]
}

function storeTrigger() {
  const node = selectedNode()
  if (node?.kind !== 'trigger') return
  const triggerType = byId('trigger-type').value
  byId('trigger-timezone-label').hidden = triggerType !== 'schedule'
  byId('trigger-response-label').hidden = triggerType !== 'webhook'
  byId('trigger-webhook-options').hidden = triggerType !== 'webhook'
  const trigger = { trigger_type: triggerType }
  if (triggerType === 'schedule') {
    const schedule = byId('trigger-schedule').value.trim()
    if (!schedule) throw new Error('Enter a schedule such as @every 15m.')
    const zone = byId('trigger-timezone').value.trim()
    if (zone && /\s/.test(zone)) throw new Error('A time zone is a name such as America/Sao_Paulo or an offset such as -03:00.')
    const relativeRepeat = /^(?:every\s+)?\d+[smhd](?:\s*\d+[smhd])*$/i
    const namedInterval = /^(?:every\s+)?(?:\d+\s*)?(?:mins?|minutes?|hrs?|hours?|days?)$/i
    if (zone && (/^(@every |interval:)/.test(schedule) || relativeRepeat.test(schedule) || namedInterval.test(schedule))) {
      throw new Error('A time zone applies to a cron line such as 0 9 * * *, not to an interval. Clear the time zone or write a cron line.')
    }
    if (zone && /^in(?:\s|:)/i.test(schedule)) {
      throw new Error('A time zone applies to a cron line or to at:, not to a length of time such as in:30m. Clear the time zone.')
    }
    if (zone && /^(?:at:|\d{4}-\d{2}-\d{2}[Tt ])/.test(schedule)
        && /(?:[zZ]|[+-]\d\d(?::?\d\d)?)$/.test(schedule)) {
      throw new Error('A one-shot time has its own offset or the time zone below, not both. Clear one of the two.')
    }
    // A zone typed into the line itself is kept as typed.
    trigger.schedule = zone && !/^(?:CRON_)?TZ=/.test(schedule) ? 'TZ=' + zone + ' ' + schedule : schedule
  }
  if (triggerType === 'webhook') {
    const path = byId('trigger-path').value.trim()
    if (!path) throw new Error('Enter a webhook path.')
    trigger.path = path
    trigger.method = byId('trigger-method').value
    const secret = byId('trigger-secret').value.trim()
    if (secret) trigger.secret_env = secret
    // Absent means what webhooks always did: answer when the run ends, with a summary.
    const answer = byId('trigger-response-mode').value
    if (answer) trigger.response_mode = answer
    // What the webhook asks of its callers. Left out when nothing is asked, so
    // that a webhook saved before these options is written as it was.
    const listed = id => byId(id).value.split(',').map(item => item.trim()).filter(Boolean)
    const options = {}
    const auth = byId('trigger-auth').value
    if (auth) {
      if (!secret) throw new Error('Basic, JWT and signature sign-in need the secret environment variable.')
      options.auth = auth
    }
    // The header is named only for the sign-in that reads it; left empty, the usual one is read.
    const signatureHeader = byId('trigger-signature-header').value.trim()
    const signatureTime = byId('trigger-signature-time').value
    if (auth === 'signature' && signatureTime) options.signature_time = signatureTime
    else if (auth === 'signature' && signatureHeader) options.signature_header = signatureHeader
    if (listed('trigger-allowed-ips').length) options.allowed_ips = listed('trigger-allowed-ips')
    if (listed('trigger-allowed-origins').length) options.allowed_origins = listed('trigger-allowed-origins')
    if (byId('trigger-raw-body').checked) options.raw_body = true
    if (byId('trigger-accept-files').checked) {
      if (options.raw_body) throw new Error('A webhook hands its body on as text or takes files, not both. Untick one.')
      if (auth === 'signature') throw new Error('A webhook that takes files cannot sign callers in by a body signature. Pick another sign-in or untick files.')
      if (!secret && !options.allowed_ips) throw new Error('A webhook that takes files needs the secret environment variable or allowed addresses.')
      options.files = true
    }
    if (Object.keys(options).length) trigger.options = options
  }
  node.trigger = trigger
  if (trigger.response_mode) bumpSchema(29)
  // Sign-in, address and origin lists and the raw body arrived with schema 30.
  if (trigger.options) bumpSchema(30)
  markDirty()
}

function storeMemory() {
  const node = selectedNode()
  if (node?.kind !== 'memory') return
  const operation = byId('memory-node-operation').value
  const memory = {
    operation,
    namespace: byId('memory-node-namespace').value.trim() || 'studio',
    scope: byId('memory-node-scope').value.trim() || 'workspace',
  }
  const key = byId('memory-node-key').value.trim()
  if (key) memory.key = key
  const tags = byId('memory-node-tags').value.split(',').map(item => item.trim()).filter(Boolean)
  if (tags.length) memory.tags = tags
  if (operation === 'write') {
    const raw = byId('memory-node-value').value.trim()
    // A node that writes a field of its input has a path and no value: it stays as it is.
    if (!raw && node.memory?.value_path?.length) memory.value_path = node.memory.value_path
    else if (!raw) throw new Error('Enter a memory value.')
    else try { memory.value = JSON.parse(raw) } catch { memory.value = raw }
  }
  if (operation === 'search') {
    const query = byId('memory-node-query').value.trim()
    if (query) memory.query = query
  }
  if ((operation === 'read' || operation === 'write' || operation === 'delete') && !memory.key) {
    throw new Error('Enter a memory key.')
  }
  node.memory = memory
  markDirty()
}

function fillCheckpointSelects() {
  const providerOptions = providers.providers().map(provider => [provider.id, `${provider.name} · ${provider.classification} · ${provider.locality}`])
  const agentOptions = agents.profiles().map(profile => [profile.id, `${profile.name} · ${profile.harness.replaceAll('_', ' ')}`])
  fillSelect('checkpoint-provider', providerOptions, 'Keep current')
  fillSelect('checkpoint-agent', agentOptions, 'Keep current')
}

function storeCheckpoint() {
  const node = selectedNode()
  if (node?.kind !== 'checkpoint') return
  const label = byId('checkpoint-label').value.trim()
  if (!label) throw new Error('Enter a checkpoint label.')
  const checkpoint = {
    label,
    action: byId('checkpoint-action').value || 'save',
  }
  if (byId('checkpoint-provider').value) checkpoint.target_provider_id = byId('checkpoint-provider').value
  if (byId('checkpoint-agent').value) checkpoint.target_agent_id = byId('checkpoint-agent').value
  if (byId('checkpoint-class').value) checkpoint.target_classification = byId('checkpoint-class').value
  if (byId('checkpoint-locality').value) checkpoint.target_locality = byId('checkpoint-locality').value
  if (node.checkpoint?.memory_keys) checkpoint.memory_keys = node.checkpoint.memory_keys
  node.checkpoint = checkpoint
  markDirty()
}

function switchOutputBranches(binding, onError) {
  const branches = (binding?.rules ?? []).map(rule => rule.branch)
  if (binding?.item_routing !== 'discard_unmatched') branches.push(binding?.default_branch ?? 'default')
  if (onError === 'route_error' && !branches.includes('error')) branches.push('error')
  return branches
}

function storeSwitch() {
  const node = selectedNode()
  if (node?.kind !== 'switch') return
  const rules = JSON.parse(byId('switch-rules').value || '[]')
  if (!Array.isArray(rules) || !rules.length) throw new Error('Enter at least one switch rule.')
  const defaultBranch = byId('switch-default').value.trim() || 'default'
  const routing = state.doc.item_mode ? byId('switch-item-routing').value : ''
  const binding = { rules, default_branch: defaultBranch, ...(routing ? { item_routing: routing } : {}) }
  if (routing === 'discard_unmatched') {
    const outputs = new Set(switchOutputBranches(binding))
    if (state.doc.edges.some(edge => edge.from === node.id && edge.from_port !== 'error' && !outputs.has(edge.from_port))) {
      throw new Error('Disconnect the default branch before discarding unmatched items.')
    }
  }
  node.switch = binding
  markDirty()
}

function storeSubworkflow() {
  const node = selectedNode()
  if (node?.kind !== 'subworkflow') return
  const workflowId = byId('subworkflow-id').value.trim()
  if (!workflowId) throw new Error('Enter a target workflow ID.')
  const mapText = byId('subworkflow-map').value.trim()
  const inputMap = mapText ? JSON.parse(mapText) : undefined
  const mode = byId('subworkflow-mode').value
  const depth = Number(byId('subworkflow-depth').value || 4)
  node.subworkflow = {
    workflow_id: workflowId,
    ...(inputMap ? { input_map: inputMap } : {}),
    ...(mode ? { permission_mode: mode } : {}),
    max_depth: depth,
  }
  markDirty()
}

function storeMcpTool() {
  const node = selectedNode()
  if (node?.kind !== 'mcp_tool') return
  const connector = byId('mcp-tool-connector').value
  if (!connector) throw new Error('Select an MCP connector.')
  const tool = byId('mcp-tool-name').value.trim()
  const rawArguments = byId('mcp-tool-arguments').value.trim()
  let toolArguments = null
  if (rawArguments) {
    try { toolArguments = JSON.parse(rawArguments) } catch { throw new Error('MCP arguments must be valid JSON.') }
    if (!toolArguments || typeof toolArguments !== 'object' || Array.isArray(toolArguments)) throw new Error('MCP arguments must be a JSON object.')
  }
  const timeout = Number(byId('mcp-tool-timeout').value)
  node.mcp_tool = {
    connector_id: connector,
    ...(tool ? { tool_name: tool } : {}),
    ...(toolArguments ? { arguments: toolArguments } : {}),
    ...(node.mcp_tool?.arguments_path ? { arguments_path: node.mcp_tool.arguments_path } : {}),
    ...(timeout ? { timeout_ms: timeout } : {}),
    ...(byId('mcp-tool-fail').checked ? { fail_on_error: true } : {}),
  }
  markDirty()
}

let agentToolCatalog = null
async function loadAgentToolCatalog() {
  try {
    agentToolCatalog ??= await request('/api/agent-tools', undefined, 'GET')
  } catch { return }
  const hint = byId('agent-node-tools-hint')
  const names = agentToolCatalog.tools.map(tool => tool.id).join(', ')
  const gates = [
    agentToolCatalog.workspace_configured ? null : 'file tools need REDDINGTON_AGENT_WORKSPACE',
    agentToolCatalog.shell_enabled ? null : 'shell_run needs REDDINGTON_AGENT_SHELL=1',
  ].filter(Boolean)
  const compute = agentToolCatalog.tools.some(tool => tool.id === 'compute_run')
    ? ' The compute_* tools reach a remote machine only while a person keeps a session open on it (Explorer > Integrations > Compute hosts).' : ''
  hint.textContent = `Available: ${names}.${gates.length ? ` Off on this server: ${gates.join('; ')}.` : ''}${compute}`
  // What a sandbox of the run means here: only as much as this server can give.
  const isolation = agentToolCatalog.sandbox
  if (!isolation) return
  const kept = {
    none: 'a folder of its own; commands still run as the server\'s user',
    user: 'a folder and a Linux user of its own',
    namespaces: `a folder, a Linux user, /tmp and process list of its own${isolation.network ? '' : ', and no network'}`,
  }[isolation.offered] ?? isolation.offered
  const forced = isolation.scope === 'run' ? ' This server puts every agent in a sandbox of its run.' : ''
  byId('agent-node-sandbox-hint').textContent = `A sandbox of the run gives the file and shell tools ${kept}.${forced}`
}

async function discoverMcpTools() {
  const connector = byId('mcp-tool-connector').value
  if (!connector) throw new Error('Select an MCP connector.')
  const found = await request(`/api/mcp-connectors/${encodeURIComponent(connector)}/tools`, {})
  const options = byId('mcp-tool-options')
  options.replaceChildren(...(found.tools ?? []).map(tool => {
    const option = document.createElement('option')
    option.value = tool.name
    option.label = tool.description ?? ''
    return option
  }))
  message(`${found.tools?.length ?? 0} MCP tools discovered on ${connector}.`)
}

function renderSwitchTrace(nodeId) {
  const panel = byId('switch-node-trace')
  if (!panel) return
  const trace = (state.runView?.switch_traces ?? []).find(item => item.node_id === nodeId)
  panel.textContent = trace
    ? JSON.stringify(trace, null, 2)
    : state.run ? 'No switch decision for this node yet.' : 'Select a run to inspect this switch.'
}

function renderSubworkflowTrace(nodeId) {
  const panel = byId('subworkflow-node-trace')
  if (!panel) return
  const trace = (state.runView?.subworkflow_traces ?? []).find(item => item.node_id === nodeId)
  panel.textContent = trace
    ? JSON.stringify(trace, null, 2)
    : state.run ? 'No nested trace for this subworkflow yet.' : 'Select a run to inspect this subworkflow.'
}

function renderSwitchAndSubworkflowTraces(view) {
  const switchList = byId('switch-trace-list')
  const subList = byId('subworkflow-trace-list')
  if (switchList) {
    switchList.replaceChildren()
    const traces = view?.switch_traces ?? []
    if (!traces.length) {
      const empty = document.createElement('li')
      empty.textContent = 'No switch decisions in this run.'
      switchList.append(empty)
    } else {
      for (const trace of traces) {
        const item = document.createElement('li')
        item.textContent = `${trace.node_id} → ${trace.branch}${trace.matched_rule == null ? ' · default' : ` · rule ${trace.matched_rule}`}`
        switchList.append(item)
      }
    }
  }
  if (subList) {
    subList.replaceChildren()
    const traces = view?.subworkflow_traces ?? []
    if (!traces.length) {
      const empty = document.createElement('li')
      empty.textContent = 'No nested subworkflow traces in this run.'
      subList.append(empty)
    } else {
      for (const trace of traces) {
        const item = document.createElement('li')
        item.textContent = `${trace.node_id} · ${trace.workflow_id} · depth ${trace.depth} · ${trace.status} · ${(trace.steps ?? []).map(step => step.id).join(' → ')}`
        subList.append(item)
      }
    }
  }
}

function addTriggerNode(binding) {
  if (!state.doc || state.doc.schema_version === 2) return
  storeInspector()
  const root = state.doc.nodes.find(node => node.kind === 'manual' || node.kind === 'trigger')
  if (state.doc.schema_version < 9) {
    state.doc.schema_version = 9
    state.doc.edges = state.doc.edges.map(edge => ({
      ...edge,
      from_port: edge.from_port ?? 'main',
      to_port: edge.to_port ?? 'main',
    }))
  }
  if (root) {
    root.kind = 'trigger'
    root.trigger = binding
    delete root.fields
    selectOnlyId(root.id)
    markDirty()
    draw()
    return
  }
  addNode({ kind: 'trigger', trigger: binding })
}

function fillRoutineSelect() {
  const select = byId('routine-inspector-id')
  if (!select) return
  const current = select.value
  select.replaceChildren()
  select.add(new Option('Select a routine', ''))
  for (const routine of workspace.routines()) {
    select.add(new Option(`${routine.name} · ${routine.id}`, routine.id))
  }
  if ([...select.options].some(option => option.value === current)) select.value = current
}

async function renderWorkspacePanels() {
  const historyList = byId('routine-history-list')
  const memoryList = byId('memory-activity-list')
  if (!historyList || !memoryList) return
  await workspace.refresh()
  historyList.replaceChildren()
  memoryList.replaceChildren()
  for (const routine of workspace.routines()) {
    const runs = await workspace.history(routine.id)
    for (const run of runs.slice(0, 4)) {
      const item = document.createElement('li')
      item.textContent = `${routine.name} · ${run.trigger_source} · ${run.status}${run.duration_ms != null ? ` · ${run.duration_ms}ms` : ''}${run.summary ? ` · ${run.summary}` : ''}`
      historyList.append(item)
    }
  }
  if (!historyList.children.length) {
    const empty = document.createElement('li')
    empty.textContent = 'No routine runs yet.'
    historyList.append(empty)
  }
  for (const entry of workspace.memory()) {
    const item = document.createElement('li')
    item.textContent = `${entry.namespace}/${entry.key} · ${typeof entry.value === 'string' ? entry.value : JSON.stringify(entry.value)}`
    memoryList.append(item)
  }
  if (!memoryList.children.length) {
    const empty = document.createElement('li')
    empty.textContent = 'No workspace memory yet.'
    memoryList.append(empty)
  }
}

function renderSideChat() {
  const select = byId('side-chat-thread')
  const list = byId('side-chat-messages')
  if (!select || !list) return
  const current = sideChat.thread()?.id ?? ''
  select.replaceChildren()
  if (!sideChat.threads().length) select.add(new Option('No side threads', ''))
  for (const thread of sideChat.threads()) select.add(new Option(thread.title, thread.id))
  if ([...select.options].some(option => option.value === current)) select.value = current
  list.replaceChildren()
  for (const message of sideChat.messages()) {
    const item = document.createElement('li')
    item.textContent = `${message.role}: ${message.content}`
    list.append(item)
  }
  if (!list.children.length) {
    const empty = document.createElement('li')
    empty.textContent = 'No side chat messages yet.'
    list.append(empty)
  }
}

async function refreshSideChat() {
  await sideChat.refresh(state.doc?.id)
  if (!sideChat.thread() && sideChat.threads()[0]) await sideChat.openThread(sideChat.threads()[0].id)
  renderSideChat()
}

async function waitForRun(id) {
  for (let attempt = 0; attempt < 80; attempt++) {
    const run = await readWorkflowApi(`/api/runs/${id}`)
    if (terminal.has(run.state) || run.state === 'failed') return run
    await new Promise(resolve => setTimeout(resolve, 100))
  }
  return readWorkflowApi(`/api/runs/${id}`)
}

async function inspectRoutineResult(result) {
  if (result.plan) byId('plan-preview').textContent = JSON.stringify(result.plan, null, 2)
  if (result.run_id) {
    await watch(result.run_id)
    await waitForRun(result.run_id)
  }
  await renderWorkspacePanels()
  await explorer.refresh()
  if (views.mode() === 'canvas') views.apply('split')
  const history = byId('routine-inspector-history')
  if (history) history.textContent = JSON.stringify(result.history, null, 2)
}

async function renderDelegationTraces(runId) {
  const list = byId('delegation-trace-list')
  if (!list) return
  if (!runId) {
    state.traces = []
    list.replaceChildren()
    return
  }
  const traces = await agents.traces(runId)
  if (state.run !== runId) return
  state.traces = traces
  list.replaceChildren()
  if (!traces.length) {
    const empty = document.createElement('li')
    empty.textContent = 'No agent steps in this run.'
    list.append(empty)
  } else {
    for (const trace of traces) {
      const item = document.createElement('li')
      item.textContent = `${trace.node_id} · ${trace.agent_name ?? trace.agent_id ?? 'agent'} · ${trace.provider_id ?? 'unresolved'} · ${trace.permission_mode.replaceAll('_', ' ')} · ${trace.status.replaceAll('_', ' ')}`
      if (trace.status === 'awaiting_approval') item.textContent += ' · approval gate pending'
      list.append(item)
    }
  }
  if (selectedNode()?.kind === 'agent') renderAgentTrace(selectedNode().id, traces)
}

function renderAgentTrace(nodeId, traces) {
  const panel = byId('agent-node-trace')
  if (!panel) return
  const trace = (traces ?? state.traces ?? []).find(item => item.node_id === nodeId)
  panel.textContent = trace
    ? JSON.stringify(trace, null, 2)
    : state.run ? 'No delegation trace for this agent yet.' : 'Select a run to inspect this agent.'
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
  if (state.doc.item_mode) {
    const byPosition = byId('join-item-merge').value === 'position'
    if (byPosition !== !!node.item_merge_by_index) {
      if (byPosition) node.item_merge_by_index = true
      else delete node.item_merge_by_index
      markDirty()
    }
  } else {
    const first = byId('join-legacy-output').value === 'first'
    if (first !== !!node.join_first_produced) {
      if (first) {
        node.join_first_produced = true
        bumpSchema(32)
      } else delete node.join_first_produced
      markDirty()
    }
  }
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

function showNodeVersion(node) {
  const control = byId('node-version')
  const wait = node?.kind === 'wait'
  const deadline = wait && (node.wait_until_ms || (node.wait_for_signal && node.wait_ms))
  const inferred = deadline ? 3 : wait && node.wait_for_signal ? 2 : 1
  byId('node-version-control').hidden = !node
  control.options[0].textContent = `From saved settings (version ${inferred})`
  control.value = node?.node_version ?? ''
  for (const value of ['2', '3']) {
    const option = control.querySelector(`option[value="${value}"]`)
    option.disabled = option.hidden = !wait
  }
  const pin = node?.node_version
  byId('wait-mode').querySelector('option[value="date"]').disabled = wait && pin > 0 && pin < 3
  byId('wait-mode').querySelector('option[value="signal"]').disabled = wait && pin === 1
  byId('wait-signal-limit').disabled = wait && pin > 0 && pin < 3
}

function storeNodeVersion() {
  const node = selectedNode()
  if (!node) return
  const selected = byId('node-version').value
  const version = selected ? Number(selected) : undefined
  if (version === node.node_version) return
  if (version && node.kind === 'wait') {
    const mode = byId('wait-mode').value
    const deadline = mode === 'date' || (mode === 'signal' && byId('wait-signal-limit').value !== 'none')
    if ((version < 3 && deadline) || (version === 1 && mode === 'signal')) {
      showNodeVersion(node)
      throw new Error('Choose a wait mode supported by that version before pinning it.')
    }
  }
  if (version) {
    node.node_version = version
    bumpSchema(32)
  } else delete node.node_version
  showNodeVersion(node)
  markDirty()
}

function showWaitSettings() {
  const mode = byId('wait-mode').value
  const signal = mode === 'signal'
  const timing = signal ? byId('wait-signal-limit').value : mode
  byId('wait-signal-limit-control').hidden = !signal
  byId('wait-duration-control').hidden = byId('wait-duration').disabled = timing !== 'duration'
  byId('wait-until-control').hidden = byId('wait-until').disabled = timing !== 'date'
}

function storeWait(allowIncomplete = false) {
  const node = selectedNode()
  if (node?.kind !== 'wait') return
  const mode = byId('wait-mode').value
  const signal = mode === 'signal'
  const timing = signal ? byId('wait-signal-limit').value : mode
  let duration, until
  if (timing === 'duration') {
    const raw = byId('wait-duration').value
    duration = Number(raw)
    if (!/^\d+$/.test(raw) || duration < 1 || duration > maxWaitMs) {
      throw new Error('Enter a whole wait duration from 1 to 86,400,000 milliseconds.')
    }
  }
  if (timing === 'date') {
    const date = byId('wait-until')
    if (allowIncomplete && !date.value) return
    until = Date.parse(date.value + 'Z')
    if (!date.checkValidity() || !Number.isSafeInteger(until) || until < 1 || until > 253402300799999) {
      throw new Error('Enter a valid UTC date and time for this wait.')
    }
  }
  if (node.wait_ms === duration && node.wait_until_ms === until && Boolean(node.wait_for_signal) === signal) return
  if (duration === undefined) delete node.wait_ms
  else node.wait_ms = duration
  if (until === undefined) delete node.wait_until_ms
  else node.wait_until_ms = until
  if (signal) node.wait_for_signal = true
  else delete node.wait_for_signal
  if (signal || until !== undefined) bumpSchema(32)
  showNodeVersion(node)
  markDirty()
}

async function save() {
  storeInspector()
  if (state.doc.schema_version >= 5) {
    for (const node of state.doc.nodes) {
      if (node.kind === 'manual' || node.kind === 'trigger') continue
      for (const port of node.inputs ?? ['main']) {
        if (!state.doc.edges.some(edge => edge.to === node.id && edge.to_port === port)) {
          throw new Error(`Connect ${node.id} · ${port} to a source output.`)
        }
      }
    }
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'llm')) {
    if (!node.model?.provider_id) throw new Error(`Select a model provider for ${node.id}.`)
    if (!node.model.prompt && !node.model.prompt_path) throw new Error(`Enter a prompt for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'trigger')) {
    if (!node.trigger?.trigger_type) throw new Error(`Configure the trigger for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'memory')) {
    if (!node.memory?.operation || !node.memory?.namespace) throw new Error(`Configure memory for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'checkpoint')) {
    if (!node.checkpoint?.label) throw new Error(`Configure the checkpoint for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'agent')) {
    if (!node.agent?.profile_id && !node.agent?.provider_id && !node.agent?.harness) {
      throw new Error(`Configure an agent profile for ${node.id}.`)
    }
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'compare')) {
    if ((node.compare?.candidates ?? []).length < 2) throw new Error(`Add at least two candidates for ${node.id}.`)
    if (!node.compare?.prompt && !node.compare?.prompt_path) throw new Error(`Enter a prompt for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'http')) {
    if (!node.http?.url) throw new Error(`Enter a URL for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'transform')) {
    if (!node.transform?.operation) throw new Error(`Choose a transform operation for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'knowledge')) {
    if (!node.knowledge?.operation) throw new Error(`Choose a knowledge operation for ${node.id}.`)
    if (node.knowledge.operation === 'search' && !node.knowledge.query) throw new Error(`Enter a knowledge query for ${node.id}.`)
    if (node.knowledge.operation === 'ingest' && !node.knowledge.title) throw new Error(`Enter a knowledge title for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'crew')) {
    if ((node.crew?.members ?? []).length < 2) throw new Error(`Add at least two crew members for ${node.id}.`)
    if (!node.crew?.task_prompt) throw new Error(`Enter a crew task prompt for ${node.id}.`)
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'router')) {
    if (!(node.router?.provider_chain ?? []).length) throw new Error(`Add at least one provider for ${node.id}.`)
    if (node.router?.strategy === 'content_route' && !(node.router?.rules ?? []).length) {
      throw new Error(`Add at least one content-route rule for ${node.id}.`)
    }
  }
  for (const node of state.doc.nodes.filter((node) => node.kind === 'human_input')) {
    if (!(node.human_input?.fields ?? []).length) throw new Error(`Add at least one form field for ${node.id}.`)
    if (!node.human_input?.title) throw new Error(`Enter a human input title for ${node.id}.`)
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
  state.doc.permission_mode = byId('permission-mode').value
  dlq?.storeErrorWorkflow()
  limits?.store()
  const versionNote = byId('version-note')?.value.trim()
  // Nothing changed: no new revision, unless a note was typed for one. Storing the
  // inspector marks the document edited every time, so the document itself decides.
  if (state.revision && !versionNote && (!state.dirty || documentText(state.doc) === state.saved)) {
    state.dirty = false
    showRevision()
    return
  }
  const sent = documentText(state.doc)
  const draftScope = { workspace: draftWorkspace(), id: state.doc.id }
  const saved = await request(scoped('/api/workflows'), { workflow: state.doc, expected_revision: state.revision, ...(versionNote ? { version_note: versionNote } : {}) })
  state.revision = saved.revision
  state.saved = sent
  state.dirty = documentText(state.doc) !== sent
  if (state.dirty) markDirty()
  else showRevision()
  await listWorkflows()
  await explorer.refresh()
  if (byId('version-note')) byId('version-note').value = ''
  if (!byId('version-history')?.hidden) await history.refresh()
  message(`Saved revision ${state.revision}.`)
  drafts.saved(draftScope, !state.dirty && draftWorkspace() === draftScope.workspace && state.doc.id === draftScope.id)
    .catch(error => { byId('workflow-draft-status').textContent = error.message })
}

function drawRun(run) {
  state.runView = run
  renderSwitchAndSubworkflowTraces(run)
  if (selectedNode()?.kind === 'switch') renderSwitchTrace(selectedNode().id)
  if (selectedNode()?.kind === 'subworkflow') renderSubworkflowTrace(selectedNode().id)
  const pill = byId('run-state')
  pill.dataset.state = run.state
  const workspace = state.runRead?.workspace
  byId('cancel-run').hidden = terminal.has(run.state) ||
    (workspace && (run.state === 'failed' || document.body.dataset.role === 'viewer'))
  // A run past its keep time is still shown, without what it carried: there is nothing to replay.
  const expired = Number.isInteger(run.expired_ms)
  byId('replay-run').hidden = Boolean(workspace) || !terminal.has(run.state) || Boolean(run.resume_after) || run.used_saved_inputs || expired
  pill.textContent = `#${run.id} · ${run.state.replaceAll('_', ' ')}${run.resume_after ? ' · continued' : ''}${run.used_saved_inputs ? ' · saved inputs' : ''}${expired ? ' · data removed' : ''}`
  limits?.renderRun(run, pill)
  if (expired) pill.title = `The input and outputs of this run were removed by the run keep time on ${new Date(run.expired_ms).toLocaleString()}.`
  if (run.state === 'succeeded') byId('effect-run').value = run.id
  byId('result').textContent = JSON.stringify({
    ...(expired ? { expired: 'The input and outputs of this run were removed by the run keep time.' } : {}),
    output: run.output,
    steps: run.steps.map(({ node_id, state, attempt, output, failure, chosen_port, skipped_by, wake_ms, timer_state, batch, restored }) => ({ node_id, state, attempt,
      ...(restored ? { restored: true } : {}),
      ...(output !== null ? { output } : {}), ...(failure ? { failure } : {}),
      ...(chosen_port ? { chosen_port } : {}), ...(skipped_by ? { skipped_by } : {}),
      ...(timer_state ? { timer_state, ...(wake_ms !== undefined ? { wake_ms } : {}) } : {}),
      ...(batch ? { batch } : {}),
      ...(output?.pinned ? { pinned: true } : {}),
    })),
  }, null, 2)
  renderWaits(run.steps)
  renderBatches(run.steps)
  if (workspace) {
    // Persisted workflow state and the event list are enough for this
    // observer. Keep the legacy auxiliary run endpoints out of this path.
    holdInspector = typingInNodeEditor()
    try { draw() } finally { holdInspector = false }
    return
  }
  workflowMcp.run = run
  renderWorkflowMcp()
  resilience.load(run.id, graph).then(() => resilience.renderInspector(state.selected)).catch(() => {})
  compare.renderRun(run).catch(() => {})
  knowledge?.renderRun(run)
  crew?.renderRun(run)
  router?.renderRun(run)
  humanInput?.renderRun(run)
  loopNode?.renderRun(run)
  outputSchema?.renderRun(run)
  humanInput?.refreshTasks().catch(() => {})
  // A run changes nothing in the document: the form somebody is typing in is left alone.
  holdInspector = typingInNodeEditor()
  try { draw() } finally { holdInspector = false }
  if (profiler?.active() && ['succeeded', 'failed', 'dead_letter'].includes(run.state)) {
    profiler.load(run.id).catch(() => {})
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
    if (displayUtcTime(time, step.wake_ms, true)) {
      const label = step.wait_for_signal ? 'Awaiting resume until' : 'Eligible at'
      item.append(`${step.node_id} · ${label} `, time)
    } else {
      item.append(`${step.node_id} · Awaiting resume`)
    }
    // A wait that is waiting can be ended now: the run carries on from it.
    const run = state.runView?.id
    if (run && (!state.runRead?.workspace || document.body.dataset.role !== 'viewer')) {
      const offer = document.createElement('button')
      offer.type = 'button'
      offer.dataset.waitNode = step.node_id
      offer.textContent = 'Resume now'
      offer.title = 'End this wait now and carry on with the run'
      const scope = draftWorkspace()
      const sameRun = () => state.runView?.id === run && draftWorkspace() === scope
      offer.onclick = action(async () => {
        if (!sameRun()) return
        offer.disabled = true
        try {
          const view = await request(`/api/runs/${run}/waits/${encodeURIComponent(step.node_id)}/resume?workspace_id=${encodeURIComponent(scope)}`, {})
          if (!sameRun()) return
          message(`Wait ${step.node_id} ended.`)
          drawRun(view)
        } finally {
          offer.disabled = false
        }
      })
      item.append(' ', offer)
      if (step.wait_for_signal) {
        const workspace = live?.currentWorkspace()?.id ?? live?.workspaceId?.() ?? 'default'
        item.append(waitWebhookButton({ request, runId: run, workspaceId: workspace, knownNode: step.node_id,
          isCurrent: () => state.runView?.id === run &&
            (live?.currentWorkspace()?.id ?? live?.workspaceId?.() ?? 'default') === workspace }))
      }
    }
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
  line.textContent = event.type
    ? `${event.type}${event.node_id ? ` · ${event.node_id}` : ''}${event.status ? ` · ${event.status}` : ''}`
    : event.node_id ? `${event.kind} · ${event.node_id}` : event.kind
  if (event.approval_generation) line.textContent += ` · #${event.approval_generation} · ${event.operator}`
  if (event.branch) line.textContent += ` · ${event.branch === 'true' ? 'True' : event.branch === 'false' ? 'False' : event.branch}`
  if (event.pinned) line.textContent += ' · Pinned'
  if (event.kind === 'step.switch_selected' && event.decision) line.textContent += ` · Switch ${event.decision}`
  if (event.decision) line.textContent += ` · Branch of ${event.decision}`
  if (event.kind === 'step.batch_checkpoint') {
    const first = event.batch_first + 1
    const last = event.batch_next
    line.textContent += first === last ? ` · Item ${first}` : ` · Items ${first}–${last}`
  }
  if (waitEvents.has(event.kind)) {
    const time = document.createElement('time')
    if (displayUtcTime(time, event.wake_ms, true)) line.append(' · Deadline ', time)
  }
  if (event.kind === 'step.retry_scheduled') {
    const time = document.createElement('time')
    if (displayUtcTime(time, event.wake_ms, true)) line.append(' · Next try ', time)
  }
  byId('events').append(line)
}

async function updateRunEvent(id, source, event) {
  const { workspace } = source
  const currentView = () => state.stream === source && (!workspace || workspace === draftWorkspace())
  if (!currentView()) return
  live?.applyLiveEvent(event, { refresh: !workspace })
  appendEvent(event)
  const kind = event.kind ?? ''
  const finalEvent = event.type === 'run_completed' || terminal.has(kind.slice(4)) || kind === 'run.failed'
  if (workspace) {
    if (!finalEvent && !kind.startsWith('run.') && !kind.startsWith('step.wait_')
      && !kind.startsWith('step.human') && !['approval_required', 'approval_resolved'].includes(event.type)) return
  } else if (!kind.startsWith('run.') && !kind.startsWith('step.')
    && !mcpStepEvents.has(kind) && !graphEvents.has(kind) && !waitEvents.has(kind) && !event.type) return
  const current = await readWorkflowApi(executionScope(`/api/runs/${id}`, workspace))
  if (!currentView()) return
  drawRun(current)
  if (!workspace) {
    await refreshPermissionApprovals(id)
    await renderDelegationTraces(id)
  }
  if (currentView() && finalEvent && (terminal.has(current.state) || (workspace && current.state === 'failed'))) {
    stopStream()
    await refreshHistory()
    if (!workspace) await renderWorkspacePanels()
    else if (workspace === draftWorkspace()) await cloudroom?.refresh()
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

async function inspectDiagnosticTimeline(id, workflow, workspace, _focusWait, isCurrent) {
  const current = () => workspace === draftWorkspace() && isCurrent()
  if (current() && state.doc?.id !== workflow) await openWorkflow(workflow, current, workspace)
  if (current() && state.doc?.id === workflow) {
    await replay.open(id, workspace, current)
    if (current()) triggerNode?.close()
  }
}

async function observeDiagnosticRun(id, workflow, workspace, focusWait, isCurrent) {
  const current = () => workspace === draftWorkspace() && isCurrent()
  if (current() && state.doc?.id !== workflow) await openWorkflow(workflow, current, workspace)
  if (!current() || state.doc?.id !== workflow) return
  triggerNode?.close()
  views.apply('split')
  await watch(id, workspace)
  if (focusWait) requestAnimationFrame(() => {
    if (state.run === id && workspace === draftWorkspace()) byId('run-waits').querySelector('button')?.focus()
  })
}

async function watch(id, workspace = null) {
  stopStream()
  resetWorkflowMcp()
  state.run = id
  const opened = { workspace }
  state.runRead = opened
  const current = () => state.run === id && state.runRead === opened && (!workspace || workspace === draftWorkspace())
  byId('events').replaceChildren()
  const path = executionScope(`/api/runs/${id}`, workspace)
  const run = await readWorkflowApi(path)
  if (!current()) return
  if (workspace) {
    resilience.clear(graph)
    await compare.renderRun(null)
    humanInput?.renderRun(null)
  }
  if (!current()) return
  drawRun(run)
  await refreshPermissionApprovals(workspace ? null : id)
  await renderDelegationTraces(workspace ? null : id)
  if (!current()) return
  if (terminal.has(run.state) || (workspace && run.state === 'failed')) {
    const events = await request(executionScope(`/api/runs/${id}/events`, workspace))
    if (!current()) return
    events.forEach(event => {
      live.applyLiveEvent(event, { refresh: !workspace })
      appendEvent(event)
    })
    await refreshHistory()
    if (!workspace) await live.refreshApprovals()
    return
  }
  const source = { workspace, close: () => live.stopLive() }
  state.stream = source
  if (!workspace) tokenPreview?.watchRun(id)
  const handle = (event) => updateRunEvent(id, source, event)
  const subscription = workspace ? live.watchScopedRun(id, workspace, handle, () => {
    if (!current()) return
    const events = byId('events')
    const gap = document.createElement('li')
    gap.textContent = 'Live history has a gap. Showing events retained by the server.'
    gap.setAttribute('role', 'status')
    events.replaceChildren(gap)
  }) : live.watchRun(id, handle)
  subscription.catch(async (error) => {
    if (state.stream !== source || !current()) return
    stopStream()
    if (workspace) {
      const saved = await readWorkflowApi(path).catch(() => null)
      if (!current()) return
      if (saved) drawRun(saved)
    }
    message(error.message, true)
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
  const opened = state.runRead
  const workspace = opened?.workspace
  if (workspace && workspace !== draftWorkspace()) return
  const route = workspace ? 'diagnostics/cancel' : 'cancel'
  await request(executionScope(`/api/runs/${id}/${route}`, workspace), {})
  if (workspace && (workspace !== draftWorkspace() || opened !== state.runRead)) return
  await watch(id, workspace)
  message(`Run #${id} cancelled.`)
})
byId('replay-run').onclick = action(async () => {
  const replay = await request(`/api/runs/${state.run}/replay`, {})
  await watch(replay.run_id)
  message(`Replay #${replay.run_id} submitted using revision ${replay.revision}.`)
})

byId('new').onclick = () => { if (leaveDocument()) newDocument() }
window.addEventListener('beforeunload', (event) => {
  if (unsavedEdits()) event.preventDefault()
})
byId('workflow-name').oninput = markDirty
byId('fields').onchange = action(() => storeFields())
byId('condition-path').onchange = action(storePredicate)
byId('condition-literal').onchange = action(storePredicate)
byId('node-version').onchange = action(storeNodeVersion)
byId('wait-duration').onchange = action(() => storeWait())
byId('wait-until').onchange = action(() => storeWait())
for (const id of ['wait-mode', 'wait-signal-limit']) {
  byId(id).onchange = action(() => {
    showWaitSettings()
    storeWait(true)
  })
}
byId('batch-path').onchange = action(storeBatch)
byId('batch-size').onchange = action(storeBatch)
byId('condition-tests').onchange = action(storePredicate)
byId('condition-op').onchange = action(() => {
  const op = byId('condition-op').value
  const grouped = GROUP_TESTS.has(op)
  const before = selectedNode()?.predicate
  byId('condition-path-control').hidden = grouped
  byId('condition-tests-control').hidden = !grouped
  byId('condition-literal-control').hidden = grouped || BARE_TESTS.has(op)
  if (grouped && !byId('condition-tests').value.trim()) {
    // A group starts from the test the node had.
    const first = before && !GROUP_TESTS.has(before.op) ? before : { op: 'exists', path: ['value'] }
    byId('condition-tests').value = JSON.stringify([first], null, 2)
  }
  if (!grouped && !byId('condition-path').value.trim()) {
    byId('condition-path').value = JSON.stringify(before?.tests?.[0]?.path ?? ['value'])
  }
  if (!grouped && !BARE_TESTS.has(op)) {
    // Keep what is written where the new comparison can read it.
    try {
      conditionTest(op, ['value'], conditionLiteral(byId('condition-literal').value.trim()))
    } catch {
      byId('condition-literal').value = WHOLE_TESTS.has(op) ? '0' : op === 'eq' || op === 'ne' ? 'true' : '"text"'
    }
  }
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
    edge.from_port = parent?.kind === 'condition'
      ? port ?? 'true'
      : parent?.kind === 'switch'
        ? port ?? parent.switch?.rules?.[0]?.branch ?? parent.switch?.default_branch ?? 'default'
        : 'main'
  }
  if (state.doc.schema_version >= 5) edge.to_port = destination
  return edge
}

function replaceInput(node, port, source, sourcePort) {
  ergonomics?.record()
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

function nodeById(id) {
  return state.doc?.nodes.find((node) => node.id === id)
}

function canConnect(source, target) {
  return Boolean(source && target && source.id !== target.id && target.kind !== 'manual'
    && availableSources(target).some((node) => node.id === source.id))
}

function compatiblePorts(origin) {
  const ports = [...graph.querySelectorAll('.port')]
  return ports.filter((dot) => {
    const node = nodeById(dot.dataset.node)
    if (!node || node.id === origin.node.id) return false
    if (origin.role === 'output') return dot.dataset.role === 'input' && canConnect(origin.node, node)
    return dot.dataset.role === 'output' && canConnect(node, origin.node)
  })
}

function nearestPort(clientX, clientY, candidates) {
  let best = null
  let bestDistance = snapRadius
  for (const dot of candidates) {
    const rect = dot.getBoundingClientRect()
    const dx = clientX - (rect.left + rect.width / 2)
    const dy = clientY - (rect.top + rect.height / 2)
    const distance = Math.hypot(dx, dy)
    if (distance <= bestDistance) {
      best = dot
      bestDistance = distance
    }
  }
  return best
}

function clearPortMarks() {
  for (const dot of graph.querySelectorAll('.port')) {
    dot.classList.remove('is-valid', 'is-snap')
  }
}

function updateConnectPreview(clientX, clientY) {
  if (!connecting) return
  const snap = nearestPort(clientX, clientY, connecting.targets)
  for (const dot of connecting.targets) dot.classList.toggle('is-snap', dot === snap)
  connecting.snap = snap
  const cursor = clientToCanvas(clientX, clientY)
  const originNode = connecting.node
  let start
  let end
  if (connecting.role === 'output') {
    start = outputAnchor(originNode, connecting.port)
    end = snap ? inputAnchor(nodeById(snap.dataset.node), snap.dataset.port) : cursor
  } else {
    start = snap ? outputAnchor(nodeById(snap.dataset.node), snap.dataset.port) : cursor
    end = inputAnchor(originNode, connecting.port)
  }
  connecting.preview.setAttribute('d', wirePath(start, end))
  connecting.preview.classList.toggle('is-snapped', Boolean(snap))
}

function finishConnect(commit) {
  if (!connecting) return
  const snap = connecting.snap
  const origin = connecting
  connecting = null
  viewport.classList.remove('is-connecting')
  clearPortMarks()
  origin.preview.remove()
  if (!commit || !snap) {
    drawWires()
    return
  }
  const other = nodeById(snap.dataset.node)
  if (origin.role === 'output') {
    replaceInput(other, snap.dataset.port, origin.node.id, origin.port === 'main' ? undefined : origin.port)
  } else {
    replaceInput(origin.node, origin.port, other.id, snap.dataset.port === 'main' ? undefined : snap.dataset.port)
  }
  renderInspector()
}

function startConnect(node, role, port, event) {
  if (!state.doc || connecting) return
  select(node)
  const preview = document.createElementNS(svg, 'path')
  preview.classList.add('wire-preview')
  connecting = { node, role, port, preview, targets: [], snap: null, pointerId: event.pointerId }
  connecting.targets = compatiblePorts(connecting)
  for (const dot of connecting.targets) dot.classList.add('is-valid')
  viewport.classList.add('is-connecting')
  viewport.setPointerCapture(event.pointerId)
  drawWires()
  updateConnectPreview(event.clientX, event.clientY)
}

function isTypingTarget(target) {
  return Boolean(target?.closest?.('input, textarea, select, [contenteditable="true"]'))
}

function beginPan(event) {
  panDrag = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, viewX: view.x, viewY: view.y }
  viewport.classList.add('is-panning')
  viewport.setPointerCapture(event.pointerId)
}

// The marquee is transient viewport state: only node centers inside the
// clipped screen rectangle are selected, regardless of the canvas scale.
function marqueeBounds(active, clientX, clientY) {
  const rect = viewport.getBoundingClientRect()
  const left = rect.left + viewport.clientLeft
  const top = rect.top + viewport.clientTop
  const right = left + viewport.clientWidth
  const bottom = top + viewport.clientHeight
  const x0 = clamp(active.x, left, right), x1 = clamp(clientX, left, right)
  const y0 = clamp(active.y, top, bottom), y1 = clamp(clientY, top, bottom)
  return { left: Math.min(x0, x1), right: Math.max(x0, x1), top: Math.min(y0, y1), bottom: Math.max(y0, y1), originX: left, originY: top }
}

function paintMarquee(event) {
  const bounds = marqueeBounds(marquee, event.clientX, event.clientY)
  Object.assign(marquee.overlay.style, {
    left: `${bounds.left - bounds.originX}px`, top: `${bounds.top - bounds.originY}px`,
    width: `${bounds.right - bounds.left}px`, height: `${bounds.bottom - bounds.top}px`,
  })
}

function beginMarquee(event) {
  const overlay = document.createElement('div')
  overlay.className = 'canvas-marquee'
  overlay.setAttribute('aria-hidden', 'true')
  marquee = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, doc: state.doc, overlay }
  viewport.append(overlay)
  viewport.classList.add('is-selecting')
  viewport.focus({ preventScroll: true })
  viewport.setPointerCapture(event.pointerId)
  paintMarquee(event)
}

function finishMarquee(event, commit) {
  if (!marquee) return
  const active = marquee
  marquee = null
  active.overlay.remove()
  viewport.classList.remove('is-selecting')
  pointers.delete(active.pointerId)
  if (viewport.hasPointerCapture(active.pointerId)) viewport.releasePointerCapture(active.pointerId)
  if (!commit || active.doc !== state.doc || !event) return
  const bounds = marqueeBounds(active, event.clientX, event.clientY)
  if (bounds.right - bounds.left < 6 || bounds.bottom - bounds.top < 6) return
  const ids = new Set()
  for (const element of graph.querySelectorAll('.graph-node[data-node]')) {
    const rect = element.getBoundingClientRect()
    const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2
    if (rect.width > 0 && rect.height > 0 && x >= bounds.left && x <= bounds.right &&
        y >= bounds.top && y <= bounds.bottom && nodeById(element.dataset.node)) ids.add(element.dataset.node)
  }
  // No empty inspector state, and no hidden or stale workflow selection.
  if (!ids.size) return
  const primary = ids.has(state.selected) ? state.selected : [...ids][0]
  const changed = state.selected !== primary
  try {
    if (changed) storeInspector()
    state.selection = ids
    state.selected = primary
    paintSelection()
    if (changed) renderInspector()
    message(`${ids.size} node(s) selected. Drag to move them together.`)
  } catch (error) {
    message(error.message, true)
  }
}

function pinchState() {
  const points = [...pointers.values()]
  if (points.length < 2) return null
  const [a, b] = points
  return {
    distance: Math.hypot(b.x - a.x, b.y - a.y),
    x: (a.x + b.x) / 2,
    y: (a.y + b.y) / 2,
  }
}

viewport.addEventListener('pointerdown', (event) => {
  pointers.set(event.pointerId, { x: event.clientX, y: event.clientY })
  if (marquee && event.pointerId !== marquee.pointerId) finishMarquee(null, false)
  if (pointers.size === 2) {
    panDrag = null
    viewport.classList.remove('is-panning')
    pinch = pinchState()
    return
  }
  if (connecting || event.target.closest('.canvas-controls')) return
  const overNode = Boolean(event.target.closest('.graph-node, .port'))
  const blank = !overNode && (event.target === viewport || event.target === canvas || event.target === wires || event.target === graph)
  if (state.doc && blank && event.pointerType === 'mouse' && event.button === 0 && event.shiftKey && !spacePan &&
      !event.ctrlKey && !event.metaKey && !event.altKey && pointers.size === 1) {
    event.preventDefault()
    beginMarquee(event)
    return
  }
  const panGesture = event.button === 1 || (event.button === 0 && spacePan) || (event.button === 0 && blank)
  if (!panGesture) return
  event.preventDefault()
  beginPan(event)
})

viewport.addEventListener('pointermove', (event) => {
  if (pointers.has(event.pointerId)) pointers.set(event.pointerId, { x: event.clientX, y: event.clientY })
  if (pinch && pointers.size >= 2) {
    const next = pinchState()
    if (next && pinch.distance > 0) {
      zoomAt(next.x, next.y, view.scale * (next.distance / pinch.distance))
      view.x += next.x - pinch.x
      view.y += next.y - pinch.y
      applyView()
    }
    pinch = next
    return
  }
  if (marquee && event.pointerId === marquee.pointerId) {
    paintMarquee(event)
    return
  }
  if (connecting && event.pointerId === connecting.pointerId) {
    updateConnectPreview(event.clientX, event.clientY)
    return
  }
  if (panDrag && event.pointerId === panDrag.pointerId) {
    view.x = panDrag.viewX + (event.clientX - panDrag.x)
    view.y = panDrag.viewY + (event.clientY - panDrag.y)
    applyView()
  }
})

function endPointer(event) {
  pointers.delete(event.pointerId)
  if (pointers.size < 2) pinch = null
  if (marquee && event.pointerId === marquee.pointerId) finishMarquee(event, event.type === 'pointerup')
  if (connecting && event.pointerId === connecting.pointerId) finishConnect(event.type === 'pointerup')
  if (panDrag && event.pointerId === panDrag.pointerId) {
    panDrag = null
    viewport.classList.remove('is-panning')
  }
}

viewport.addEventListener('pointerup', endPointer)
viewport.addEventListener('pointercancel', endPointer)
viewport.addEventListener('lostpointercapture', (event) => {
  if (marquee && event.pointerId === marquee.pointerId) finishMarquee(null, false)
  if (panDrag && event.pointerId === panDrag.pointerId) {
    panDrag = null
    viewport.classList.remove('is-panning')
  }
})

viewport.addEventListener('wheel', (event) => {
  event.preventDefault()
  if (marquee) finishMarquee(null, false)
  const factor = event.deltaY < 0 ? 1.08 : 1 / 1.08
  zoomAt(event.clientX, event.clientY, view.scale * factor)
}, { passive: false })

viewport.addEventListener('auxclick', (event) => {
  if (event.button === 1) event.preventDefault()
})

window.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && marquee) {
    event.preventDefault()
    finishMarquee(null, false)
    return
  }
  if (event.code === 'Space' && !isTypingTarget(event.target)) {
    event.preventDefault()
    spacePan = true
    if (!connecting) viewport.classList.add('is-panning')
  }
  if (event.key === 'Escape' && connecting) {
    event.preventDefault()
    finishConnect(false)
  }
  // Node shortcuts act on the canvas only: not while typing, in a dialog, in
  // the node editor or in a view that does not show the canvas.
  if (isTypingTarget(event.target) || event.altKey || !state.doc
    || !['canvas', 'split'].includes(byId('workspace')?.dataset.view)
    || document.querySelector('dialog[open]') || byId('node-editor-modal')?.dataset.open === 'true') return
  const key = event.key.toLowerCase()
  const withCommand = event.metaKey || event.ctrlKey
  if (key === 'escape' && state.selection.size > 1) {
    selectOnlyId(state.selected)
    paintSelection()
  } else if (withCommand && !event.shiftKey && key === 'a' && viewport.contains(event.target)) {
    event.preventDefault()
    selectAllNodes()
  } else if (!withCommand && !event.shiftKey && key === 'delete' && state.selection.size > 1 && viewport.contains(event.target)) {
    event.preventDefault()
    action(deleteSelectedLinearNodes)()
  } else if (withCommand && !event.shiftKey && key === 'd') {
    event.preventDefault()
    action(duplicateNode)()
  } else if (withCommand && !event.shiftKey && key === 'c' && !String(window.getSelection() ?? '')) {
    if (state.selection.size > 1) event.preventDefault()
    action(copyNode)()
  } else if (withCommand && !event.shiftKey && key === 'v') {
    if (groupClipboard) event.preventDefault()
    action(pasteNode)()
  } else if (!withCommand && !event.shiftKey && key === 'd') {
    event.preventDefault()
    action(toggleDeactivated)()
  }
})

window.addEventListener('keyup', (event) => {
  if (event.code === 'Space') {
    spacePan = false
    if (!panDrag) viewport.classList.remove('is-panning')
  }
})

byId('zoom-in').onclick = () => zoomBy(1.15)
byId('zoom-out').onclick = () => zoomBy(1 / 1.15)
byId('zoom-reset').onclick = () => resetView()
applyView()
ergonomics = canvasErgonomics({
  getDoc: () => state.doc,
  restoreDoc: (doc) => {
    state.doc = doc
    byId('workflow-item-mode').checked = !!doc.item_mode
    const ids = new Set(doc.nodes.map(node => node.id))
    if (!ids.has(state.selected)) selectOnlyId(doc.nodes[0]?.id ?? null)
    else state.selection = new Set([...state.selection].filter(id => ids.has(id)))
    renderInspector()
  },
  draw,
  markDirty,
  fitGraph,
  resetView,
  applyView,
  view,
  viewport,
  point,
})
ergonomics.bind()
function defaultConfigForKind(kind) {
  if (kind === 'guardrail') return { kind, guardrail: guardrailNode.defaultBinding() }
  if (kind === 'router') return { kind, router: router.defaultBinding() }
  if (kind === 'llm') {
    const provider = providers.providers().find(item => item.enabled && item.kind !== 'acp')
    return { kind, model: { provider_id: provider?.id ?? 'llama-local', prompt: 'Respond using the workflow input.', output_field: 'reply' } }
  }
  if (kind === 'agent') {
    const profile = agents.profiles().find(item => item.enabled) ?? { id: 'local-writer' }
    return { kind, agent_id: profile.id, agent: { profile_id: profile.id, prompt: 'Respond using the workflow input.', output_field: 'reply' } }
  }
  if (kind === 'cache') return { kind, cache: cacheNode.defaultBinding() }
  if (kind === 'web_extract') return { kind, web_extract: webExtractNode.defaultBinding() }
  if (kind === 'data_table') return { kind, data_table: dataTableNode.defaultBinding() }
  if (kind === 'media') return { kind, media: mediaNode.defaultBinding() }
  if (kind === 'knowledge') return { kind, knowledge: { operation: 'search', query: '{{input.prompt}}', top_k: 5 } }
  if (kind === 'code') return { kind, code: codeNode.defaultBinding() }
  if (kind === 'transform') return { kind, transform: { operation: 'pick', keys: ['status', 'ok'] } }
  if (kind === 'condition') return { kind, predicate: { op: 'exists', path: ['value'] } }
  if (kind === 'notify') return { kind, notify: notifyNode.defaultBinding() }
  if (kind === 'http') return { kind, http: { method: 'GET', url: '{{vars.API_BASE}}/status', timeout_ms: 10000, allow_private_hosts: false } }
  if (kind === 'loop') return { kind, loop: loopNode.defaultBinding() }
  if (kind === 'set') return { kind, fields: { note: 'inserted' } }
  return { kind }
}
function bumpForKind(kind) {
  const versions = { wait: 4, join: 5, batch: 6, llm: 7, agent: 8, trigger: 9, memory: 9, checkpoint: 10, switch: 11, subworkflow: 11, compare: 13, http: 14, transform: 14, knowledge: 15, crew: 16, router: 17, human_input: 18, code: 19, loop: 20, guardrail: 21, media: 22, notify: 23, cache: 24, web_extract: 25, data_table: 26 }
  bumpSchema(Math.max(5, versions[kind] ?? 0))
}
edgeInsertUi = edgeInsert({
  getDoc: () => state.doc,
  record: () => ergonomics?.record(),
  markDirty,
  draw,
  point,
  outputAnchor,
  inputAnchor,
  isFolded: (id) => foldedNodes.has(id),
  defaultConfig: defaultConfigForKind,
  bumpForKind,
  selectNode: (id) => {
    selectOnlyId(id)
    paintSelection()
    renderInspector()
  },
  commit: () => storeInspector(),
})
annotations = canvasAnnotations({
  getDoc: () => state.doc,
  record: () => ergonomics?.record(),
  markDirty,
  bumpSchema,
  draw,
  view,
})
canvasGroupFrames = canvasGroups({
  getDoc: () => state.doc,
  getSelected: () => state.selected,
  record: () => ergonomics?.record(),
  markDirty,
  bumpSchema,
  draw,
  redrawWires: drawWires,
  view,
})
canvasGroupFrames.bindShortcut()

const NODE_BUTTONS = {
  trigger: 'add-trigger-node',
  memory: 'add-memory-node',
  llm: 'add-llm-node',
  agent: 'add-agent-node',
  compare: 'add-compare-node',
  http: 'add-http-node',
  transform: 'add-transform-node',
  knowledge: 'add-knowledge-node',
  crew: 'add-crew-node',
  router: 'add-router-node',
  human_input: 'add-human-input-node',
  code: 'add-code-node',
  loop: 'add-loop-node',
  guardrail: 'add-guardrail-node',
  media: 'add-media-node',
  notify: 'add-notify-node',
  cache: 'add-cache-node',
  web_extract: 'add-web-extract-node',
  data_table: 'add-data-table-node',
  switch: 'add-switch-node',
  subworkflow: 'add-subworkflow-node',
  checkpoint: 'add-checkpoint-node',
  set: 'add-node',
  condition: 'add-condition',
  wait: 'add-wait-node',
  join: 'add-join-node',
  batch: 'add-batch-node',
  mcp_pure: 'add-mcp-node',
}

function insertStudioNode(kind) {
  const button = byId(NODE_BUTTONS[kind])
  if (button && !button.hidden) {
    button.click()
    return
  }
  if (kind === 'mcp_pure') {
    addNode({ kind: 'mcp_pure' })
    return
  }
  throw new Error(`Cannot add a ${kind} node on this workflow.`)
}

async function openSideChat() {
  const drawer = byId('side-chat-drawer')
  if (drawer?.hidden) byId('toggle-side-chat')?.click()
  else {
    if (views.mode() === 'canvas') views.apply('split')
    await refreshSideChat()
  }
}

async function collectPaletteItems() {
  await explorer.refresh()
  await prompts.refresh()
  await evals.refresh()
  await live.refreshWorkspaces()
  const catalog = explorer.catalog() ?? {}
  const items = [
    { group: 'Actions', title: 'Run Live', hint: 'Save and execute the current workflow', keywords: ['run', 'execute'], run: () => executeWorkflow() },
    { group: 'Actions', title: 'Run Up To Selected Node', hint: 'Save and execute the selected node and what leads to it; nothing after it runs', keywords: ['run', 'execute', 'step', 'partial', 'until'], run: () => {
      singleNodeAction()
      if (!selectedNode()) throw new Error('Select a node to run up to.')
      return executeWorkflow(selectedNode().id)
    } },
    { group: 'Actions', title: 'Run Plan Preview', hint: 'Dry-run plan with zero side effects', keywords: ['plan', 'preview'], run: () => previewPlan() },
    { group: 'Actions', title: 'Auto-Layout', hint: 'Place nodes left to right', keywords: ['layout'], run: () => ergonomics.autoLayout() },
    { group: 'Actions', title: 'Fit to View', hint: 'Frame the graph on the canvas', keywords: ['fit', 'zoom'], run: () => { byId('fit-view')?.click() } },
    { group: 'Actions', title: 'Undo', hint: 'Ctrl+Z', keywords: ['undo'], run: () => ergonomics.undo() },
    { group: 'Actions', title: 'Redo', hint: 'Ctrl+Shift+Z', keywords: ['redo'], run: () => ergonomics.redo() },
    { group: 'Actions', title: 'Switch View: Canvas', hint: 'N8N-style graph', keywords: ['canvas', 'view'], run: () => views.apply('canvas') },
    { group: 'Actions', title: 'Switch View: Split', hint: 'Canvas plus Chat / command panel', keywords: ['split', 'view'], run: () => views.apply('split') },
    { group: 'Actions', title: 'Switch View: Chat', hint: 'Cloudroom-style prompt and Side Chat', keywords: ['chat', 'view'], run: () => views.apply('chat') },
    { group: 'Actions', title: 'Open Approvals Inbox', hint: 'Review awaiting_approval gates', keywords: ['approvals', 'inbox'], run: () => live.openInbox() },
    { group: 'Actions', title: 'Discover Models', hint: 'Probe local or remote model endpoints', keywords: ['discover', 'ollama', 'models'], run: () => discovery.open() },
    { group: 'Actions', title: 'Open Analytics Dashboard', hint: 'Workspace KPIs, provider usage, and recent runs', keywords: ['analytics', 'telemetry', 'usage'], run: () => { explorer.showTab('analytics'); return analytics.open() } },
    { group: 'Actions', title: 'Open Version History', hint: 'Inspect diffs and restore a saved revision', keywords: ['version', 'history', 'diff', 'restore'], run: () => history.open() },
    { group: 'Actions', title: 'Open Prompt Library', hint: 'Browse, create, and test reusable prompts', keywords: ['prompt', 'template', 'library'], run: () => { explorer.showTab('prompts'); return prompts.open() } },
    { group: 'Actions', title: 'Open Eval Suites', hint: 'Build and run multi-model evaluation matrices', keywords: ['eval', 'suite', 'matrix', 'score'], run: () => { explorer.showTab('evals'); return evals.open() } },
    { group: 'Actions', title: 'Open Variables', hint: 'Workspace variables and secret env-var status', keywords: ['variables', 'vars', 'secrets', 'env'], run: () => { explorer.showTab('variables'); return variables.open() } },
    { group: 'Actions', title: 'Open Knowledge Base', hint: 'Workspace documents, chunk search, and RAG citations', keywords: ['knowledge', 'rag', 'documents', 'search'], run: () => { explorer.showTab('knowledge'); return knowledge.open() } },
    { group: 'Actions', title: 'Open Workspace Files', hint: 'Upload, preview, and attach workspace documents and images', keywords: ['files', 'upload', 'pdf', 'csv', 'image', 'arquivo'], run: async () => { explorer.showTab('files'); await files.refresh(); files.renderExplorer(document.getElementById('explorer-list')) } },
    { group: 'Actions', title: 'Publish Current Workflow', hint: 'Publish a chat or form app, REST webhook, and OpenAI-compatible model', keywords: ['publish', 'api', 'runner', 'openai'], run: () => published.open() },
    { group: 'Actions', title: 'Generate Workflow from Prompt', hint: 'Turn a PT/EN description into a schema-18 through schema-21 N8N graph', keywords: ['generate', 'prompt', 'planner', 'workflow'], run: () => generator.open() },
    { group: 'Actions', title: 'Run Workflow Preflight Check', hint: 'Validate providers, env vars, variables, and topology', keywords: ['preflight', 'health', 'validate'], run: () => preflight.open() },
    { group: 'Actions', title: 'Open System Health Dashboard', hint: 'Inspect runtime, SQLite, providers, and run a Studio self-check', keywords: ['health', 'status', 'self-check', 'readiness', 'system'], run: () => studioHealth.open() },
    { group: 'Actions', title: 'Replay Last Run', hint: 'Scrub the latest run on the canvas and pin a step output', keywords: ['replay', 'timeline', 'scrubber', 'time-travel'], run: () => replay.open() },
    { group: 'Actions', title: 'Open Triggers & Run History', hint: 'Inspect live webhooks, schedules, and replay past runs', keywords: ['triggers', 'webhook', 'schedule', 'history', 'replay'], run: () => triggerNode.open() },
    { group: 'Actions', title: 'Open Notifications Feed', hint: 'Inspect in-app and outbound notify deliveries', keywords: ['notifications', 'notify', 'alert', 'slack', 'feed'], run: () => notifications.open() },
    { group: 'Actions', title: 'Toggle Execution Profiler', hint: 'Overlay latency, cost, and cache-hit heat on the canvas', keywords: ['profiler', 'heatmap', 'bottleneck', 'gargalo', 'latency'], run: () => profiler.toggle() },
    { group: 'Actions', title: 'Open Workspace Cache', hint: 'Inspect SQLite TTL cache entries, hit counts, and remaining TTL', keywords: ['cache', 'ttl', 'hits', 'memorizar'], run: () => { explorer.showTab('cache'); return cacheStore.open() } },
    { group: 'Actions', title: 'Open Data Tables', hint: 'Browse workspace structured tables, rows, and CSV export', keywords: ['tables', 'data_table', 'crm', 'tabela', 'planilha'], run: () => { explorer.showTab('tables'); return tablesStore.open() } },
    { group: 'Actions', title: 'Open Dead-Letter Queue', hint: 'Inspect, replay, or dismiss failed workflow runs', keywords: ['dlq', 'dead letter', 'replay', 'error', 'recovery'], run: () => dlq.open() },
    { group: 'Actions', title: 'Open Cloudroom Threads', hint: 'Open persisted Chat threads, forks, and node traces', keywords: ['chat', 'thread', 'cloudroom', 'fork'], run: () => { views.apply('chat'); return cloudroom.refresh() } },
    { group: 'Actions', title: 'Open Credentials', hint: 'Manage env-only credential profiles and .env templates', keywords: ['credentials', 'api_key_env', 'secret', 'profile'], run: () => { explorer.showTab('credentials'); return credentials.refresh() } },
    { group: 'Actions', title: 'Open Model Arena', hint: 'Compare standard, abliterated, local, and cloud models side by side', keywords: ['arena', 'compare', 'models', 'abliterated'], run: () => arena.open() },
    { group: 'Actions', title: 'Open Workflow Tests', hint: 'Create regression cases, run the suite, and inspect failures', keywords: ['tests', 'regression', 'qa', 'assertions'], run: () => { explorer.showTab('tests'); return workflowTestLab.open() } },
    { group: 'Actions', title: 'Map Data Expression', hint: 'Insert upstream, variable, or trigger tokens into the selected field', keywords: ['expression', 'mapper', 'template', 'upstream'], run: () => mapper.attach() },
    { group: 'Actions', title: 'Compare Recent Runs', hint: 'Open Triggers & Run History and compare two runs side by side', keywords: ['compare', 'runs', 'diff', 'history'], run: async () => { await triggerNode.open(); message('Select two runs, then click Compare Runs.') } },
    { group: 'Actions', title: 'Register Active Workflow Triggers', hint: 'Sync canvas trigger nodes into the live webhook and schedule runtime', keywords: ['register', 'sync', 'trigger', 'webhook'], run: () => triggerNode.syncActiveWorkflow() },
    { group: 'Actions', title: 'Open Published Apps', hint: 'List published workflows, runner apps, and invocation counts', keywords: ['published', 'apps', 'runner'], run: async () => { explorer.showTab('published'); await published.refresh() } },
    { group: 'Add Nodes', title: 'Insert Knowledge Node', hint: 'Search or ingest the workspace knowledge base', keywords: ['knowledge', 'rag', 'insert'], run: () => insertStudioNode('knowledge') },
    { group: 'Add Nodes', title: 'Insert Crew Node', hint: 'Orchestrate a sequential, parallel, or debate agent team', keywords: ['crew', 'team', 'debate', 'agents', 'insert'], run: () => insertStudioNode('crew') },
    { group: 'Add Nodes', title: 'Insert Router Node', hint: 'Fallback, content-route, or local-first model routing', keywords: ['router', 'fallback', 'route', 'insert'], run: () => insertStudioNode('router') },
    { group: 'Add Nodes', title: 'Insert Human Input Node', hint: 'Pause for a human form and approval gate', keywords: ['human', 'input', 'form', 'approval', 'insert'], run: () => insertStudioNode('human_input') },
    { group: 'Add Nodes', title: 'Insert Code Node', hint: 'Run a sandboxed Python snippet', keywords: ['code', 'python', 'script', 'insert'], run: () => insertStudioNode('code') },
    { group: 'Add Nodes', title: 'Insert Loop Node', hint: 'For-each / map over items', keywords: ['loop', 'foreach', 'batch', 'items', 'insert'], run: () => insertStudioNode('loop') },
    { group: 'Add Nodes', title: 'Insert Guardrail Node', hint: 'Policy and PII filter for redact, flag, or block', keywords: ['guardrail', 'pii', 'policy', 'redact', 'insert'], run: () => insertStudioNode('guardrail') },
    { group: 'Add Nodes', title: 'Insert Media Node', hint: 'Extract documents, tables, vision payloads, or ingest files', keywords: ['media', 'file', 'pdf', 'csv', 'vision', 'insert'], run: () => insertStudioNode('media') },
    { group: 'Add Nodes', title: 'Insert Notify Node', hint: 'Deliver an in-app or outbound alert', keywords: ['notify', 'alert', 'slack', 'discord', 'telegram', 'insert'], run: () => insertStudioNode('notify') },
    { group: 'Add Nodes', title: 'Insert Cache Node', hint: 'Get, set, or invalidate a workspace TTL cache', keywords: ['cache', 'ttl', 'insert'], run: () => insertStudioNode('cache') },
    { group: 'Add Nodes', title: 'Add Web Extract Node', hint: 'Read a URL or inline HTML into markdown, text, links, or metadata', keywords: ['web_extract', 'scrape', 'url', 'site', 'insert'], run: () => insertStudioNode('web_extract') },
    { group: 'Add Nodes', title: 'Insert Data Table Node', hint: 'Insert, upsert, query, count, or delete workspace table rows', keywords: ['data_table', 'table', 'crm', 'insert'], run: () => insertStudioNode('data_table') },
    { group: 'Actions', title: 'Add Sticky Note', hint: 'Place an N8N-style canvas annotation', keywords: ['note', 'sticky', 'annotation'], run: () => annotations.addNote() },
    { group: 'Actions', title: 'Open Workflow Sticky Notes', hint: 'Read or edit notes on the open workflow', keywords: ['note', 'sticky', 'markdown'], run: () => annotations.openNotes() },
    { group: 'Actions', title: 'Add Canvas Group Frame', hint: 'Wrap selected nodes in a color-coded N8N group frame', keywords: ['group', 'frame', 'canvas', 'organize'], run: () => canvasGroupFrames.addGroup() },
    { group: 'Actions', title: 'Export Bundle', hint: 'Download a portable workspace .reddington.json bundle', keywords: ['export', 'bundle', 'workspace'], run: () => bundle.exportBundle() },
    { group: 'Actions', title: 'Import Bundle', hint: 'Import a workspace bundle with dry-run preview', keywords: ['import', 'bundle', 'workspace'], run: () => bundle.openImport() },
    { group: 'Actions', title: 'Pin Selected Node Output', hint: 'Copy the last run output into a mock pin', keywords: ['pin', 'mock', 'output'], run: () => pinning.pinLastOutput() },
    { group: 'Actions', title: 'Unpin All Nodes', hint: 'Clear pinned mock outputs on the canvas', keywords: ['unpin', 'pin'], run: () => pinning.unpinAll(state.doc?.nodes) },
    { group: 'Actions', title: 'Deactivate or Activate Selected Node', hint: 'A run skips a deactivated node and hands on what it received (D)', keywords: ['deactivate', 'disable', 'activate', 'enable', 'skip', 'off'], run: action(toggleDeactivated) },
    { group: 'Actions', title: 'Select All Nodes', hint: 'Shift+drag empty canvas to select an area; Escape returns to one node', keywords: ['selection', 'move', 'all'], run: action(selectAllNodes) },
    { group: 'Actions', title: 'Delete Selected Linear Nodes', hint: 'Remove selected linear chains with confirmation and undo', keywords: ['delete', 'remove', 'selection'], run: action(deleteSelectedLinearNodes) },
    { group: 'Actions', title: 'Duplicate Selected Node', hint: 'Duplicate a node or connected Set/Wait chain on its own branch (Ctrl/Cmd+D)', keywords: ['duplicate', 'copy', 'clone'], run: action(duplicateNode) },
    { group: 'Actions', title: 'Copy Selected Node', hint: 'Copy a node or a connected Set/Wait chain (Ctrl/Cmd+C)', keywords: ['copy', 'clipboard'], run: action(copyNode) },
    { group: 'Actions', title: 'Paste Node After Selected', hint: 'Add a copied node or linear chain after the selected one (Ctrl/Cmd+V)', keywords: ['paste', 'clipboard'], run: action(pasteNode) },
    { group: 'Actions', title: 'Open Side Chat', hint: 'Isolated side thread', keywords: ['side', 'chat'], run: () => openSideChat() },
    { group: 'Actions', title: 'Export Workflow JSON', hint: 'Download the current revision bundle', keywords: ['export'], run: () => byId('export-workflow')?.click() },
    { group: 'Actions', title: 'Copy Headless CLI Command', hint: 'reddington run --workflow for terminals and CI', keywords: ['cli', 'headless', 'terminal', 'run'], run: () => byId('copy-cli-command')?.click() },
    { group: 'Actions', title: 'Import Workflow JSON', hint: 'Import the bundle in the JSON field', keywords: ['import'], run: () => byId('import-workflow')?.click() },
    { group: 'Actions', title: 'Import Workflow from Address', hint: 'Fetch a workflow JSON file to read, then import it', keywords: ['import', 'url', 'link', 'fetch'], run: () => openWorkflowIo('Type the address of a workflow JSON file, then press Fetch from address.', 'workflow-import-url') },
  ]
  for (const node of NODE_KINDS) {
    items.push({
      group: 'Add Nodes',
      title: `Add ${node.title}`,
      hint: node.hint,
      kind: node.kind,
      keywords: [node.kind, 'node', 'insert'],
      run: () => insertStudioNode(node.kind),
    })
  }
  for (const provider of catalog.providers ?? []) {
    items.push({
      group: 'Providers',
      title: provider.name ?? provider.id,
      hint: `${provider.id} · ${provider.kind ?? 'provider'}`,
      keywords: [provider.id, provider.classification, provider.locality, provider.kind],
      badges: [
        { text: provider.classification ?? 'standard', kind: provider.classification ?? 'standard' },
        { text: provider.locality ?? 'local', kind: provider.locality ?? 'local' },
      ],
      run: () => explorer.focusItem('providers', provider.id),
    })
  }
  for (const agent of catalog.agents ?? []) {
    items.push({
      group: 'Agents',
      title: agent.name ?? agent.id,
      hint: `${agent.id} · ${agent.kind ?? 'agent'}`,
      keywords: [agent.id, agent.kind],
      run: () => explorer.focusItem('agents', agent.id),
    })
  }
  for (const skill of catalog.studio_skills ?? []) {
    items.push({
      group: 'Skills',
      title: skill.name ?? skill.id,
      hint: skill.description || skill.id,
      keywords: [skill.id, ...(skill.tags ?? [])],
      run: () => explorer.focusItem('skills', skill.id),
    })
  }
  for (const connector of catalog.mcp_connectors ?? []) {
    items.push({
      group: 'MCP Connectors',
      title: connector.name ?? connector.id,
      hint: `${connector.id} · ${connector.transport}`,
      keywords: [connector.id, connector.transport, ...(connector.tags ?? [])],
      run: () => explorer.focusItem('tools', connector.id),
    })
  }
  for (const routine of catalog.routines ?? []) {
    items.push({
      group: 'Routines',
      title: routine.name ?? routine.id,
      hint: `${routine.workflow_id} · ${routine.trigger?.trigger_type ?? 'manual'}`,
      keywords: [routine.id, routine.workflow_id],
      run: () => explorer.focusItem('routines', routine.id),
    })
  }
  for (const checkpoint of catalog.checkpoints ?? []) {
    items.push({
      group: 'Checkpoints',
      title: checkpoint.label ?? checkpoint.id,
      hint: `${checkpoint.provider_id ?? 'unbound'} · ${checkpoint.classification ?? 'standard'}`,
      keywords: [checkpoint.id, checkpoint.provider_id, checkpoint.classification, checkpoint.locality],
      badges: [
        { text: checkpoint.classification ?? 'standard', kind: checkpoint.classification ?? 'standard' },
        { text: checkpoint.locality ?? 'local', kind: checkpoint.locality ?? 'local' },
      ],
      run: () => explorer.focusItem('checkpoints', checkpoint.id),
    })
  }
  for (const prompt of catalog.prompts ?? prompts?.templates?.() ?? []) {
    items.push({
      group: 'Prompts',
      title: prompt.name ?? prompt.id,
      hint: `${prompt.id} · ${prompt.recommended_profile ?? 'any'}`,
      keywords: [prompt.id, prompt.recommended_profile, ...(prompt.tags ?? []), 'prompt'],
      badges: [{ text: prompt.recommended_profile ?? 'any', kind: prompt.recommended_profile === 'any' ? 'skill' : prompt.recommended_profile }],
      run: async () => {
        await explorer.focusItem('prompts', prompt.id)
        prompts.select(prompt.id)
        await prompts.open()
      },
    })
  }
  for (const suite of evals?.suites?.() ?? []) {
    items.push({
      group: 'Eval Suites',
      title: suite.name ?? suite.id,
      hint: suite.description || suite.id,
      keywords: [suite.id, 'eval', 'suite'],
      run: async () => {
        explorer.showTab('evals')
        await evals.open()
      },
    })
  }
  for (const template of catalog.templates ?? []) {
    items.push({
      group: 'Templates',
      title: template.name ?? template.id,
      hint: template.summary ?? template.id,
      keywords: [template.id, 'template'],
      run: async () => {
        await explorer.focusItem('templates', template.id)
      },
    })
  }
  for (const workspaceView of live.workspaces()) {
    items.push({
      group: 'Workspaces',
      title: workspaceView.name ?? workspaceView.id,
      hint: `Switch to ${workspaceView.id}`,
      keywords: [workspaceView.id, 'workspace'],
      run: () => live.switchWorkspace(workspaceView.id),
    })
  }
  return items
}

commandPalette({ collectItems: collectPaletteItems })

byId('previous').onchange = action(({ target }) => {
  const node = selectedNode()
  if (!node || node.kind === 'manual' || node.kind === 'trigger' || !target.value || !Array.from(target.options).some(({ value }) => value === target.value)) {
    throw new Error('Select an available JSON output.')
  }
  storeInspector()
  replaceInput(node, 'main', target.value)
  renderInspector()
})
byId('source-port').onchange = action(({ target }) => {
  const incoming = state.doc.edges.find(edge => edge.to === state.selected)
  if (!incoming) return
  const sourceNode = state.doc.nodes.find(node => node.id === incoming.from)
  const allowed = sourceNode?.kind === 'switch'
    ? [...(sourceNode.switch?.rules ?? []).map(rule => rule.branch), sourceNode.switch?.default_branch ?? 'default']
    : sourceNode?.on_error === 'route_error'
      ? ['main', 'error']
      : ['true', 'false']
  if (!allowed.includes(incoming.from_port) || !allowed.includes(target.value)) return
  ergonomics?.record()
  incoming.from_port = target.value
  drawWires()
  markDirty()
})
// A root has nothing to hand on, and a node that chooses between outputs or
// gathers inputs has no single thing to pass through (the server says the same).
const CANNOT_DEACTIVATE = ['manual', 'trigger', 'condition', 'switch', 'join', 'mcp_pure']
// A copy needs one node before it: a root has none, a join has several.
const CANNOT_COPY = ['manual', 'trigger', 'join', 'mcp_pure']
const NODE_CLIPBOARD = 'reddington.node-clipboard'
const MAX_NODE_COPY_BYTES = 128 * 1024
const GROUP_COPY_KINDS = new Set(['set', 'wait'])
const MAX_GROUP_COPY = 16
const MAX_GROUP_COPY_BYTES = 128 * 1024
let groupClipboard = null

function toggleDeactivated() {
  singleNodeAction()
  const node = selectedNode()
  if (!node) return
  if (CANNOT_DEACTIVATE.includes(node.kind)) {
    throw new Error('A trigger, condition, switch or join cannot be deactivated: remove it or change what follows it.')
  }
  storeInspector()
  ergonomics?.record()
  if (node.disabled) {
    delete node.disabled
  } else {
    node.disabled = true
    // Deactivated nodes arrived with schema 31.
    bumpSchema(31)
  }
  markDirty()
  draw()
  message(node.disabled ? `${node.id} is deactivated: a run skips it and hands on what it received.` : `${node.id} is active again.`)
}

function freeNodeId(wanted) {
  const stem = wanted.slice(0, 56)
  if (!state.doc.nodes.some(node => node.id === stem)) return stem
  let count = 2
  while (state.doc.nodes.some(node => node.id === `${stem}-${count}`)) count++
  return `${stem}-${count}`
}

// What of a node is carried to its copy: everything but where it sits and
// what ties it to edges the copy does not have.
// Match the narrow long-provider-key shape of the new revision gate in
// Phase 167-R, including object keys. Do not inspect or keep observed pins.
function hasClipboardProviderKey(value) {
  const pending = [value]
  while (pending.length) {
    const item = pending.pop()
    if (typeof item === 'string') {
      for (const match of item.matchAll(/(^|[^A-Za-z0-9])sk-([A-Za-z0-9_-]+)/g)) {
        let count = 0
        for (const char of match[2]) {
          if (/[A-Za-z0-9]/.test(char) && ++count >= 20) return true
        }
      }
    } else if (Array.isArray(item)) {
      for (const entry of item) pending.push(entry)
    } else if (item && typeof item === 'object') {
      for (const [key, entry] of Object.entries(item)) pending.push(key, entry)
    }
  }
  return false
}

function copyOfNode(node) {
  const copy = structuredClone(node)
  delete copy.id
  delete copy.position
  delete copy.pinned_output
  delete copy.pin_enabled
  // Routing failures to an error output needs that output connected.
  if (copy.on_error === 'route_error') delete copy.on_error
  if (new TextEncoder().encode(JSON.stringify(copy)).length > MAX_NODE_COPY_BYTES) {
    throw new Error('The copied node exceeds the clipboard limit of 128 KiB.')
  }
  if (hasClipboardProviderKey(copy)) {
    throw new Error('Node configuration contains a credential-shaped provider key. Use an approved credential binding.')
  }
  return copy
}

// A second node like the selected one, on a branch of its own from the same
// node before it: the flow that was there is not changed.
function duplicateNode() {
  if (state.selection.size > 1) return duplicateLinearSelection()
  singleNodeAction()
  const node = selectedNode()
  if (!node) return
  if (CANNOT_COPY.includes(node.kind)) throw new Error('A trigger or a join cannot be duplicated.')
  storeInspector()
  const incoming = state.doc.edges.find(edge => edge.to === node.id)
  if (!incoming) throw new Error('Connect this node before duplicating it.')
  const at = point(node)
  const copy = { id: freeNodeId(`${node.id}-copy`), ...copyOfNode(node), position: { x: at.x + 24, y: at.y + 130 } }
  ergonomics?.record()
  state.doc.nodes.push(copy)
  state.doc.edges.push(edgeFrom(incoming.from, copy.id, incoming.from_port, 'main'))
  selectOnlyId(copy.id)
  markDirty()
  draw()
  message(`Duplicated ${node.id} as ${copy.id}, on a branch of its own.`)
}

// Kept in this browser, so a node can be pasted into another workflow.
function copyNode() {
  if (state.selection.size > 1) return copyLinearSelection()
  singleNodeAction()
  const node = selectedNode()
  if (!node) return
  if (CANNOT_COPY.includes(node.kind)) throw new Error('A trigger or a join cannot be copied.')
  storeInspector()
  localStorage.setItem(NODE_CLIPBOARD, JSON.stringify({ schema_version: state.doc.schema_version, node: copyOfNode(node) }))
  groupClipboard = null
  message(`Copied ${node.id}. Select the node it should follow and paste.`)
}

function pasteNode() {
  singleNodeAction()
  if (groupClipboard) return pasteLinearSelection()
  let held = null
  const raw = localStorage.getItem(NODE_CLIPBOARD)
  try { held = JSON.parse(raw ?? 'null') } catch { localStorage.removeItem(NODE_CLIPBOARD) }
  if (!held?.node?.kind) {
    if (raw !== null) localStorage.removeItem(NODE_CLIPBOARD)
    throw new Error('Nothing to paste: copy a node first.')
  }
  if (state.doc.schema_version === 2) throw new Error('This workflow cannot take another node.')
  // Old clipboard entries might contain pins or literal keys. Normalize the
  // accessed entry before any graph mutation; an unsafe entry is discarded.
  try { held.node = copyOfNode(held.node) } catch (error) {
    localStorage.removeItem(NODE_CLIPBOARD)
    throw error
  }
  const cleaned = JSON.stringify({ schema_version: held.schema_version, node: held.node })
  if (raw !== cleaned) localStorage.setItem(NODE_CLIPBOARD, cleaned)
  // What the node uses may be newer than this workflow's schema.
  if (Number.isInteger(held.schema_version)) bumpSchema(held.schema_version)
  addNode(held.node)
  message(`Pasted after ${state.doc.edges.find(edge => edge.to === state.selected)?.from ?? 'the selected node'}.`)
}

// Capture only a connected, ordinary, static chain. The copy and duplicate
// actions share these restrictions; neither remaps node references.
function captureLinearSelection() {
  const ids = new Set(state.selection)
  if (ids.size < 2 || ids.size > MAX_GROUP_COPY || state.doc.schema_version === 2) {
    throw new Error('Select two to sixteen connected Set fields or Timed wait nodes.')
  }
  const chosen = state.doc.nodes.filter(node => ids.has(node.id))
  if (chosen.length !== ids.size || chosen.some(node => !GROUP_COPY_KINDS.has(node.kind))) {
    throw new Error('Group copy supports only Set fields and Timed wait nodes.')
  }
  const mainEdge = edge => (edge.from_port ?? 'main') === 'main' && (edge.to_port ?? 'main') === 'main'
  const entries = []
  const next = new Map()
  for (const node of chosen) {
    const ins = state.doc.edges.filter(edge => edge.to === node.id)
    const outs = state.doc.edges.filter(edge => edge.from === node.id)
    if (ins.length !== 1 || outs.length > 1 || ![...ins, ...outs].every(mainEdge)) {
      throw new Error('Group copy needs one ordinary linear chain, not a route or a branch.')
    }
    if (!ids.has(ins[0].from)) entries.push(node.id)
    if (outs.length && ids.has(outs[0].to)) next.set(node.id, outs[0].to)
  }
  if (entries.length !== 1) throw new Error('Group copy needs one connected linear chain.')
  const order = []
  const visited = new Set()
  for (let id = entries[0]; id; id = next.get(id)) {
    if (visited.has(id)) throw new Error('Group copy cannot include a cycle.')
    visited.add(id)
    order.push(nodeById(id))
  }
  if (order.length !== ids.size) throw new Error('Group copy needs one connected linear chain.')
  storeInspector()
  if (order.some(node => node.on_error === 'route_error' || node.repair_on_invalid || node.output_schema || node.agent_id)) {
    throw new Error('Group copy cannot include error routes, model repair, output schemas or agent bindings.')
  }
  const clips = order.map(node => {
    const config = copyOfNode(node)
    return { id: node.id, config, position: { ...point(node) } }
  })
  const workspace = live?.currentWorkspace()?.id ?? live?.workspaceId?.() ?? 'default'
  const held = { workspace, schema: state.doc.schema_version, clips }
  if (new TextEncoder().encode(JSON.stringify(held)).length > MAX_GROUP_COPY_BYTES) {
    throw new Error('The selected chain exceeds the group clipboard limit of 128 KiB.')
  }
  return held
}

function copyLinearSelection() {
  const held = captureLinearSelection()
  groupClipboard = held
  message(`Copied ${held.clips.length} linear nodes without pins. Select one destination node and paste.`)
}

function duplicateLinearSelection() {
  const held = captureLinearSelection()
  const incoming = state.doc.edges.find(edge => edge.to === held.clips[0].id)
  if (!incoming) throw new Error('Connect the group before duplicating it.')
  // No write to either clipboard: a duplicate is an immediate local action.
  return insertLinearSelection(held, nodeById(incoming.from), 'Duplicated')
}

function pasteLinearSelection() {
  return insertLinearSelection(groupClipboard, selectedNode(), 'Pasted')
}

function insertLinearSelection(held, parent, verb) {
  const workspace = live?.currentWorkspace()?.id ?? live?.workspaceId?.() ?? 'default'
  if (held.workspace !== workspace) throw new Error('Copy the group again in this workspace.')
  if (state.doc.schema_version === 2) throw new Error('This workflow cannot take another node.')
  if (!parent || ['condition', 'switch', 'join', 'mcp_pure'].includes(parent.kind) || parent.on_error === 'route_error') {
    throw new Error('Select one ordinary node with a main output before pasting.')
  }
  const count = held.clips.length
  if (state.doc.nodes.length + count > 100 || state.doc.edges.length + count >= 100) {
    throw new Error('Pasting this chain would exceed the workflow limit of 100 nodes.')
  }
  const xs = held.clips.map(clip => clip.position.x)
  const ys = held.clips.map(clip => clip.position.y)
  const minX = Math.min(...xs), maxX = Math.max(...xs)
  const minY = Math.min(...ys), maxY = Math.max(...ys)
  if (![minX, maxX, minY, maxY].every(Number.isFinite) || maxX - minX > 1130 || maxY - minY > 722) {
    throw new Error('The selected chain is too wide or tall to paste while preserving its layout.')
  }
  const at = point(parent)
  const x = clamp(at.x + 24, 8, 1138 - (maxX - minX))
  const y = clamp(at.y + 130, 8, 730 - (maxY - minY))
  const used = new Set(state.doc.nodes.map(node => node.id))
  const copies = held.clips.map(clip => {
    const stem = `${clip.id}-copy`.slice(0, 56)
    let id = stem
    let suffix = 2
    while (used.has(id)) id = `${stem}-${suffix++}`
    used.add(id)
    return { id, ...structuredClone(clip.config), position: {
      x: Math.round(x + clip.position.x - minX), y: Math.round(y + clip.position.y - minY),
    } }
  })
  storeInspector()
  ergonomics?.record()
  bumpSchema(held.schema)
  state.doc.nodes.push(...copies)
  let source = parent.id
  for (const copy of copies) {
    state.doc.edges.push(edgeFrom(source, copy.id, 'main', 'main'))
    source = copy.id
  }
  selectOnlyId(copies.at(-1).id)
  markDirty()
  draw()
  message(`${verb} ${copies.length} nodes on a new branch. Undo removes the whole group.`)
}

function addNode(config) {
  storeInspector()
  const previousVersion = state.doc.schema_version
  if (config.kind === 'wait' && previousVersion < 4) state.doc.schema_version = 4
  if (config.kind === 'join' && previousVersion < 5) state.doc.schema_version = 5
  if (config.kind === 'batch' && previousVersion < 6) state.doc.schema_version = 6
  if (config.kind === 'llm' && state.doc.schema_version < 7) state.doc.schema_version = 7
  if (config.kind === 'agent' && state.doc.schema_version < 8) state.doc.schema_version = 8
  if (state.doc.schema_version < 12 && (config.retry || config.on_error)) bumpSchema(12)
  if (config.kind === 'compare' && state.doc.schema_version < 13) bumpSchema(13)
  if ((config.kind === 'http' || config.kind === 'transform') && state.doc.schema_version < 14) bumpSchema(14)
  if (config.kind === 'knowledge' && state.doc.schema_version < 15) bumpSchema(15)
  if (config.kind === 'crew' && state.doc.schema_version < 16) bumpSchema(16)
  if (config.kind === 'router' && state.doc.schema_version < 17) bumpSchema(17)
  if (config.kind === 'human_input' && state.doc.schema_version < 18) bumpSchema(18)
  if (config.kind === 'code' && state.doc.schema_version < 19) bumpSchema(19)
  if (config.kind === 'loop' && state.doc.schema_version < 20) bumpSchema(20)
  if (config.kind === 'guardrail' && state.doc.schema_version < 21) bumpSchema(21)
  if (config.kind === 'media' && state.doc.schema_version < 22) bumpSchema(22)
  if (config.kind === 'notify' && state.doc.schema_version < 23) bumpSchema(23)
  if (config.kind === 'cache' && state.doc.schema_version < 24) bumpSchema(24)
  if (config.kind === 'web_extract' && state.doc.schema_version < 25) bumpSchema(25)
  if (config.kind === 'data_table' && state.doc.schema_version < 26) bumpSchema(26)
  if ((config.output_schema || config.repair_on_invalid) && state.doc.schema_version < 20) bumpSchema(20)
  if ((config.kind === 'switch' || config.kind === 'subworkflow' || config.kind === 'mcp_tool') && state.doc.schema_version < 11) {
    state.doc.schema_version = 11
    if (previousVersion < 5) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: edge.to_port ?? 'main' }))
    }
    if (previousVersion < 3) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: edge.from_port ?? 'main' }))
    }
  }
  if (config.kind === 'checkpoint' && state.doc.schema_version < 10) {
    state.doc.schema_version = 10
    if (previousVersion < 5) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: edge.to_port ?? 'main' }))
    }
    if (previousVersion < 3) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: edge.from_port ?? 'main' }))
    }
  }
  if ((config.kind === 'trigger' || config.kind === 'memory') && state.doc.schema_version < 9) {
    state.doc.schema_version = 9
    if (previousVersion < 5) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: edge.to_port ?? 'main' }))
    }
    if (previousVersion < 3) {
      state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: edge.from_port ?? 'main' }))
    }
  }
  if (config.kind === 'condition' && previousVersion === 1) state.doc.schema_version = 3
  if (previousVersion === 1 && state.doc.schema_version >= 3) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, from_port: 'main' }))
  }
  if (previousVersion < 5 && state.doc.schema_version >= 5) {
    state.doc.edges = state.doc.edges.map(edge => ({ ...edge, to_port: 'main' }))
  }
  const parent = selectedNode() ?? state.doc.nodes[0]
  let count = state.doc.nodes.length
  while (state.doc.nodes.some((node) => node.id === `step-${count}`)) count++
  const previous = point(parent)
  const node = { id: `step-${count}`, ...config, position: { x: Math.min(previous.x + 230, 1100), y: previous.y + 110 } }
  ergonomics?.record()
  state.doc.nodes.push(node)
  if (node.kind === 'mcp_pure') state.doc.schema_version = 2
  state.doc.edges.push(edgeFrom(parent.id, node.id, undefined, node.inputs?.[0]))
  selectOnlyId(node.id)
  markDirty()
  draw()
}
function addExplorerNode(entry, position) {
  if (!state.doc || state.doc.schema_version === 2) return
  if (entry.tab === 'providers') {
    const provider = entry.provider
    if (provider.kind === 'acp') {
      addNode({
        kind: 'llm',
        agent_id: provider.id,
        model: {
          provider_id: providers.providers().find(item => item.enabled && item.kind !== 'acp')?.id ?? 'llama-local',
          prompt: `Ask ${provider.name} using the workflow input.`,
          output_field: 'reply',
        },
      })
    } else {
      addNode({
        kind: 'llm',
        model: {
          provider_id: provider.id,
          prompt: 'Respond using the workflow input.',
          output_field: 'reply',
        },
      })
    }
  } else if (entry.tab === 'agents') {
    const profile = agents.profile(entry.id)
    const harness = profile?.harness
      ?? (entry.agent?.kind === 'hermes_acp' ? 'hermes_acp' : 'local_llama')
    addNode({
      kind: 'agent',
      ...(profile ? { agent_id: profile.id } : {}),
      agent: {
        ...(profile ? { profile_id: profile.id } : { harness, provider_id: 'llama-local' }),
        prompt: `Delegate to ${entry.title} using the workflow input.`,
        output_field: 'reply',
      },
    })
  } else if (entry.tab === 'routines') {
    addTriggerNode(entry.routine?.trigger ?? { trigger_type: 'manual' })
  } else if (entry.tab === 'checkpoints') {
    addNode({
      kind: 'checkpoint',
      checkpoint: {
        label: entry.checkpoint?.label ?? 'Saved checkpoint',
        action: 'save',
        ...(entry.checkpoint?.provider_id ? { target_provider_id: entry.checkpoint.provider_id } : {}),
        ...(entry.checkpoint?.agent_profile_id ? { target_agent_id: entry.checkpoint.agent_profile_id } : {}),
      },
    })
  } else if (entry.tab === 'memory') {
    addNode({
      kind: 'memory',
      memory: {
        operation: 'read',
        namespace: entry.memory?.namespace ?? 'studio',
        key: entry.memory?.key ?? 'note',
        scope: entry.memory?.scope ?? 'workspace',
      },
    })
  } else if (entry.tab === 'skills') {
    const selected = selectedNode()
    if (selected?.kind === 'llm') {
      selected.model = { ...(selected.model ?? {}), skill_id: entry.id }
      markDirty()
      draw()
      renderInspector()
    } else if (selected?.kind === 'agent') {
      const skillIds = new Set(selected.agent?.skill_ids ?? [])
      skillIds.add(entry.id)
      selected.agent = { ...(selected.agent ?? {}), skill_ids: [...skillIds] }
      markDirty()
      draw()
      renderInspector()
    } else {
      addNode({
        kind: 'llm',
        model: {
          provider_id: providers.providers().find(item => item.enabled && item.kind !== 'acp')?.id ?? 'llama-local',
          skill_id: entry.id,
          prompt: entry.skill?.prompt_template ?? 'Apply the bound skill to the workflow input.',
          output_field: 'reply',
        },
      })
    }
  } else if (entry.tab === 'tools') {
    addNode({
      kind: 'mcp_tool',
      mcp_tool: { connector_id: entry.id },
    })
  }
  if (position && state.selected) {
    const node = selectedNode()
    node.position = position
    draw()
  }
}
viewport.addEventListener('dragover', event => {
  if ([...event.dataTransfer.types].includes('application/x-reddington-explorer')) {
    event.preventDefault()
    event.dataTransfer.dropEffect = 'copy'
  }
})
viewport.addEventListener('drop', action(event => {
  const entry = explorer.parseDrop(event)
  if (!entry) return
  event.preventDefault()
  const point = clientToCanvas(event.clientX, event.clientY)
  addExplorerNode(entry, { x: Math.round(point.x), y: Math.round(point.y) })
}))
byId('add-node').onclick = action(() => addNode({ kind: 'set', fields: {} }))
byId('add-condition').onclick = action(() => {
  if (!exactNumbers) throw new Error('Use the workflow API for conditions in browsers without exact JSON number support.')
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'condition', predicate: { op: 'exists', path: ['value'] } })
  byId('condition-path').focus()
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
byId('add-agent-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  const profile = agents.profiles().find(item => item.enabled) ?? { id: 'local-writer', name: 'Local writer' }
  addNode({
    kind: 'agent',
    agent_id: profile.id,
    agent: {
      profile_id: profile.id,
      prompt: 'Respond using the workflow input.',
      output_field: 'reply',
    },
  })
  byId('agent-node-prompt').focus()
})
byId('add-trigger-node').onclick = action(() => addTriggerNode({ trigger_type: 'manual' }))
byId('add-switch-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'switch',
    switch: {
      rules: [
        { branch: 'creative', path: ['task'], op: 'equals', value: 'creative' },
        { branch: 'structured', path: ['task'], op: 'equals', value: 'structured' },
      ],
      default_branch: 'fallback',
    },
  })
  byId('switch-rules').focus()
})
byId('add-subworkflow-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  const workflow = (explorer.catalog()?.workflows ?? []).find(item => item.id !== state.doc.id)
  addNode({
    kind: 'subworkflow',
    subworkflow: { workflow_id: workflow?.id ?? 'nested', max_depth: 4 },
  })
  byId('subworkflow-id').focus()
})
byId('add-checkpoint-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'checkpoint',
    checkpoint: { label: 'mid-session', action: 'save' },
  })
  byId('checkpoint-label').focus()
})
byId('add-memory-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'memory',
    memory: { operation: 'write', namespace: 'studio', key: 'note', value: 'ready', scope: 'workspace' },
  })
  byId('memory-node-key').focus()
})
byId('add-compare-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({ kind: 'compare', compare: compare.defaultBinding() })
  byId('compare-prompt').focus()
})
byId('add-http-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'http',
    http: { method: 'GET', url: '{{vars.API_BASE}}/status', timeout_ms: 10000, allow_private_hosts: false },
  })
  byId('http-url').focus()
})
byId('add-transform-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'transform',
    transform: { operation: 'pick', keys: ['status', 'ok', 'body_json_or_text'] },
  })
  byId('transform-operation').focus()
})
byId('add-knowledge-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'knowledge',
    knowledge: { operation: 'search', query: '{{input.prompt}}', top_k: 5 },
  })
  byId('knowledge-query').focus()
})
byId('add-crew-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'crew',
    crew: crew.defaultBinding(),
  })
  byId('crew-mode').focus()
})
byId('add-router-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'router',
    router: router.defaultBinding(),
  })
  byId('router-strategy').focus()
})
byId('add-human-input-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'human_input',
    human_input: humanInput.defaultBinding(),
  })
  byId('human-input-title').focus()
})
byId('add-code-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'code',
    code: codeNode.defaultBinding(),
  })
  byId('code-script').focus()
})
byId('add-loop-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'loop',
    loop: loopNode.defaultBinding(),
  })
  byId('loop-items-path').focus()
})
byId('add-guardrail-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'guardrail',
    guardrail: guardrailNode.defaultBinding(),
  })
  byId('guardrail-action').focus()
})
byId('add-media-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'media',
    media: mediaNode.defaultBinding(),
  })
  byId('media-mode').focus()
})
byId('add-notify-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'notify',
    notify: notifyNode.defaultBinding(),
  })
  byId('notify-channel').focus()
})
byId('add-cache-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'cache',
    cache: cacheNode.defaultBinding(),
  })
  byId('cache-mode').focus()
})
byId('add-web-extract-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'web_extract',
    web_extract: webExtractNode.defaultBinding(),
  })
  byId('web-extract-url').focus()
})
byId('add-data-table-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  addNode({
    kind: 'data_table',
    data_table: dataTableNode.defaultBinding(),
  })
  byId('data-table-name').focus()
})
byId('add-sticky-note')?.addEventListener('click', action(() => {
  annotations.addNote()
}))
byId('add-group-frame')?.addEventListener('click', action(() => {
  canvasGroupFrames.addGroup()
}))
byId('code-test-snippet')?.addEventListener('click', action(() => codeNode.testSnippet()))
for (const id of ['code-timeout', 'code-script']) {
  byId(id)?.addEventListener('change', action(() => {
    storeCode()
    codeNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['trigger-type', 'trigger-schedule', 'trigger-timezone', 'trigger-path', 'trigger-method', 'trigger-secret', 'trigger-response-mode', 'trigger-auth', 'trigger-signature-time', 'trigger-signature-header', 'trigger-allowed-ips', 'trigger-allowed-origins', 'trigger-raw-body']) {
  byId(id)?.addEventListener('change', action(() => {
    storeTrigger()
    triggerNode?.fillInspector(selectedNode())
    draw()
  }))
}
byId('guardrail-test-policy')?.addEventListener('click', action(() => guardrailNode.testPolicy()))
byId('media-test-extract')?.addEventListener('click', action(() => mediaNode.testExtract()))
byId('notify-test-payload')?.addEventListener('click', action(() => notifyNode.testPayload()))
for (const id of ['notify-channel', 'notify-severity', 'notify-title', 'notify-message', 'notify-webhook-env', 'notify-bot-token-env', 'notify-chat-id', 'notify-dry-run', 'notify-credential-profile', 'notify-email-cc', 'notify-email-bcc', 'notify-email-reply-to', 'notify-smtp-env', 'notify-email-from', 'notify-email-to']) {
  byId(id)?.addEventListener('change', action(() => {
    storeNotify()
    notifyNode?.fillInspector(selectedNode())
    draw()
  }))
}
byId('cache-test-action')?.addEventListener('click', action(() => cacheNode.testAction()))
byId('web-extract-test')?.addEventListener('click', action(() => webExtractNode.testExtract()))
byId('data-table-test')?.addEventListener('click', action(() => dataTableNode.testAction()))
for (const id of ['data-table-name', 'data-table-operation', 'data-table-key-field', 'data-table-record', 'data-table-filter-field', 'data-table-filter-value', 'data-table-limit', 'data-table-auto-create']) {
  byId(id)?.addEventListener('change', action(() => {
    storeDataTable()
    dataTableNode?.fillInspector(selectedNode())
    draw()
  }))
}
byId('web-extract-html-toggle')?.addEventListener('change', action(() => {
  webExtractNode.syncHtmlFields()
  storeWebExtract()
}))
for (const id of ['http-credential-profile', 'web-extract-credential-profile', 'notify-credential-profile']) {
  byId(id)?.addEventListener('change', action(() => {
    storeInspector()
    renderInspector()
    draw()
  }))
}
for (const id of ['web-extract-url', 'web-extract-html', 'web-extract-mode', 'web-extract-selector', 'web-extract-max-chars', 'web-extract-timeout', 'web-extract-auto-ingest', 'web-extract-collection', 'web-extract-credential-profile']) {
  byId(id)?.addEventListener('change', action(() => {
    storeWebExtract()
    webExtractNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['cache-mode', 'cache-namespace', 'cache-key-template', 'cache-value-template', 'cache-ttl-seconds']) {
  byId(id)?.addEventListener('change', action(() => {
    storeCache()
    cacheNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const button of document.querySelectorAll('[data-cache-ttl]')) {
  button.addEventListener('click', action(() => {
    cacheNode.applyPreset(button.dataset.cacheTtl)
    storeCache()
    cacheNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['media-file-id', 'media-mode', 'media-max-chars', 'media-collection', 'media-auto-ingest']) {
  byId(id)?.addEventListener('change', action(() => {
    storeMedia()
    mediaNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['guardrail-redact-pii', 'guardrail-blocked', 'guardrail-required', 'guardrail-max-length', 'guardrail-action']) {
  byId(id)?.addEventListener('change', action(() => {
    storeGuardrail()
    guardrailNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['loop-items-path', 'loop-item-var', 'loop-mode', 'loop-max-iterations', 'loop-action-kind', 'loop-continue-on-error', 'loop-template', 'loop-code-script', 'loop-provider', 'loop-prompt', 'loop-fallback-items']) {
  byId(id)?.addEventListener('change', action(() => {
    storeLoop()
    loopNode?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['output-schema-json', 'output-schema-repair']) {
  byId(id)?.addEventListener('change', action(() => {
    storeOutputSchema()
    outputSchema?.fillInspector(selectedNode())
    draw()
  }))
}
for (const id of ['human-input-title', 'human-input-instructions', 'human-input-require-decision', 'human-input-on-reject', 'human-input-timeout', 'human-input-on-timeout']) {
  byId(id)?.addEventListener('change', action(() => {
    storeHumanInput()
    humanInput?.fillInspector(selectedNode())
    draw()
  }))
}
byId('human-input-field-list')?.addEventListener('change', action(() => {
  storeHumanInput()
  draw()
}))
for (const id of ['router-strategy', 'router-fallback-refusal', 'router-prompt', 'router-default-provider']) {
  byId(id)?.addEventListener('change', action(() => {
    storeRouter()
    router?.fillInspector(selectedNode())
    draw()
  }))
}
byId('router-chain-list')?.addEventListener('change', action(() => {
  storeRouter()
  draw()
}))
byId('router-rule-list')?.addEventListener('change', action(() => {
  storeRouter()
  draw()
}))
for (const id of ['crew-mode', 'crew-rounds', 'crew-prompt']) {
  byId(id)?.addEventListener('change', action(() => {
    storeCrew()
    crew?.fillInspector(selectedNode())
    draw()
  }))
}
byId('crew-member-list')?.addEventListener('change', action(() => {
  storeCrew()
  draw()
}))
for (const id of ['knowledge-operation', 'knowledge-query', 'knowledge-top-k', 'knowledge-tag', 'knowledge-ingest-title', 'knowledge-content-template', 'knowledge-tags']) {
  byId(id)?.addEventListener('change', action(() => {
    storeKnowledge()
    knowledge?.fillInspector(selectedNode())
    draw()
  }))
}
byId('compare-add-candidate')?.addEventListener('click', action(() => {
  const node = selectedNode()
  if (node?.kind !== 'compare') return
  ergonomics?.record()
  const binding = node.compare ?? compare.defaultBinding()
  if ((binding.candidates ?? []).length >= 8) throw new Error('Compare nodes support at most 8 candidates.')
  binding.candidates = [...(binding.candidates ?? []), { id: `candidate-${(binding.candidates?.length ?? 0) + 1}`, provider_id: 'llama-local' }]
  node.compare = binding
  bumpSchema(13)
  markDirty()
  compare.fillInspector(node)
  draw()
}))
byId('compare-candidate-list')?.addEventListener('click', action((event) => {
  const button = event.target.closest('[data-remove]')
  if (!button) return
  const node = selectedNode()
  if (node?.kind !== 'compare') return
  const index = Number(button.dataset.remove)
  if ((node.compare?.candidates ?? []).length <= 2) throw new Error('Compare nodes require at least 2 candidates.')
  ergonomics?.record()
  node.compare.candidates.splice(index, 1)
  markDirty()
  compare.fillInspector(node)
  draw()
}))
byId('add-llm-node').onclick = action(() => {
  if (state.doc.schema_version === 2) return
  const provider = providers.providers().find(item => item.enabled && item.kind !== 'acp')
  addNode({
    kind: 'llm',
    model: {
      provider_id: provider?.id ?? 'llama-local',
      prompt: 'Respond using the workflow input.',
      output_field: 'reply',
    },
  })
  byId('llm-prompt').focus()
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
  if (!workflowMcp.capability || state.doc.schema_version >= 3 || state.doc.nodes.some((node) => node.kind === 'mcp_pure')) return
  const { tool, protocol, schema_sha256, fixture_sha256 } = workflowMcp.capability
  addNode({ kind: 'mcp_pure', mcp: { tool, protocol, schema_sha256, fixture_sha256, arguments: { text: '', limit: 16 } } })
  byId('mcp-node-text').focus()
})
byId('remove-node').onclick = action(() => {
  singleNodeAction()
  const node = selectedNode()
  if (!node || node.kind === 'manual' || node.kind === 'trigger') return
  ergonomics?.record()
  const incoming = state.doc.edges.find((edge) => edge.to === node.id)
  state.doc.nodes = state.doc.nodes.filter((item) => item.id !== node.id)
  if (node.kind === 'mcp_pure') state.doc.schema_version = 1
  const edges = state.doc.edges.filter(edge => edge.to !== node.id)
  state.doc.edges = incoming && node.kind !== 'join'
    ? edges.map(edge => edge.from === node.id ? edgeFrom(incoming.from, edge.to, incoming.from_port, edge.to_port) : edge)
    : edges.filter(edge => edge.from !== node.id)
  selectOnlyId(incoming?.from ?? state.doc.nodes.find(node => node.kind === 'manual' || node.kind === 'trigger').id)
  markDirty()
  draw()
})
byId('node-deactivated').onchange = action(toggleDeactivated)
byId('duplicate-node').onclick = action(duplicateNode)
byId('save').onclick = action(save)
byId('toggle-run-overlay').onclick = () => {
  const visible = resilience.toggle(graph)
  byId('toggle-run-overlay').setAttribute('aria-pressed', String(visible))
}
byId('clear-run-overlay').onclick = () => resilience.clear(graph)
// The run input and the workflow JSON box live in a dialog, so they can be read and
// typed in whatever else is open.
function openWorkflowIo(note, focus) {
  const dialog = byId('workflow-io-dialog')
  byId('workflow-io-status').textContent = note
  byId('workflow-io-status').dataset.error = 'false'
  byId('header-overflow-menu').dataset.open = 'false'
  if (!dialog.open) dialog.showModal()
  byId(focus)?.focus()
}
async function importWorkflowJson() {
  const bundle = object(byId('workflow-import-json').value, 'Workflow JSON bundle', workflowJson)
  if (!leaveDocument()) return
  const imported = await templates.importWorkflow(bundle)
  useDocument(imported.workflow, imported.revision)
  await listWorkflows()
  await explorer.refresh()
  byId('workflow-io-dialog').close()
  message(`Imported workflow ${imported.workflow.id}.`)
}
byId('run-input-open').onclick = () => openWorkflowIo(state.doc?.item_mode
  ? 'Send an object for one item, or an object with an items array for multiple items.'
  : 'Execute workflow sends this object to the trigger.', 'input')
byId('workflow-io-close').onclick = () => byId('workflow-io-dialog').close()
byId('workflow-io-fetch').onclick = async () => {
  const status = byId('workflow-io-status')
  const button = byId('workflow-io-fetch')
  const url = byId('workflow-import-url').value.trim()
  status.dataset.error = 'false'
  if (!url) {
    status.textContent = 'Type the address of a workflow JSON file first.'
    status.dataset.error = 'true'
    return
  }
  button.disabled = true
  status.textContent = 'Fetching…'
  try {
    const fetched = await templates.fetchFromUrl(url)
    byId('workflow-import-json').value = JSON.stringify(fetched.bundle, null, 2)
    const found = fetched.bundle.workflow
    status.textContent = `Fetched "${found.name}" (${found.nodes.length} nodes). Nothing is imported yet: read it above, then press Import this bundle.`
  } catch (error) {
    status.textContent = error.message
    status.dataset.error = 'true'
  } finally {
    button.disabled = false
  }
}
byId('workflow-io-import').onclick = async () => {
  try {
    await importWorkflowJson()
  } catch (error) {
    byId('workflow-io-status').textContent = error.message
    byId('workflow-io-status').dataset.error = 'true'
  }
}
byId('export-workflow').onclick = action(async () => {
  await save()
  const bundle = await templates.exportWorkflow(state.doc.id, state.revision)
  const encoded = JSON.stringify(bundle, null, 2)
  byId('workflow-import-json').value = encoded
  let copied = true
  try { await navigator.clipboard.writeText(encoded) } catch { copied = false }
  message(`Exported workflow ${state.doc.id}.`)
  openWorkflowIo(`Exported workflow ${state.doc.id}${copied ? ' and copied it to the clipboard' : ''}.`, 'workflow-import-json')
})
byId('mcp-tool-discover').onclick = action(discoverMcpTools)
byId('copy-cli-command').onclick = action(async () => {
  if (!state.doc?.id) throw new Error('Save the workflow before copying its CLI command.')
  await save()
  const command = `reddington run --workflow ${state.doc.id} --input '{}'`
  byId('workflow-import-json').value = command
  try { await navigator.clipboard.writeText(command) } catch { /* clipboard may be unavailable */ }
  message(`Headless command ready: ${command}`)
})
byId('import-workflow').onclick = action(async () => {
  // With nothing pasted yet, the menu entry shows where to paste.
  if (!byId('workflow-import-json').value.trim() || byId('workflow-import-json').value.startsWith('reddington run ')) {
    byId('workflow-import-json').value = ''
    openWorkflowIo('Paste an exported workflow bundle, then press Import this bundle.', 'workflow-import-json')
    return
  }
  await importWorkflowJson()
})
for (const id of ['node-notes', 'node-notes-in-flow']) {
  byId(id).onchange = action(() => {
    storeInspector()
    draw()
  })
}
for (const id of [
  'node-max-retries', 'node-backoff-ms', 'node-on-error', 'node-execute-once', 'node-always-output-data',
]) {
  byId(id).onchange = action(() => {
    storeInspector()
    draw()
  })
}
function syncRunLabel() {
  const plan = (byId('permission-mode').value || 'auto') === 'plan'
  const run = byId('run')
  run.textContent = plan ? 'Preview plan' : '▶ Execute workflow'
  run.setAttribute('aria-label', plan ? 'Preview plan' : 'Run workflow')
}
byId('permission-mode').onchange = action(() => {
  if (!state.doc) return
  state.doc.permission_mode = byId('permission-mode').value
  markDirty()
  syncRunLabel()
  draw()
})
byId('workflow-item-mode').onchange = action(() => {
  if (!state.doc) return
  ergonomics?.record()
  if (byId('workflow-item-mode').checked) {
    if (state.doc.nodes.some(node => node.join_first_produced)) {
      byId('workflow-item-mode').checked = false
      throw new Error('Choose Include each input on legacy Join nodes before enabling item mode.')
    }
    bumpSchema(32)
    state.doc.item_mode = true
  } else {
    if (state.doc.nodes.some(node => node.execute_once || node.always_output_data)) {
      byId('workflow-item-mode').checked = true
      throw new Error('Turn off Execute Once and Always Output Data on each node before disabling item mode.')
    }
    delete state.doc.item_mode
  }
  markDirty()
  renderInspector()
})
for (const id of ['join-item-merge', 'join-legacy-output']) {
  byId(id).onchange = action(storeJoinNames)
}
byId('node-permission-mode').onchange = action(() => {
  storeInspector()
  draw()
})
byId('toggle-explorer').onclick = () => {
  const closed = byId('workspace').dataset.explorer === 'closed'
  byId('workspace').dataset.explorer = closed ? 'open' : 'closed'
  byId('workspace').dataset.panel = closed ? 'ai' : ''
  byId('toggle-explorer').setAttribute('aria-pressed', String(closed))
}
async function previewPlan() {
  if (state.dirty || !state.revision) await save()
  const plan = await request(`/api/workflows/${state.doc.id}/plan`, { revision: state.revision })
  byId('plan-preview').textContent = JSON.stringify(plan, null, 2)
  compare.renderPlan(plan)
  resilience.showPlan(plan, graph)
  resilience.renderInspector(state.selected)
  const list = byId('delegation-trace-list')
  list.replaceChildren()
  for (const node of plan.nodes.filter(item => item.kind === 'agent')) {
    const item = document.createElement('li')
    item.textContent = `${node.id} · ${node.agent_name ?? node.agent_id ?? 'agent'} · ${node.provider_id ?? 'unresolved'}${node.fallback_provider_id ? ` → ${node.fallback_provider_id}` : ''} · ${node.permission_mode.replaceAll('_', ' ')}${node.requires_approval ? ' · approval gate' : ''}`
    list.append(item)
  }
  const switchList = byId('switch-trace-list')
  switchList.replaceChildren()
  for (const node of plan.nodes.filter(item => item.kind === 'switch')) {
    const item = document.createElement('li')
    item.textContent = `${node.id} · rules ${(node.switch_rules ?? []).length} · branches ${(node.switch_branches ?? []).join(', ')}`
    switchList.append(item)
  }
  const subList = byId('subworkflow-trace-list')
  subList.replaceChildren()
  for (const node of plan.nodes.filter(item => item.kind === 'subworkflow')) {
    const item = document.createElement('li')
    item.textContent = `${node.id} · expands ${node.subworkflow_id ?? 'workflow'} without side effects`
    subList.append(item)
  }
  if (views.mode() === 'canvas') views.apply('split')
  message(`Plan preview for revision ${plan.revision}.`)
  return plan
}
async function refreshPermissionApprovals(runId) {
  const panel = byId('permission-approvals')
  const list = byId('permission-approval-list')
  if (!runId) {
    panel.hidden = true
    list.replaceChildren()
    return
  }
  const gates = await request(`/api/runs/${runId}/permission-gates`, undefined, 'GET')
  const pending = gates.filter(gate => gate.state === 'awaiting_approval')
  list.replaceChildren()
  panel.hidden = pending.length === 0
  for (const gate of pending) {
    const item = document.createElement('li')
    item.textContent = `${gate.node_id} · ${gate.mode} · ${gate.action_class} `
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = 'Approve'
    button.onclick = action(async () => {
      await request(`/api/runs/${runId}/steps/${gate.node_id}/permission-approval`, {})
      await watch(runId)
    })
    item.append(button)
    list.append(item)
  }
}
// Runs the workflow. With `stopAfter`, a node id, the run goes up to that
// node: it and what leads to it run, and nothing after it or beside it.
async function executeWorkflow(stopAfter) {
  const input = object(byId('input').value, 'Run input', workflowJson)
  const attachments = files?.attachmentIds?.() ?? []
  if (attachments.length) {
    input.attachments = attachments.map(file_id => ({ file_id }))
    input.file_id = attachments[0]
  }
  await save()
  if ((state.doc.permission_mode ?? 'auto') === 'plan') {
    await previewPlan()
    if (views.mode() === 'canvas') views.apply('split')
    return
  }
  const upTo = stopAfter && state.doc.nodes.some(node => node.id === stopAfter) ? stopAfter : null
  const queued = await request('/api/runs', { workflow_id: state.doc.id, revision: state.revision, input, ...(upTo ? { stop_after: upTo } : {}) })
  if (views.mode() === 'canvas') views.apply('split')
  await watch(queued.run_id)
  await refreshPermissionApprovals(queued.run_id)
  await renderDelegationTraces(queued.run_id)
  await renderWorkspacePanels()
  message(upTo ? `Run #${queued.run_id} submitted, up to ${upTo}: the nodes after it do not run.` : `Run #${queued.run_id} submitted.`)
}
byId('run').onclick = action(async () => {
  const button = byId('run')
  button.disabled = true
  try {
    await executeWorkflow()
  } finally {
    button.disabled = false
  }
})
byId('preview-plan').onclick = action(previewPlan)
byId('routine-run').onclick = action(async () => {
  const id = byId('routine-inspector-id').value
  if (!id) throw new Error('Select a routine to run.')
  await inspectRoutineResult(await workspace.runRoutine(id))
})
byId('routine-plan').onclick = action(async () => {
  const id = byId('routine-inspector-id').value
  if (!id) throw new Error('Select a routine to plan.')
  await inspectRoutineResult(await workspace.planRoutine(id))
})
byId('toggle-side-chat').onclick = action(async () => {
  const drawer = byId('side-chat-drawer')
  const open = drawer.hidden
  drawer.hidden = !open
  byId('toggle-side-chat').setAttribute('aria-pressed', String(open))
  if (open) {
    if (views.mode() === 'canvas') views.apply('split')
    await refreshSideChat()
  }
})
byId('side-chat-new').onclick = action(async () => {
  await sideChat.create({
    title: `Side chat ${sideChat.threads().length + 1}`,
    workflow_id: state.doc?.id,
    session_id: 'studio',
  })
  renderSideChat()
  byId('side-chat-status').textContent = 'Opened an isolated side thread.'
})
byId('side-chat-thread').onchange = action(async ({ target }) => {
  if (!target.value) return
  await sideChat.openThread(target.value)
  renderSideChat()
})
byId('side-chat-send').onclick = action(async () => {
  const attached = files?.attachments?.() ?? []
  const suffix = attached.length ? `\n\nAttachments: ${attached.map(item => item.filename).join(', ')}` : ''
  const content = `${byId('side-chat-prompt').value.trim()}${suffix}`.trim()
  if (!content) throw new Error('Enter a side chat question.')
  if (!sideChat.thread()) {
    await sideChat.create({
      title: 'Side chat 1',
      workflow_id: state.doc?.id,
      session_id: 'studio',
    })
  }
  const turn = await sideChat.send(content)
  byId('side-chat-prompt').value = ''
  renderSideChat()
  byId('side-chat-status').textContent = `Answered by ${turn.provider_id}; the main run was not changed.`
})
byId('side-chat-promote-memory').onclick = action(async () => {
  const promoted = await sideChat.promote('memory', { namespace: 'studio', key: `side-${Date.now()}` })
  await renderWorkspacePanels()
  await explorer.refresh()
  byId('side-chat-status').textContent = `Promoted to memory ${promoted.memory_id}.`
})
byId('side-chat-promote-main').onclick = action(async () => {
  const promoted = await sideChat.promote('main')
  const current = byId('chat-prompt').value.trim()
  byId('chat-prompt').value = current ? `${current}\n${promoted.content}` : promoted.content
  byId('side-chat-status').textContent = 'Copied the side note into the main thread prompt.'
})
byId('save-chat-checkpoint').onclick = action(async () => {
  const created = await checkpoints.fromChat({
    label: `Chat ${state.doc?.name ?? 'session'}`,
    workflow_id: state.doc?.id,
    session_id: 'studio',
    prompt: byId('chat-prompt').value.trim() || undefined,
    chat_summary: byId('chat-prompt').value.trim() || 'Studio chat session',
    permission_mode: byId('permission-mode').value,
  })
  await explorer.refresh()
  message(`Saved checkpoint ${created.label}.`)
})
byId('chat-run').onclick = action(async () => {
  const prompt = byId('chat-prompt').value.trim()
  if (prompt === '/agents') {
    await agents.refresh()
    byId('plan-preview').textContent = agents.profiles().map(profile => `${profile.id} · ${profile.name} · ${profile.harness}`).join('\n') || 'No agent profiles.'
    if (views.mode() === 'canvas') views.apply('split')
    return
  }
  if (prompt === '/plan') {
    await previewPlan()
    return
  }
  if (prompt === '/generate' || prompt.startsWith('/generate ')) {
    const description = prompt.slice('/generate'.length).trim()
    if (views.mode() === 'canvas') views.apply('split')
    await generator.open(description || undefined)
    return
  }
  if (prompt === '/replay') {
    await replay.open()
    return
  }
  if (prompt === '/routines' || prompt === '/memory') {
    await renderWorkspacePanels()
    if (views.mode() === 'canvas') views.apply('split')
    return
  }
  if (prompt.startsWith('/run-routine ')) {
    const result = await workspace.runRoutine(prompt.slice('/run-routine '.length).trim())
    await inspectRoutineResult(result)
    return
  }
  if (prompt.startsWith('/plan-routine ')) {
    const result = await workspace.planRoutine(prompt.slice('/plan-routine '.length).trim())
    await inspectRoutineResult(result)
    return
  }
  if (prompt) {
    const input = object(byId('input').value, 'Run input', workflowJson)
    input.prompt = prompt
    const attachments = files?.attachmentIds?.() ?? []
    if (attachments.length) {
      input.attachments = attachments.map(file_id => ({ file_id }))
      input.file_id = attachments[0]
    }
    byId('input').value = JSON.stringify(input, null, 2)
  }
  await executeWorkflow()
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
  displayMemoryExpiry(time, expires)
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
  displayMemoryExpiry(byId('agent-shared-recorded-deadline'), turn.deadline_ms)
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
  const expires = displayMemoryExpiry(byId('agent-memory-recorded-expiry'), memory?.expires_ms)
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
  button.disabled = true
  try {
    showEffect(await request('/api/effects', effectRequest))
    effectRequest = undefined
  } finally {
    button.disabled = false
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
  byId('workspace').hidden = false
  byId('signin').hidden = true
  byId('sign-out').hidden = !session
  byId('memory-share-panel').hidden = !session?.memory_sharing
  byId('workflow-actions').hidden = profileOnly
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
    // Studio role (owner, editor or viewer): the server enforces it, the page only reflects it.
    const access = await request('/api/access')
    document.body.dataset.role = access.role
    if (session) byId('sign-out').textContent = `Sign out · ${access.actor} (${access.role})`
    if (!access.can.edit) {
      byId('workflow-item-mode').disabled = true
      byId('join-item-merge').disabled = true
      byId('join-legacy-output').disabled = true
      for (const id of ['save', 'run']) byId(id).title = 'Your role is viewer: read-only'
    }
    if (session?.principal.role === 'operator') {
      schedules.attach()
      webhooks.attach()
      byId('skill-admin').hidden = false
      renderSkillAdmin()
      workflowMcp.capability = await request('/api/mcp/workflow')
    }
    await providers.attach()
    picker.refresh()
    await agents.refresh()
    await skills.refresh()
    await connectors.refresh()
    fillAgentSelects()
    await live.refreshWorkspaces()
    await live.refreshApprovals()
    await explorer.refresh()
    await prompts.refresh()
    await evals.refresh()
    await workspace.refresh()
    await checkpoints.refresh()
    await refreshSideChat()
    await credentials?.refresh()
    await cloudroom?.refresh()
    // Integration actions join the node drawer; the hub itself loads on demand.
    await integrations?.loadActions().catch(() => {})
    await renderWorkspacePanels()
    await triggerNode?.refresh()
    const saved = await listWorkflows()
    drafts.refresh().catch(() => {})
    const editable = saved.find(entry => entry.schema_version < 3 || exactNumbers)
    if (editable) await openWorkflow(editable.id)
    else newDocument()
  }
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
  goals.reset()
  kanban.reset()
  routines.reset()
  schedules.reset()
  webhooks.reset()
  providers.reset()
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
    if (session?.principal.role === 'profile') {
      goals.attach(session.principal.profile)
      kanban.attach(session.principal.profile)
      routines.attach(session.principal.profile)
    }
    if (session?.principal.role === 'operator') {
      schedules.attach()
      webhooks.attach()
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
