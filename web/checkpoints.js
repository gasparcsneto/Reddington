export function checkpointStudio(request, scoped = path => path) {
  const state = { checkpoints: [] }

  async function refresh() {
    state.checkpoints = await request(scoped('/api/checkpoints'), undefined, 'GET')
    return state.checkpoints
  }

  async function create(draft) {
    const created = await request(scoped('/api/checkpoints'), draft)
    await refresh()
    return created
  }

  async function fromRun(runId, label) {
    const created = await request('/api/checkpoints/from-run', { run_id: runId, label })
    await refresh()
    return created
  }

  async function fromChat(draft) {
    const created = await request('/api/checkpoints/from-chat', draft)
    await refresh()
    return created
  }

  async function teleport(id, target) {
    const result = await request(`/api/checkpoints/${id}/teleport`, target)
    await refresh()
    return result
  }

  async function resume(id) {
    return request(scoped(`/api/checkpoints/${id}/resume`), {})
  }

  async function exportBundle(id) {
    return request(`/api/checkpoints/${id}/export`, undefined, 'GET')
  }

  async function importBundle(bundle) {
    const created = await request('/api/checkpoints/import', bundle)
    await refresh()
    return created
  }

  async function remove(id) {
    await request(`/api/checkpoints/${id}`, undefined, 'DELETE')
    await refresh()
  }

  return {
    refresh,
    create,
    fromRun,
    fromChat,
    teleport,
    resume,
    exportBundle,
    importBundle,
    remove,
    checkpoints: () => state.checkpoints,
    checkpoint: (id) => state.checkpoints.find(item => item.id === id),
  }
}
