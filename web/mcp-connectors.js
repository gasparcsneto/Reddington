export function mcpConnectors(request) {
  const state = { connectors: [] }

  async function refresh(query = '') {
    const suffix = query ? `?q=${encodeURIComponent(query)}` : ''
    state.connectors = await request(`/api/mcp-connectors${suffix}`, undefined, 'GET')
    return state.connectors
  }

  async function create(draft) {
    const created = await request('/api/mcp-connectors', draft)
    await refresh()
    return created
  }

  async function update(id, draft) {
    const saved = await request(`/api/mcp-connectors/${id}`, draft, 'PUT')
    await refresh()
    return saved
  }

  async function check(id) {
    const result = await request(`/api/mcp-connectors/${id}/check`, {})
    await refresh()
    return result
  }

  async function remove(id) {
    await request(`/api/mcp-connectors/${id}`, undefined, 'DELETE')
    await refresh()
  }

  return {
    refresh,
    create,
    update,
    check,
    remove,
    connectors: () => state.connectors,
    connector: (id) => state.connectors.find(item => item.id === id),
  }
}
