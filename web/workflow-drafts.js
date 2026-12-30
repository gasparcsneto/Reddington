const DELAY_MS = 600

export function workflowDrafts({ request, read, section, list, status, currentWorkspace, restore }) {
  const drafts = new Map()
  const writes = new Map()
  const owned = new Map()
  const keyFor = ({ workspace, id }) => JSON.stringify([workspace, id])
  const pathFor = ({ workspace, id }) => '/api/workflow-drafts'
    + (id ? '/' + encodeURIComponent(id) : '') + '?workspace_id=' + encodeURIComponent(workspace)

  function render() {
    const workspace = currentWorkspace()
    list.replaceChildren()
    for (const { scope, summary } of drafts.values()) {
      if (scope.workspace !== workspace) continue
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = summary.name
      button.onclick = async () => {
        try {
          const draft = await read(pathFor(scope))
          if (currentWorkspace() !== scope.workspace) return
          if (await restore(draft)) {
            const key = keyFor(scope)
            drafts.set(key, { scope, summary: draft })
            owned.set(key, draft.generation)
          }
        } catch (error) {
          notice(error.message)
        }
      }
      const discard = document.createElement('button')
      discard.type = 'button'
      discard.textContent = 'Discard draft'
      discard.setAttribute('aria-label', `Discard draft ${summary.name}`)
      discard.onclick = async () => {
        if (currentWorkspace() !== scope.workspace || !window.confirm(`Discard the draft for "${summary.name}"?`)) return
        discard.disabled = true
        try {
          await remove(scope, summary.generation)
          notice('')
        } catch (error) {
          notice(error.message)
        } finally {
          discard.disabled = false
        }
      }
      const row = document.createElement('div')
      row.append(button, discard)
      list.append(row)
    }
    section.hidden = !list.children.length && !status.textContent
  }

  function notice(text) {
    status.textContent = text
    section.hidden = !text && !list.children.length
  }

  async function refresh() {
    const workspace = currentWorkspace()
    const rows = await request(pathFor({ workspace }), undefined, 'GET')
    if (workspace !== currentWorkspace()) return
    for (const summary of rows) {
      const scope = { workspace, id: summary.workflow_id }
      const key = keyFor(scope)
      if (!owned.has(key)) drafts.set(key, { scope, summary })
    }
    render()
  }

  function schedule(scope, revision, document, signature) {
    const key = keyFor(scope)
    let write = writes.get(key)
    if (!write) {
      write = { pending: null, request: null, timer: null, lastSignature: null }
      writes.set(key, write)
    }
    if (signature === write.lastSignature && !write.request) return
    write.pending = { revision, document, signature }
    clearTimeout(write.timer)
    write.timer = setTimeout(() => flush(key, scope, write), DELAY_MS)
  }

  async function flush(key, scope, write) {
    if (write.request || !write.pending) return
    const next = write.pending
    write.pending = null
    if (next.signature === write.lastSignature) return
    write.request = request(pathFor(scope), {
      document: next.document,
      base_revision: next.revision,
      expected_generation: owned.get(key) ?? null,
    }, 'PUT')
    try {
      const summary = await write.request
      write.lastSignature = next.signature
      drafts.set(key, { scope, summary })
      owned.set(key, summary.generation)
      render()
      if (scope.workspace === currentWorkspace()) notice('')
    } catch (error) {
      if (scope.workspace === currentWorkspace()) notice(error.message)
    } finally {
      write.request = null
      if (write.pending) flush(key, scope, write)
    }
  }

  async function saved(scope, clean) {
    const key = keyFor(scope)
    const write = writes.get(key)
    if (!clean) return
    if (write) {
      clearTimeout(write.timer)
      write.pending = null
      await write.request?.catch(() => {})
      writes.delete(key)
    }
    const marker = drafts.get(key)
    if (marker && owned.get(key) === marker.summary.generation) {
      await remove(scope, marker.summary.generation)
    }
  }

  async function remove(scope, generation) {
    const key = keyFor(scope)
    const write = writes.get(key)
    if (write) {
      clearTimeout(write.timer)
      write.pending = null
      await write.request?.catch(() => {})
    }
    await request(pathFor(scope), { expected_generation: generation }, 'DELETE')
    drafts.delete(key)
    writes.delete(key)
    owned.delete(key)
    render()
  }

  return { refresh, schedule, saved }
}
