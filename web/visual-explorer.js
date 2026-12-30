import { agentToolSelection } from './agent-profiles.js'

const tabs = [
  { id: 'providers', label: 'AIs' },
  { id: 'agents', label: 'Agents' },
  { id: 'skills', label: 'Skills' },
  { id: 'tools', label: 'Tools / MCP' },
  { id: 'workflows', label: 'Workflows' },
  { id: 'routines', label: 'Routines' },
  { id: 'memory', label: 'Memory' },
  { id: 'checkpoints', label: 'Checkpoints' },
  { id: 'templates', label: 'Templates' },
  { id: 'prompts', label: 'Prompts' },
  { id: 'evals', label: 'Evals' },
  { id: 'variables', label: 'Variables' },
  { id: 'knowledge', label: 'Knowledge' },
  { id: 'files', label: 'Files' },
  { id: 'cache', label: 'Cache' },
  { id: 'tables', label: 'Tables' },
  { id: 'published', label: 'Published' },
  { id: 'credentials', label: 'Credentials' },
  { id: 'tests', label: 'Tests' },
  { id: 'analytics', label: 'Analytics' },
  { id: 'audit', label: 'Audit' },
  { id: 'integrations', label: 'Integrations' },
]

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function matches(query, values) {
  if (!query) return true
  return values.some(value => String(value ?? '').toLowerCase().includes(query))
}

