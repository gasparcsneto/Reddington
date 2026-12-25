function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function parseTags(value) {
  return String(value ?? '')
    .split(',')
    .map(item => item.trim())
    .filter(Boolean)
}

export function knowledgeBase({ request, scoped = path => path, message }) {
  const panel = document.getElementById('knowledge-panel')
  const list = document.getElementById('knowledge-list')
  const results = document.getElementById('knowledge-search-results')
  const status = document.getElementById('knowledge-status')
  const form = document.getElementById('knowledge-create')
  const searchForm = document.getElementById('knowledge-search')
  const citationInspector = document.getElementById('knowledge-citations-inspector')
  const citationChat = document.getElementById('knowledge-citations-chat')
  const state = { documents: [], hits: [], query: '' }

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function renderCollection(host, items, emptyText, renderItem) {
    if (!host) return
    host.replaceChildren()
    if (!items.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = emptyText
      host.append(empty)
      return
    }
    for (const item of items) host.append(renderItem(item))
  }

  function documentCard(item) {
    const card = document.createElement('article')
    card.className = 'explorer-item'
    card.dataset.kind = 'knowledge'
    card.dataset.id = item.id
    const title = document.createElement('strong')
    title.textContent = item.title
    const meta = document.createElement('span')
    meta.textContent = `${item.source_type} · ${item.chunk_count} chunks`
    card.append(title, meta)
    for (const tag of item.tags ?? []) card.append(badge(tag, 'skill'))
    const actions = document.createElement('span')
    actions.className = 'explorer-actions'
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = 'Delete'
    remove.onclick = async event => {
      event.stopPropagation()
      try {
        await request(scoped(`/api/knowledge/documents/${encodeURIComponent(item.id)}`), undefined, 'DELETE')
        await refresh()
        message?.(`Deleted ${item.title}.`)
      } catch (error) {
        setStatus(error.message, true)
      }
    }
    actions.append(remove)
    card.append(actions)
    return card
  }

  function citationCard(hit) {
    const card = document.createElement('article')
    card.className = 'knowledge-citation'
    card.dataset.kind = 'knowledge'
    const title = document.createElement('strong')
    title.textContent = hit.document_title ?? hit.document_id
    const meta = document.createElement('div')
    meta.className = 'compare-card-meta'
    const score = document.createElement('span')
    score.className = 'compare-pill'
    score.textContent = `score ${Number(hit.score ?? 0).toFixed(4)}`
    meta.append(score)
    for (const tag of hit.tags ?? []) meta.append(badge(tag, 'skill'))
    const snippet = document.createElement('p')
    snippet.textContent = hit.snippet ?? ''
    card.append(title, meta, snippet)
    return card
  }

  function renderCitations(target, chunks) {
    const host = typeof target === 'string' ? document.getElementById(target) : target
    if (!host) return
    host.replaceChildren()
    host.hidden = !chunks?.length
    for (const hit of chunks ?? []) host.append(citationCard(hit))
  }

  function renderHits() {
    renderCollection(results, state.hits, 'No matching knowledge chunks.', citationCard)
  }

  function renderDocuments() {
    renderCollection(list, state.documents, 'No knowledge documents in this workspace.', documentCard)
  }

  async function refresh() {
    state.documents = await request(scoped('/api/knowledge/documents'), undefined, 'GET')
    renderDocuments()
    renderHits()
    setStatus(`${state.documents.length} documents`)
    return state.documents
  }

  async function ingest(payload) {
    const created = await request(scoped('/api/knowledge/documents'), payload, 'POST')
    await refresh()
    return created
  }

  async function search(query, options = {}) {
    const payload = {
      query,
      top_k: options.top_k ?? 5,
      ...(options.tag ? { tag: options.tag } : {}),
    }
    const response = await request(scoped('/api/knowledge/search'), payload, 'POST')
    state.query = query
    state.hits = response.chunks ?? []
    renderHits()
    setStatus(`${response.count ?? 0} ranked chunks`)
    return response
  }

  function open() {
    if (panel) panel.hidden = false
    refresh().catch(error => setStatus(error.message, true))
  }

  function close() {
    if (panel) panel.hidden = true
  }

  function renderExplorer(host) {
    if (!host) return
    host.replaceChildren()
    const heading = document.createElement('p')
    heading.className = 'explorer-empty'
    heading.textContent = 'Workspace knowledge base with local chunk search. Secrets are redacted on ingest.'
    host.append(heading)
    const create = document.createElement('form')
    create.className = 'agent-create'
    create.innerHTML = `
      <label>Title <input id="explorer-knowledge-title" maxlength="160" required></label>
      <label>Tags <input id="explorer-knowledge-tags" maxlength="128" placeholder="studio, rag"></label>
      <label>Content <textarea id="explorer-knowledge-content" rows="5" maxlength="48000" required></textarea></label>
      <label>Upload .md / .txt <input id="explorer-knowledge-file" type="file" accept=".md,.txt,text/markdown,text/plain"></label>
      <button class="primary" type="submit">Ingest document</button>
    `
    const fileInput = create.querySelector('#explorer-knowledge-file')
    fileInput?.addEventListener('change', async () => {
      const file = fileInput.files?.[0]
      if (!file) return
      const text = await file.text()
      create.querySelector('#explorer-knowledge-content').value = text
      if (!create.querySelector('#explorer-knowledge-title').value) {
        create.querySelector('#explorer-knowledge-title').value = file.name.replace(/\.(md|txt)$/i, '')
      }
    })
    create.addEventListener('submit', async event => {
      event.preventDefault()
      try {
        await ingest({
          title: create.querySelector('#explorer-knowledge-title').value.trim(),
          content: create.querySelector('#explorer-knowledge-content').value,
          tags: parseTags(create.querySelector('#explorer-knowledge-tags').value),
          source_type: fileInput?.files?.[0] ? 'upload' : 'paste',
        })
        create.reset()
        renderExplorer(host)
        message?.('Ingested knowledge document.')
      } catch (error) {
        setStatus(error.message, true)
      }
    })
    host.append(create)
    const searchBox = document.createElement('form')
    searchBox.className = 'agent-create'
    searchBox.innerHTML = `
      <label>Live search <input id="explorer-knowledge-query" maxlength="512" placeholder="Search workspace knowledge"></label>
      <label>Tag filter <input id="explorer-knowledge-tag" maxlength="32" placeholder="optional tag"></label>
      <button type="submit">Search</button>
    `
    const hitsHost = document.createElement('div')
    hitsHost.id = 'explorer-knowledge-hits'
    searchBox.addEventListener('submit', async event => {
      event.preventDefault()
      try {
        const response = await search(searchBox.querySelector('#explorer-knowledge-query').value.trim(), {
          tag: searchBox.querySelector('#explorer-knowledge-tag').value.trim() || undefined,
        })
        hitsHost.replaceChildren()
        if (!response.chunks?.length) {
          const empty = document.createElement('p')
          empty.className = 'explorer-empty'
          empty.textContent = 'No matching knowledge chunks.'
          hitsHost.append(empty)
        } else {
          for (const hit of response.chunks) hitsHost.append(citationCard(hit))
        }
      } catch (error) {
        setStatus(error.message, true)
      }
    })
    host.append(searchBox, hitsHost)
    const docsTitle = document.createElement('h3')
    docsTitle.textContent = 'Documents'
    host.append(docsTitle)
    const docsHost = document.createElement('div')
    host.append(docsHost)
    renderCollection(docsHost, state.documents, 'No knowledge documents in this workspace.', documentCard)
    const openButton = document.createElement('button')
    openButton.type = 'button'
    openButton.textContent = 'Open Knowledge Base'
    openButton.onclick = () => open()
    host.append(openButton)
    refresh().then(() => {
      renderCollection(docsHost, state.documents, 'No knowledge documents in this workspace.', documentCard)
    }).catch(error => setStatus(error.message, true))
  }

  function renderRun(run) {
    const step = run?.steps?.find(item => item.output?.kind === 'knowledge' || item.output?.chunks)
    const chunks = step?.output?.chunks ?? []
    renderCitations(citationInspector, chunks)
    renderCitations(citationChat, chunks)
  }

  function fillInspector(node) {
    const fields = document.getElementById('knowledge-fields')
    if (!fields) return
    fields.hidden = node?.kind !== 'knowledge'
    if (node?.kind !== 'knowledge') return
    const binding = node.knowledge ?? { operation: 'search' }
    document.getElementById('knowledge-operation').value = binding.operation ?? 'search'
    document.getElementById('knowledge-query').value = binding.query ?? '{{input.prompt}}'
    document.getElementById('knowledge-top-k').value = binding.top_k ?? 5
    document.getElementById('knowledge-tag').value = binding.tag ?? ''
    document.getElementById('knowledge-ingest-title').value = binding.title ?? ''
    document.getElementById('knowledge-content-template').value = binding.content_template ?? '{{input.summary}}'
    document.getElementById('knowledge-tags').value = (binding.tags ?? []).join(', ')
    syncOperationFields()
  }

  function syncOperationFields() {
    const operation = document.getElementById('knowledge-operation')?.value ?? 'search'
    const searchFields = document.getElementById('knowledge-search-fields')
    const ingestFields = document.getElementById('knowledge-ingest-fields')
    if (searchFields) searchFields.hidden = operation !== 'search'
    if (ingestFields) ingestFields.hidden = operation !== 'ingest'
  }

  function readInspector() {
    const operation = document.getElementById('knowledge-operation').value
    if (operation === 'ingest') {
      return {
        operation,
        title: document.getElementById('knowledge-ingest-title').value.trim(),
        content_template: document.getElementById('knowledge-content-template').value,
        tags: parseTags(document.getElementById('knowledge-tags').value),
        top_k: 5,
      }
    }
    const binding = {
      operation: 'search',
      query: document.getElementById('knowledge-query').value.trim() || '{{input.prompt}}',
      top_k: Number(document.getElementById('knowledge-top-k').value || 5),
    }
    const tag = document.getElementById('knowledge-tag').value.trim()
    if (tag) binding.tag = tag
    return binding
  }

  form?.addEventListener('submit', async event => {
    event.preventDefault()
    try {
      await ingest({
        title: document.getElementById('knowledge-create-title').value.trim(),
        content: document.getElementById('knowledge-create-content').value,
        tags: parseTags(document.getElementById('knowledge-create-tags').value),
        source_type: 'paste',
      })
      form.reset()
      message?.('Ingested knowledge document.')
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  document.getElementById('knowledge-create-file')?.addEventListener('change', async event => {
    const file = event.target.files?.[0]
    if (!file) return
    document.getElementById('knowledge-create-content').value = await file.text()
    if (!document.getElementById('knowledge-create-title').value) {
      document.getElementById('knowledge-create-title').value = file.name.replace(/\.(md|txt)$/i, '')
    }
  })
  searchForm?.addEventListener('submit', async event => {
    event.preventDefault()
    try {
      await search(document.getElementById('knowledge-search-query').value.trim(), {
        tag: document.getElementById('knowledge-search-tag').value.trim() || undefined,
        top_k: Number(document.getElementById('knowledge-search-top-k').value || 5),
      })
    } catch (error) {
      setStatus(error.message, true)
    }
  })
  document.getElementById('knowledge-refresh')?.addEventListener('click', () => refresh())
  document.getElementById('knowledge-close')?.addEventListener('click', () => close())
  document.getElementById('knowledge-open')?.addEventListener('click', () => open())
  document.getElementById('chat-open-knowledge')?.addEventListener('click', () => open())
  document.getElementById('knowledge-operation')?.addEventListener('change', syncOperationFields)

  return { open, close, refresh, renderExplorer, renderRun, fillInspector, readInspector, documents: () => state.documents }
}
