const root = '/api/agent-profiles'

const TOOL_PRESETS = [
  { id: 'none', name: 'No tools', tools: [] },
  { id: 'calculate', name: 'Calculator', tools: ['calculator'] },
  { id: 'checklist', name: 'Attempt checklist', tools: ['todo_list', 'todo_write'] },
]

// Presets only supply ids to the existing allow-list. An empty override and
// inheritance stay distinct even when the input shows an empty string.
export function agentToolSelection(select, input, { canInherit = false } = {}) {
  const choices = canInherit ? [{ id: 'inherit', name: 'Inherit from profile' }, ...TOOL_PRESETS] : TOOL_PRESETS
  select.replaceChildren(...choices.map(({ id, name }) => new Option(name, id)), new Option('Custom list', 'custom'))

  function read() {
    const tools = input.value.split(',').map(value => value.trim()).filter(Boolean)
    if (tools.some(id => !/^[A-Za-z0-9_-]{1,64}$/.test(id))) {
      throw new Error('Use tool IDs with 1–64 letters, digits, hyphens or underscores.')
    }
    return canInherit && select.value === 'inherit' && !tools.length ? undefined : tools
  }

  function fill(tools) {
    const values = tools ?? []
    const preset = TOOL_PRESETS.find(item => item.tools.length === values.length &&
      item.tools.every((id, index) => id === values[index]))
    select.value = canInherit && tools == null ? 'inherit' : preset?.id ?? 'custom'
    input.value = values.join(', ')
  }

  select.addEventListener('change', () => {
    const choice = choices.find(item => item.id === select.value)
    if (choice) input.value = (choice.tools ?? []).join(', ')
  })
  input.addEventListener('input', () => { select.value = 'custom' })

  return { fill, read }
}

export function agentProfiles(request) {
  const state = { profiles: [] }

  async function refresh() {
    state.profiles = await request(root, undefined, 'GET')
    return state.profiles
  }

  async function create(draft) {
    const created = await request(root, draft)
    await refresh()
    return created
  }

  async function update(id, draft) {
    const saved = await request(`${root}/${id}`, draft, 'PUT')
    await refresh()
    return saved
  }

  async function remove(id) {
    await request(`${root}/${id}`, undefined, 'DELETE')
    await refresh()
  }

  async function traces(runId) {
    return request(`/api/runs/${runId}/delegation-traces`, undefined, 'GET')
  }

  async function planNode(workflowId, nodeId, revision) {
    return request(`/api/workflows/${workflowId}/agent-nodes/${nodeId}/plan`, { revision })
  }

  return {
    refresh,
    create,
    update,
    remove,
    traces,
    planNode,
    profiles: () => state.profiles,
    profile: id => state.profiles.find(item => item.id === id) ?? null,
  }
}
