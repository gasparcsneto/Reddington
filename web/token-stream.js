// Token streaming client: reads the Phase 36 server-sent event endpoints,
// cancels them, and shows live llm tokens on canvas nodes.

export function tokenStreams({ apiFetch, request }) {
  // Calls onEvent(name, data) for every event until the stream ends.
  async function events(path, { payload, signal, onEvent }) {
    const headers = { Accept: 'text/event-stream' }
    const options = { method: payload === undefined ? 'GET' : 'POST', headers, signal }
    if (payload !== undefined) {
      headers['Content-Type'] = 'application/json'
      options.body = JSON.stringify(payload)
    }
    const response = await apiFetch(path, options)
    if (!response.ok) {
      let detail = null
      try { detail = await response.json() } catch { /* not JSON */ }
      const error = new Error(detail?.message ?? `Request failed (${response.status})`)
      error.status = response.status
      throw error
    }
    const reader = response.body.getReader()
    const decoder = new TextDecoder()
    let buffer = ''
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      buffer += decoder.decode(value, { stream: true })
      let boundary
      while ((boundary = buffer.indexOf('\n\n')) >= 0) {
        const frame = buffer.slice(0, boundary)
        buffer = buffer.slice(boundary + 2)
        let name = ''
        let data = ''
        for (const line of frame.split('\n')) {
          if (line.startsWith('event:')) name = line.slice(6).trim()
          else if (line.startsWith('data:')) data += line.slice(5).trim()
        }
        if (name && data) onEvent(name, JSON.parse(data))
      }
    }
  }

  function cancel(streamId) {
    return request(`/api/streams/${encodeURIComponent(streamId)}/cancel`, {})
  }

  // One cancellable stream: stop() asks the server to cancel, then drops the connection.
  function session() {
    const controller = new AbortController()
    let streamId = null
    let stopped = false
    return {
      signal: controller.signal,
      started(id) {
        streamId = id
        if (stopped) cancel(id).catch(() => {})
      },
      get stopped() { return stopped },
      stop() {
        stopped = true
        if (streamId) cancel(streamId).catch(() => controller.abort())
        else controller.abort()
      },
    }
  }

  // Live model tokens of one run, drawn as a small preview inside each canvas node that calls a model.
  let watching = null
  function clearPreviews() {
    document.querySelectorAll('.node-live-tokens').forEach(item => item.remove())
  }
  function preview(nodeId, text, incomplete = false) {
    const node = document.querySelector(`.graph-node[data-node="${CSS.escape(nodeId)}"]`)
    if (!node) return
    let bubble = node.querySelector('.node-live-tokens')
    if (!bubble) {
      bubble = document.createElement('span')
      bubble.className = 'node-live-tokens'
      bubble.setAttribute('aria-live', 'off')
      node.append(bubble)
    }
    bubble.textContent = text.length > 140 ? `…${text.slice(-140)}` : text
    // The server dropped part of the live text under load; the node's stored output is unaffected.
    bubble.title = incomplete ? 'Live preview is incomplete. The stored output is complete.' : ''
    bubble.dataset.incomplete = String(incomplete)
  }
  function stopRun() {
    watching?.controller.abort()
    watching = null
    clearPreviews()
  }
  function watchRun(runId) {
    stopRun()
    const current = { controller: new AbortController(), text: new Map(), gaps: new Set() }
    watching = current
    events(`/api/runs/${runId}/tokens/stream`, {
      signal: current.controller.signal,
      onEvent(name, data) {
        if (watching !== current) return
        if (name === 'snapshot') current.text.set(data.node_id, data.text)
        if (name === 'token') current.text.set(data.node_id, (current.text.get(data.node_id) ?? '') + data.delta)
        // A new attempt of the node (a retry): text shown for the earlier attempt is void.
        if (name === 'node_begin') {
          current.text.delete(data.node_id)
          current.gaps.delete(data.node_id)
          document.querySelector(`.graph-node[data-node="${CSS.escape(data.node_id)}"] .node-live-tokens`)?.remove()
        }
        if (name === 'gap') {
          const nodes = data.node_id ? [data.node_id] : [...current.text.keys()]
          nodes.forEach(id => {
            current.gaps.add(id)
            if (current.text.has(id)) preview(id, current.text.get(id), true)
          })
        }
        if (name === 'snapshot' || name === 'token') preview(data.node_id, current.text.get(data.node_id), current.gaps.has(data.node_id))
        if (name === 'node_done') {
          document.querySelector(`.graph-node[data-node="${CSS.escape(data.node_id)}"] .node-live-tokens`)?.remove()
        }
        if (name === 'end') clearPreviews()
      },
    }).catch(() => {}).finally(() => {
      if (watching === current) stopRun()
    })
  }

  return { events, cancel, session, watchRun, stopRun }
}
