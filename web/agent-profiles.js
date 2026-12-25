const root = '/api/agent-profiles'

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
