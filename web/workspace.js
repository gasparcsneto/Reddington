export function workspaceStudio(request, scoped = path => path) {
  const state = { routines: [], memory: [], history: [] }

  async function refresh() {
    const [routines, memory] = await Promise.all([
      request(scoped('/api/routines'), undefined, 'GET'),
      request(scoped('/api/workspace-memory'), undefined, 'GET'),
    ])
    state.routines = routines
    state.memory = memory
    return state
  }

  async function createRoutine(draft) {
    const created = await request(scoped('/api/routines'), draft)
    await refresh()
    return created
  }

  async function createMemory(draft) {
    const created = await request(scoped('/api/workspace-memory'), draft)
    await refresh()
    return created
  }

  async function runRoutine(id, input = {}) {
    return request(`/api/routines/${id}/run`, { input })
  }

  async function planRoutine(id) {
    return request(`/api/routines/${id}/plan`, {})
  }

  async function history(id) {
    state.history = await request(`/api/routines/${id}/runs`, undefined, 'GET')
    return state.history
  }

  async function enable(id, enabled) {
    return request(`/api/routines/${id}/${enabled ? 'enable' : 'disable'}`, {})
  }

  return {
    refresh,
    createRoutine,
    createMemory,
    runRoutine,
    planRoutine,
    history,
    enable,
    routines: () => state.routines,
    memory: () => state.memory,
    routine: (id) => state.routines.find(item => item.id === id),
  }
}
