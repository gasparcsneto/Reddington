export function sideChatStudio(request, scoped = path => path) {
  const state = { threads: [], thread: null, messages: [], open: false }

  async function refresh(workflowId) {
    const threads = await request(scoped('/api/side-chat/threads'), undefined, 'GET')
    state.threads = workflowId
      ? threads.filter(thread => !thread.workflow_id || thread.workflow_id === workflowId)
      : threads
    if (state.thread && !state.threads.some(thread => thread.id === state.thread.id)) {
      state.thread = null
      state.messages = []
    }
    return state.threads
  }

  async function openThread(id) {
    state.thread = await request(`/api/side-chat/threads/${id}`, undefined, 'GET')
    state.messages = await request(`/api/side-chat/threads/${id}/messages`, undefined, 'GET')
    return state.thread
  }

  async function create(draft) {
    const created = await request(scoped('/api/side-chat/threads'), draft)
    await refresh(draft.workflow_id)
    await openThread(created.id)
    return created
  }

  async function send(content) {
    if (!state.thread) throw new Error('Open a side chat thread first.')
    const turn = await request(`/api/side-chat/threads/${state.thread.id}/messages`, { content, role: 'user' })
    await openThread(state.thread.id)
    return turn
  }

  async function promote(target, extra = {}) {
    if (!state.thread) throw new Error('Open a side chat thread first.')
    return request(`/api/side-chat/threads/${state.thread.id}/promote`, { target, ...extra })
  }

  return {
    refresh,
    openThread,
    create,
    send,
    promote,
    threads: () => state.threads,
    thread: () => state.thread,
    messages: () => state.messages,
  }
}
