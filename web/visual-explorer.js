const tabs = [
  { id: 'providers', label: 'AIs' },
  { id: 'agents', label: 'Agents' },
  { id: 'skills', label: 'Skills' },
  { id: 'workflows', label: 'Workflows' },
  { id: 'routines', label: 'Routines' },
  { id: 'memory', label: 'Memory' },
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

export function visualExplorer({ request, onAdd, onOpenWorkflow, onCreateAgent, onCreateRoutine, onCreateMemory, onRunRoutine, onPlanRoutine }) {
  const root = document.getElementById('visual-explorer')
  const search = document.getElementById('explorer-search')
  const tabList = document.getElementById('explorer-tabs')
  const list = document.getElementById('explorer-list')
  const status = document.getElementById('explorer-status')
  const createForm = document.getElementById('agent-create')
  const createPanel = document.getElementById('agent-create-panel')
  const routinePanel = document.getElementById('routine-create-panel')
  const routineForm = document.getElementById('routine-create')
  const memoryPanel = document.getElementById('memory-create-panel')
  const memoryForm = document.getElementById('memory-create')
  const state = { catalog: { providers: [], agents: [], skills: [], workflows: [], routines: [], memory: [] }, tab: 'providers' }

  function setStatus(text, error = false) {
    status.textContent = text
    status.dataset.error = String(error)
  }

  function itemButton(entry) {
    const button = document.createElement('button')
    button.type = 'button'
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
    button.onclick = () => {
      if (entry.tab === 'workflows') onOpenWorkflow(entry.id)
      else onAdd(entry)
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
          meta: agent.available ? `${agent.id} · ${agent.kind.replaceAll('_', ' ')}` : `${agent.id} · unavailable`,
          badges: [{ text: agent.kind.replaceAll('_', ' '), kind: 'agent' }],
          agent,
        }))
    }
    if (state.tab === 'skills') {
      return state.catalog.skills
        .filter(skill => matches(query, [skill.id, skill.title]))
        .map(skill => ({
          tab: 'skills',
          id: skill.id,
          kind: 'llm',
          title: skill.title,
          meta: `${skill.id} · revision ${skill.revision}`,
          badges: [{ text: 'skill', kind: 'skill' }],
          skill,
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
    return state.catalog.workflows
      .filter(workflow => matches(query, [workflow.id, workflow.name]))
      .map(workflow => ({
        tab: 'workflows',
        id: workflow.id,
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
        render()
      }
      tabList.append(button)
    }
    if (createPanel) createPanel.hidden = state.tab !== 'agents'
    if (createForm) createForm.hidden = false
    if (routinePanel) routinePanel.hidden = state.tab !== 'routines'
    if (memoryPanel) memoryPanel.hidden = state.tab !== 'memory'
    list.replaceChildren()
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
    try {
      state.catalog = await request('/api/navigator', undefined, 'GET')
      const routines = state.catalog.routines?.length ?? 0
      const memory = state.catalog.memory?.length ?? 0
      setStatus(`${state.catalog.providers.length} AIs · ${state.catalog.agents.length} agents · ${state.catalog.skills.length} skills · ${routines} routines · ${memory} memory`)
      render()
    } catch (error) {
      setStatus(error.message, true)
    }
  }

  search.addEventListener('input', render)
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
  root.hidden = false
  render()

  return {
    refresh,
    catalog: () => state.catalog,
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
