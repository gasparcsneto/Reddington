export function skillRegistry(request) {
  const state = { skills: [] }

  async function refresh(query = '') {
    const suffix = query ? `?q=${encodeURIComponent(query)}` : ''
    state.skills = await request(`/api/studio-skills${suffix}`, undefined, 'GET')
    return state.skills
  }

  async function create(draft) {
    const created = await request('/api/studio-skills', draft)
    await refresh()
    return created
  }

  async function update(id, draft) {
    const saved = await request(`/api/studio-skills/${id}`, draft, 'PUT')
    await refresh()
    return saved
  }

  async function editContent(id, draft) {
    const saved = await request(`/api/studio-skills/${encodeURIComponent(id)}/content`, draft, 'PUT')
    await refresh()
    return saved
  }

  async function setEnabled(id, enabled) {
    const saved = await request(`/api/studio-skills/${id}/${enabled ? 'enable' : 'disable'}`, {})
    await refresh()
    return saved
  }

  async function remove(id) {
    await request(`/api/studio-skills/${id}`, undefined, 'DELETE')
    await refresh()
  }

  async function versions(id) {
    return (await request(`/api/studio-skills/${id}/versions`, undefined, 'GET')).versions
  }

  async function rollback(id, version) {
    const restored = await request(`/api/studio-skills/${id}/rollback`, { version })
    await refresh()
    return restored
  }

  return {
    versions,
    rollback,
    refresh,
    create,
    update,
    editContent,
    setEnabled,
    remove,
    skills: () => state.skills,
    skill: (id) => state.skills.find(item => item.id === id),
  }
}