export function visualExplorer({ request, scoped = path => path, favorites, onFavoritesChanged, onAdd, onOpenWorkflow, onCreateAgent, onCreateRoutine, onCreateMemory, onCreateCheckpoint, onTeleportCheckpoint, onResumeCheckpoint, onExportCheckpoint, onImportCheckpoint, onRunRoutine, onPlanRoutine, onSaveSkill, onToggleSkill, onSkillVersions, onSaveConnector, onCheckConnector, onUseTemplate, onOpenAnalytics, onOpenHistory, onOpenPrompts, onOpenEvals, onOpenVariables, renderVariables, onOpenKnowledge, renderKnowledge, onOpenFiles, renderFiles, onOpenCache, renderCache, onOpenTables, renderTables, onOpenPublished, renderPublished, onOpenCredentials, renderCredentials, onOpenTests, renderTests, onOpenAudit, renderAudit, onOpenIntegrations, renderIntegrations, onUsePrompt }) {
  const scopedNavigator = () => scoped('/api/navigator')
  const root = document.getElementById('visual-explorer')
  const search = document.getElementById('explorer-search')
  const tabList = document.getElementById('explorer-tabs')
  const list = document.getElementById('explorer-list')
  const favoriteFilter = document.getElementById('explorer-favorites-only')
  let loadedFavoritesScope = null
  let catalogRequest = 0
  const status = document.getElementById('explorer-status')
  const createForm = document.getElementById('agent-create')
  const profileTools = createForm && agentToolSelection(document.getElementById('agent-create-tool-preset'),
    document.getElementById('agent-create-tools'), { request, scoped })
  const createPanel = document.getElementById('agent-create-panel')
  const routinePanel = document.getElementById('routine-create-panel')
  const routineForm = document.getElementById('routine-create')
  const memoryPanel = document.getElementById('memory-create-panel')
  const memoryForm = document.getElementById('memory-create')
  const checkpointPanel = document.getElementById('checkpoint-create-panel')
  const checkpointForm = document.getElementById('checkpoint-create')
  const checkpointImport = document.getElementById('checkpoint-import')
  const skillPanel = document.getElementById('skill-create-panel')
  const skillForm = document.getElementById('skill-create')
  const mcpPanel = document.getElementById('mcp-create-panel')
  const mcpForm = document.getElementById('mcp-create')
  const state = { catalog: { providers: [], agents: [], skills: [], studio_skills: [], mcp_connectors: [], workflows: [], routines: [], memory: [], checkpoints: [], templates: [], prompts: [] }, tab: 'providers', editingSkill: null }

  function setStatus(text, error = false) {
    status.textContent = text
    status.dataset.error = String(error)
  }

  function itemButton(entry) {
    const button = document.createElement('div')
    button.setAttribute('role', 'button')
    button.tabIndex = 0
    button.className = 'explorer-item'
    button.draggable = entry.tab !== 'workflows'
    button.dataset.kind = entry.kind
    button.dataset.tab = entry.tab
    button.dataset.id = entry.id
    const title = document.createElement('strong')
    title.textContent = entry.title
    const meta = document.createElement('span')
    meta.textContent = entry.meta
    button.append(title, meta)
    for (const item of entry.badges ?? []) button.append(badge(item.text, item.kind))
    if (entry.tab === 'agents' && entry.agent?.profile) {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const check = document.createElement('button')
      check.type = 'button'
      check.textContent = 'Check route'
      check.onkeydown = event => event.stopPropagation()
      check.onclick = async event => {
        event.stopPropagation()
        check.disabled = true
        meta.textContent = 'Resolving profile defaults…'
        try {
          const result = await request(`/api/agent-profiles/${encodeURIComponent(entry.id)}/resolve`, {})
          if (!button.isConnected || state.tab !== 'agents') return
          const resolved = result.resolution
          if (resolved.state !== 'resolved') {
            meta.textContent = `Configuration only · unresolved: ${resolved.reason ?? 'no route'}`
            return
          }
          const route = resolved.route
          const primary = resolved.primary
          const fallback = resolved.fallback
          const primaryStatus = primary.configured ? 'configured' : primary.issues.join('; ')
          const fallbackStatus = fallback
            ? ` · fallback ${fallback.provider_id}: ${fallback.configured ? 'configured' : fallback.issues.join('; ')}`
            : ''
          meta.textContent = `Configuration only · ${route.provider_id} · ${route.classification}/${route.locality} · ${primaryStatus}${fallbackStatus} · ${route.permission_mode}`
        } catch (error) {
          if (button.isConnected && state.tab === 'agents') meta.textContent = error.message
        } finally {
          check.disabled = false
        }
      }
      actions.append(check)
      button.append(actions)
    }
    if (entry.tab === 'skills' && entry.skill?.prompt_template) {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const edit = document.createElement('button')
      edit.type = 'button'
      edit.textContent = 'Edit'
      edit.onclick = event => {
        event.stopPropagation()
        fillSkillForm(entry.skill)
      }
      const toggle = document.createElement('button')
      toggle.type = 'button'
      toggle.textContent = entry.skill.enabled ? 'Disable' : 'Enable'
      toggle.onclick = event => {
        event.stopPropagation()
        onToggleSkill?.(entry.skill)
      }
      const versions = document.createElement('button')
      versions.type = 'button'
      versions.textContent = 'Versions'
      versions.onclick = event => {
        event.stopPropagation()
        onSkillVersions?.(entry.skill, button)
      }
      const download = document.createElement('button')
      download.type = 'button'
      download.textContent = 'SKILL.md'
      download.onclick = async event => {
        event.stopPropagation()
        download.disabled = true
        try {
          const result = await request(`/api/studio-skills/${encodeURIComponent(entry.id)}/markdown`, undefined, 'GET')
          const url = URL.createObjectURL(new Blob([result.markdown], { type: 'text/markdown;charset=utf-8' }))
          const link = document.createElement('a')
          link.href = url
          link.download = result.filename
          link.click()
          setTimeout(() => URL.revokeObjectURL(url), 1000)
          setStatus('Exported portable instructions only, without tool permissions or activation.')
        } catch (error) {
          setStatus(error.message, true)
        } finally {
          download.disabled = false
        }
      }
      actions.append(edit, toggle, versions, download)
      button.append(actions)
    }
    if (entry.tab === 'tools') {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const check = document.createElement('button')
      check.type = 'button'
      check.textContent = 'Check'
      check.onclick = event => {
        event.stopPropagation()
        onCheckConnector?.(entry.connector)
      }
      actions.append(check)
      button.append(actions)
    }
    if (entry.tab === 'checkpoints') {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const teleport = document.createElement('button')
      teleport.type = 'button'
      teleport.textContent = 'Handoff'
      teleport.onclick = event => {
        event.stopPropagation()
        onTeleportCheckpoint?.(entry.checkpoint)
      }
      const exportButton = document.createElement('button')
      exportButton.type = 'button'
      exportButton.textContent = 'Export'
      exportButton.onclick = event => {
        event.stopPropagation()
        onExportCheckpoint?.(entry.checkpoint)
      }
      actions.append(teleport)
      if (entry.checkpoint.run_id && entry.checkpoint.active_node_id && !entry.checkpoint.parent_checkpoint_id) {
        const resume = document.createElement('button')
        resume.type = 'button'
        resume.textContent = 'Resume'
        resume.onclick = event => {
          event.stopPropagation()
          onResumeCheckpoint?.(entry.checkpoint)
        }
        actions.append(resume)
      }
      actions.append(exportButton)
      button.append(actions)
    }
    if (entry.tab === 'workflows') {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const historyButton = document.createElement('button')
      historyButton.type = 'button'
      historyButton.textContent = 'History'
      historyButton.onclick = event => {
        event.stopPropagation()
        onOpenHistory?.(entry.id)
      }
      const favorite = document.createElement('button')
      favorite.type = 'button'
      favorite.dataset.workflowFavorite = entry.id
      favorite.textContent = entry.favorite ? '★' : '☆'
      favorite.setAttribute('aria-label', `Favorite ${entry.title}`)
      favorite.setAttribute('aria-pressed', String(entry.favorite))
      favorite.onkeydown = event => event.stopPropagation()
      const scope = loadedFavoritesScope
      favorite.onclick = event => {
        event.stopPropagation()
        try {
          favorites.toggle(entry.id, scope)
          onFavoritesChanged()
          render()
          const next = list.querySelector(`[data-workflow-favorite="${CSS.escape(entry.id)}"]`)
          const target = next ?? favoriteFilter
          target.focus()
        } catch (error) {
          setStatus(error.message, true)
        }
      }
      actions.append(historyButton, favorite)
      button.append(actions)
    }
    if (entry.tab === 'templates') {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const use = document.createElement('button')
      use.type = 'button'
      use.textContent = 'Use Template'
      use.onclick = event => {
        event.stopPropagation()
        onUseTemplate?.(entry.template)
      }
      actions.append(use)
      button.append(actions)
    }
    if (entry.tab === 'routines') {
      const actions = document.createElement('span')
      actions.className = 'explorer-actions'
      const run = document.createElement('button')
      run.type = 'button'
      run.textContent = 'Run'
      run.onclick = event => {
        event.stopPropagation()
        onRunRoutine?.(entry.id)
      }
      const plan = document.createElement('button')
      plan.type = 'button'
      plan.textContent = 'Plan'
      plan.onclick = event => {
        event.stopPropagation()
        onPlanRoutine?.(entry.id)
      }
      actions.append(run, plan)
      button.append(actions)
    }
    const activate = () => {
      if (entry.tab === 'workflows') onOpenWorkflow(entry.id)
      else if (entry.tab === 'prompts') onUsePrompt?.(entry.prompt)
      else if (entry.tab !== 'templates') onAdd(entry)
    }
    button.onclick = activate
    button.onkeydown = event => {
      if (event.key === 'Enter' || event.key === ' ') {
        event.preventDefault()
        activate()
      }
    }
    button.addEventListener('dragstart', event => {
      if (entry.tab === 'workflows') {
        event.preventDefault()
        return
      }
      event.dataTransfer.setData('application/x-reddington-explorer', JSON.stringify(entry))
      event.dataTransfer.effectAllowed = 'copy'
    })
    return button
  }

  function entries() {
    const query = search.value.trim().toLowerCase()
    if (state.tab === 'providers') {
      return state.catalog.providers
        .filter(provider => matches(query, [provider.id, provider.name, provider.model_id, provider.classification, provider.locality]))
        .map(provider => ({
          tab: 'providers',
          id: provider.id,
          kind: 'llm',
          title: provider.name,
          meta: `${provider.model_id} · ${provider.kind.replaceAll('_', ' ')}`,
          badges: [
            { text: provider.classification, kind: provider.classification },
            { text: provider.locality, kind: provider.locality },
          ],
          provider,
        }))
    }
    if (state.tab === 'agents') {
      return state.catalog.agents
        .filter(agent => matches(query, [agent.id, agent.name, agent.kind]))
        .map(agent => ({
          tab: 'agents',
          id: agent.id,
          kind: agent.kind === 'delegation' ? 'mcp_pure' : 'agent',
          title: agent.name,
          meta: agent.profile
            ? `${agent.id} · ${agent.available ? 'enabled · route unverified' : 'disabled'}`
            : (agent.available ? `${agent.id} · ${agent.kind.replaceAll('_', ' ')}` : `${agent.id} · unavailable`),
          badges: [{ text: agent.kind.replaceAll('_', ' '), kind: 'agent' }],
          agent,
        }))
    }
    if (state.tab === 'skills') {
      const studio = (state.catalog.studio_skills ?? [])
        .filter(skill => matches(query, [skill.id, skill.name, skill.description, ...(skill.tags ?? [])]))
        .map(skill => ({
          tab: 'skills',
          id: skill.id,
          kind: 'llm',
          title: skill.name,
          meta: `${skill.id} · ${skill.preferred_model_class} · ${skill.enabled ? 'enabled' : 'disabled'}`,
          badges: [
            { text: skill.preferred_model_class, kind: skill.preferred_model_class === 'any' ? 'skill' : skill.preferred_model_class },
            { text: skill.enabled ? 'enabled' : 'disabled', kind: 'workflow' },
          ],
          skill,
        }))
      const published = (state.catalog.skills ?? [])
        .filter(skill => matches(query, [skill.id, skill.title]))
        .map(skill => ({
          tab: 'skills',
          id: skill.id,
          kind: 'llm',
          title: skill.title,
          meta: `${skill.id} · revision ${skill.revision}`,
          badges: [{ text: 'published', kind: 'skill' }],
          skill,
        }))
      return [...studio, ...published]
    }
    if (state.tab === 'tools') {
      return (state.catalog.mcp_connectors ?? [])
        .filter(connector => matches(query, [connector.id, connector.name, connector.transport, ...(connector.tags ?? [])]))
        .map(connector => ({
          tab: 'tools',
          id: connector.id,
          kind: 'mcp_tool',
          title: connector.name,
          meta: `${connector.id} · ${connector.transport} · ${connector.health_status}`,
          badges: [
            { text: connector.transport, kind: 'skill' },
            { text: connector.health_status, kind: connector.health_status === 'healthy' ? 'local' : 'workflow' },
            { text: connector.enabled ? 'enabled' : 'disabled', kind: 'workflow' },
          ],
          connector,
        }))
    }
    if (state.tab === 'routines') {
      return (state.catalog.routines ?? [])
        .filter(routine => matches(query, [routine.id, routine.name, routine.workflow_id, routine.trigger?.trigger_type]))
        .map(routine => ({
          tab: 'routines',
          id: routine.id,
          kind: 'trigger',
          title: routine.name,
          meta: `${routine.workflow_id} · ${routine.trigger?.trigger_type ?? 'manual'}`,
          badges: [
            { text: routine.enabled ? 'enabled' : 'disabled', kind: 'workflow' },
            { text: routine.permission_mode.replaceAll('_', ' '), kind: 'agent' },
          ],
          routine,
        }))
    }
    if (state.tab === 'checkpoints') {
      return (state.catalog.checkpoints ?? [])
        .filter(checkpoint => matches(query, [checkpoint.id, checkpoint.label, checkpoint.workflow_id, checkpoint.provider_id, checkpoint.agent_profile_id, checkpoint.classification, checkpoint.locality]))
        .map(checkpoint => ({
          tab: 'checkpoints',
          id: checkpoint.id,
          kind: 'checkpoint',
          title: checkpoint.label,
          meta: `${checkpoint.provider_id ?? 'unbound'} · ${checkpoint.agent_profile_id ?? 'no agent'}`,
          badges: [
            { text: checkpoint.classification ?? 'standard', kind: checkpoint.classification ?? 'standard' },
            { text: checkpoint.locality ?? 'local', kind: checkpoint.locality ?? 'local' },
            { text: checkpoint.permission_mode.replaceAll('_', ' '), kind: 'workflow' },
          ],
          checkpoint,
        }))
    }
    if (state.tab === 'templates') {
      return (state.catalog.templates ?? [])
        .filter(template => matches(query, [template.id, template.name, template.summary]))
        .map(template => ({
          tab: 'templates',
          id: template.id,
          kind: 'trigger',
          title: template.name,
          meta: template.summary,
          badges: [{ text: `schema ${template.schema_version}`, kind: 'workflow' }],
          template,
        }))
    }
    if (state.tab === 'prompts') {
      return (state.catalog.prompts ?? [])
        .filter(prompt => matches(query, [prompt.id, prompt.name, prompt.description, prompt.recommended_profile, ...(prompt.tags ?? [])]))
        .map(prompt => ({
          tab: 'prompts',
          id: prompt.id,
          kind: 'llm',
          title: prompt.name,
          meta: `${prompt.id} · ${prompt.recommended_profile} · v${prompt.version}`,
          badges: [
            { text: prompt.recommended_profile ?? 'any', kind: prompt.recommended_profile === 'any' ? 'skill' : prompt.recommended_profile },
          ],
          prompt,
        }))
    }
    if (state.tab === 'memory') {
      return (state.catalog.memory ?? [])
        .filter(entry => matches(query, [entry.id, entry.namespace, entry.key, entry.scope, ...(entry.tags ?? [])]))
        .map(entry => ({
          tab: 'memory',
          id: entry.id,
          kind: 'memory',
          title: `${entry.namespace}/${entry.key}`,
          meta: `${entry.scope} · ${new Date(entry.updated_at).toLocaleString()}`,
          badges: (entry.tags ?? []).slice(0, 3).map(tag => ({ text: tag, kind: 'skill' })),
          memory: entry,
        }))
    }
    if (loadedFavoritesScope !== favorites.currentScope()) return []
    const favoriteIds = favorites.read()
    return favorites.first(state.catalog.workflows, favoriteIds)
      .filter(workflow => (!favoriteFilter.checked || favoriteIds.has(workflow.id)) &&
        matches(query, [workflow.id, workflow.name]))
      .map(workflow => ({
        tab: 'workflows',
        id: workflow.id,
        favorite: favoriteIds.has(workflow.id),
        kind: 'manual',
        title: workflow.name,
        meta: `${workflow.id} · revision ${workflow.revision}`,
        badges: [{ text: `schema ${workflow.schema_version}`, kind: 'workflow' }],
        workflow,
      }))
  }

  function render() {
    tabList.replaceChildren()
    for (const tab of tabs) {
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = tab.label
      button.setAttribute('aria-pressed', String(state.tab === tab.id))
      button.onclick = () => {
        state.tab = tab.id
        if (tab.id === 'analytics') onOpenAnalytics?.()
        if (tab.id === 'prompts') onOpenPrompts?.()
        if (tab.id === 'evals') onOpenEvals?.()
        if (tab.id === 'variables') onOpenVariables?.()
        if (tab.id === 'files') onOpenFiles?.()
        if (tab.id === 'cache') onOpenCache?.()
        if (tab.id === 'tables') onOpenTables?.()
        if (tab.id === 'credentials') onOpenCredentials?.()
        if (tab.id === 'tests') onOpenTests?.()
        if (tab.id === 'audit') onOpenAudit?.()
        if (tab.id === 'integrations') onOpenIntegrations?.()
        render()
      }
      tabList.append(button)
    }
    favoriteFilter.parentElement.hidden = state.tab !== 'workflows'
    if (createPanel) createPanel.hidden = state.tab !== 'agents'
    if (createForm) createForm.hidden = false
    if (routinePanel) routinePanel.hidden = state.tab !== 'routines'
    if (memoryPanel) memoryPanel.hidden = state.tab !== 'memory'
    if (checkpointPanel) checkpointPanel.hidden = state.tab !== 'checkpoints'
    if (skillPanel) skillPanel.hidden = state.tab !== 'skills'
    if (mcpPanel) mcpPanel.hidden = state.tab !== 'tools'
    list.replaceChildren()
    if (state.tab === 'analytics') {
      const hint = document.createElement('p')
      hint.className = 'explorer-empty'
      hint.textContent = 'Workspace analytics open in the Analytics drawer. Click a recent run to inspect it on the canvas.'
      list.append(hint)
      return
    }
    if (state.tab === 'evals') {
      const hint = document.createElement('p')
      hint.className = 'explorer-empty'
      hint.textContent = 'Evaluation suites open in the Evals drawer. Build a suite, pick providers, and run the matrix.'
      list.append(hint)
      return
    }
    if (state.tab === 'variables') {
      renderVariables?.(list)
      return
    }
    if (state.tab === 'knowledge') {
      renderKnowledge?.(list)
      return
    }
    if (state.tab === 'files') {
      renderFiles?.(list)
      return
    }
    if (state.tab === 'cache') {
      renderCache?.(list)
      return
    }
    if (state.tab === 'tables') {
      renderTables?.(list)
      return
    }
    if (state.tab === 'published') {
      renderPublished?.(list)
      return
    }
    if (state.tab === 'credentials') {
      renderCredentials?.(list)
      return
    }
    if (state.tab === 'tests') {
      renderTests?.(list)
      return
    }
    if (state.tab === 'audit') {
      renderAudit?.(list)
      return
    }
    if (state.tab === 'integrations') {
      renderIntegrations?.(list)
      return
    }
    const items = entries()
    if (!items.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No matching items.'
      list.append(empty)
      return
    }
    for (const entry of items) list.append(itemButton(entry))
  }

  async function refresh() {
    const scope = favorites.currentScope()
    const generation = ++catalogRequest
    const current = () => generation === catalogRequest && scope === favorites.currentScope()
    try {
      const catalog = await request(scopedNavigator(), undefined, 'GET')
      if (!current()) return
      catalog.templates = await request('/api/workflow-templates', undefined, 'GET').catch(() => [])
      if (!current()) return
      catalog.prompts = await request(scoped('/api/prompts'), undefined, 'GET').catch(() => [])
      if (!current()) return
      if (loadedFavoritesScope !== scope) favoriteFilter.checked = false
      loadedFavoritesScope = scope
      state.catalog = catalog
      fillCheckpointSelects()
      const routines = state.catalog.routines?.length ?? 0
      const memory = state.catalog.memory?.length ?? 0
      const checkpoints = state.catalog.checkpoints?.length ?? 0
      const skills = (state.catalog.studio_skills?.length ?? 0) + (state.catalog.skills?.length ?? 0)
      const tools = state.catalog.mcp_connectors?.length ?? 0
      setStatus(`${state.catalog.providers.length} AIs · ${state.catalog.agents.length} agents · ${skills} skills · ${tools} tools · ${routines} routines · ${memory} memory · ${checkpoints} checkpoints`)
      render()
    } catch (error) {
      if (current()) setStatus(error.message, true)
    }
  }

  function fillCheckpointSelects() {
    const providerSelect = document.getElementById('checkpoint-create-provider')
    const agentSelect = document.getElementById('checkpoint-create-agent')
    if (providerSelect) {
      const current = providerSelect.value
      providerSelect.replaceChildren(new Option('Keep unbound', ''))
      for (const provider of state.catalog.providers ?? []) {
        providerSelect.add(new Option(`${provider.name} · ${provider.classification} · ${provider.locality}`, provider.id))
      }
      if ([...providerSelect.options].some(option => option.value === current)) providerSelect.value = current
    }
    if (agentSelect) {
      const current = agentSelect.value
      agentSelect.replaceChildren(new Option('Keep unbound', ''))
      for (const agent of state.catalog.agents ?? []) {
        agentSelect.add(new Option(agent.name, agent.id))
      }
      if ([...agentSelect.options].some(option => option.value === current)) agentSelect.value = current
    }
  }

  function fillSkillForm(skill) {
    state.editingSkill = skill.id
    document.getElementById('skill-create-id').value = skill.id
    document.getElementById('skill-create-id').readOnly = true
    document.getElementById('skill-create-name').value = skill.name
    document.getElementById('skill-create-description').value = skill.description ?? ''
    document.getElementById('skill-create-template').value = skill.prompt_template ?? ''
    document.getElementById('skill-create-tags').value = (skill.tags ?? []).join(', ')
    document.getElementById('skill-create-class').value = skill.preferred_model_class ?? 'any'
    document.getElementById('skill-create-tools').value = (skill.allowed_tool_ids ?? []).join(', ')
    if (skillPanel) skillPanel.open = true
  }

  search.addEventListener('input', render)
  favoriteFilter.addEventListener('change', render)
  if (createForm) {
    createForm.onsubmit = async event => {
      event.preventDefault()
      if (!onCreateAgent) return
      try {
        await onCreateAgent({
          id: document.getElementById('agent-create-id').value.trim(),
          name: document.getElementById('agent-create-name').value.trim(),
          harness: document.getElementById('agent-create-harness').value,
          provider_id: document.getElementById('agent-create-provider').value || undefined,
          fallback_provider_id: document.getElementById('agent-create-fallback').value || undefined,
          routing_classification: document.getElementById('agent-create-class').value || undefined,
          routing_locality: document.getElementById('agent-create-locality').value || undefined,
          permission_mode: document.getElementById('agent-create-mode').value,
          allowed_tools: profileTools.read(),
        })
        createForm.reset()
        await refresh()
        setStatus('Agent profile saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  if (routineForm) {
    routineForm.onsubmit = async event => {
      event.preventDefault()
      if (!onCreateRoutine) return
      const triggerType = document.getElementById('routine-create-trigger').value
      const trigger = { trigger_type: triggerType }
      if (triggerType === 'schedule') trigger.schedule = document.getElementById('routine-create-schedule').value.trim()
      if (triggerType === 'webhook') {
        trigger.path = document.getElementById('routine-create-path').value.trim()
        trigger.method = 'POST'
      }
      try {
        await onCreateRoutine({
          id: document.getElementById('routine-create-id').value.trim(),
          name: document.getElementById('routine-create-name').value.trim(),
          workflow_id: document.getElementById('routine-create-workflow').value.trim(),
          trigger,
          permission_mode: document.getElementById('routine-create-mode').value,
          enabled: true,
          input: {},
        })
        routineForm.reset()
        await refresh()
        setStatus('Routine saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  if (memoryForm) {
    memoryForm.onsubmit = async event => {
      event.preventDefault()
      if (!onCreateMemory) return
      const raw = document.getElementById('memory-create-value').value
      let value = raw
      try { value = JSON.parse(raw) } catch { /* keep text */ }
      try {
        await onCreateMemory({
          namespace: document.getElementById('memory-create-namespace').value.trim(),
          key: document.getElementById('memory-create-key').value.trim(),
          value,
          tags: document.getElementById('memory-create-tags').value.split(',').map(item => item.trim()).filter(Boolean),
          scope: 'workspace',
        })
        memoryForm.reset()
        document.getElementById('memory-create-namespace').value = 'studio'
        await refresh()
        setStatus('Memory entry saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  if (checkpointForm) {
    checkpointForm.onsubmit = async event => {
      event.preventDefault()
      if (!onCreateCheckpoint) return
      try {
        await onCreateCheckpoint({
          label: document.getElementById('checkpoint-create-label').value.trim(),
          provider_id: document.getElementById('checkpoint-create-provider').value || undefined,
          agent_profile_id: document.getElementById('checkpoint-create-agent').value || undefined,
        })
        checkpointForm.reset()
        await refresh()
        setStatus('Checkpoint saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  if (checkpointImport) {
    checkpointImport.onsubmit = async event => {
      event.preventDefault()
      if (!onImportCheckpoint) return
      try {
        const bundle = JSON.parse(document.getElementById('checkpoint-import-json').value)
        await onImportCheckpoint(bundle)
        checkpointImport.reset()
        await refresh()
        setStatus('Teleport bundle imported.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  const markdownFile = document.getElementById('skill-markdown-file')
  const markdownImport = document.getElementById('skill-markdown-import')
  if (markdownImport && markdownFile) {
    markdownImport.onclick = async () => {
      const file = markdownFile.files?.[0]
      if (!file || file.size > 12 * 1024) {
        setStatus('Choose a UTF-8 SKILL.md file up to 12 KiB.', true)
        return
      }
      markdownImport.disabled = true
      try {
        const markdown = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer())
        const preview = await request('/api/studio-skills/markdown/import', { markdown })
        if (!confirm(`Import "${preview.draft.id}" as a new disabled skill?\n\n${preview.draft.description}\n\nNo tools or activation are imported. Review its instructions before enabling.`)) return
        const result = await request('/api/studio-skills/markdown/import', { markdown, commit: true })
        markdownFile.value = ''
        await refresh()
        setStatus(`Imported ${result.skill.id} (disabled). Edit and review it before enabling.`)
      } catch (error) {
        setStatus(error.message, true)
      } finally {
        markdownImport.disabled = false
      }
    }
  }
  if (skillForm) {
    skillForm.onsubmit = async event => {
      event.preventDefault()
      if (!onSaveSkill) return
      const id = document.getElementById('skill-create-id').value.trim()
      const draft = {
        name: document.getElementById('skill-create-name').value.trim(),
        description: document.getElementById('skill-create-description').value.trim(),
        prompt_template: document.getElementById('skill-create-template').value.trim(),
        tags: document.getElementById('skill-create-tags').value.split(',').map(item => item.trim()).filter(Boolean),
        preferred_model_class: document.getElementById('skill-create-class').value,
        allowed_tool_ids: document.getElementById('skill-create-tools').value.split(',').map(item => item.trim()).filter(Boolean),
        enabled: true,
      }
      try {
        await onSaveSkill({ id, ...draft, editing: Boolean(state.editingSkill) })
        skillForm.reset()
        document.getElementById('skill-create-id').readOnly = false
        state.editingSkill = null
        await refresh()
        setStatus('Skill saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  if (mcpForm) {
    mcpForm.onsubmit = async event => {
      event.preventDefault()
      if (!onSaveConnector) return
      const transport = document.getElementById('mcp-create-transport').value
      const draft = {
        id: document.getElementById('mcp-create-id').value.trim(),
        name: document.getElementById('mcp-create-name').value.trim(),
        transport,
        tags: document.getElementById('mcp-create-tags').value.split(',').map(item => item.trim()).filter(Boolean),
        enabled: true,
      }
      const endpoint = document.getElementById('mcp-create-endpoint').value.trim()
      const command = document.getElementById('mcp-create-command').value.trim()
      const secret = document.getElementById('mcp-create-secret').value.trim()
      if (transport === 'http' && endpoint) draft.endpoint = endpoint
      if (transport === 'stdio' && command) draft.command = command
      if (secret) draft.api_key_env = secret
      try {
        await onSaveConnector(draft)
        mcpForm.reset()
        await refresh()
        setStatus('MCP connector saved.')
      } catch (error) {
        setStatus(error.message, true)
      }
    }
  }
  root.hidden = false
  render()

  async function focusItem(tab, id) {
    const workspace = document.getElementById('workspace')
    if (workspace?.dataset.explorer === 'closed') {
      document.getElementById('toggle-explorer')?.click()
    }
    if (tabs.some(item => item.id === tab)) state.tab = tab
    if (search) search.value = ''
    await refresh()
    render()
    for (const item of list.querySelectorAll('.explorer-item')) item.classList.remove('is-focused')
    if (!id) return
    const match = [...list.querySelectorAll('.explorer-item')].find(item => item.dataset.tab === tab && item.dataset.id === String(id))
    if (!match) return
    match.classList.add('is-focused')
    match.scrollIntoView({ block: 'nearest' })
    match.focus()
  }

  return {
    refresh,
    catalog: () => state.catalog,
    focusItem,
    showTab(tab) {
      if (tabs.some(item => item.id === tab)) state.tab = tab
      render()
    },
    parseDrop(event) {
      const raw = event.dataTransfer?.getData('application/x-reddington-explorer')
      if (!raw) return null
      try {
        return JSON.parse(raw)
      } catch {
        return null
      }
    },
  }
}
