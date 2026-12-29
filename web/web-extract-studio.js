const byId = (id) => document.getElementById(id)
const MODES = { markdown: 'MD', text: 'TEXT', links: 'LINKS', metadata: 'META', feed: 'FEED' }

export function webExtractStudio({ request, scoped, message }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      url: '{{input.url}}',
      html_input: '',
      mode: 'markdown',
      selector: '',
      max_chars: 12000,
      timeout_s: 12,
      auto_ingest_knowledge: false,
      knowledge_collection: 'web-research',
    }
  }

  function badges(node) {
    const binding = node.web_extract ?? defaultBinding()
    const items = [`WEB • ${MODES[binding.mode ?? 'markdown'] ?? 'META'}`]
    if (binding.auto_ingest_knowledge) items.push('WEB • +KB')
    return items
  }

  function syncHtmlFields() {
    const enabled = Boolean(byId('web-extract-html-toggle')?.checked)
    const fields = byId('web-extract-html-fields')
    if (fields) fields.hidden = !enabled
  }

  function fillInspector(node) {
    const section = byId('web-extract-fields')
    if (!section) return
    const active = node?.kind === 'web_extract'
    section.hidden = !active
    if (!active) return
    const binding = node.web_extract ?? defaultBinding()
    byId('web-extract-url').value = binding.url ?? ''
    byId('web-extract-html-toggle').checked = Boolean(binding.html_input)
    byId('web-extract-html').value = binding.html_input ?? ''
    byId('web-extract-mode').value = binding.mode ?? 'markdown'
    byId('web-extract-selector').value = binding.selector ?? ''
    byId('web-extract-selector').disabled = binding.mode === 'feed'
    byId('web-extract-max-chars').value = binding.max_chars ?? 12000
    byId('web-extract-timeout').value = binding.timeout_s ?? 12
    byId('web-extract-auto-ingest').checked = Boolean(binding.auto_ingest_knowledge)
    byId('web-extract-collection').value = binding.knowledge_collection ?? 'web-research'
    if (byId('web-extract-credential-profile')) byId('web-extract-credential-profile').value = binding.credential_profile_id ?? ''
    syncHtmlFields()
  }

  function readInspector() {
    const htmlEnabled = Boolean(byId('web-extract-html-toggle')?.checked)
    const html = byId('web-extract-html')?.value ?? ''
    const selector = byId('web-extract-selector')?.value.trim() ?? ''
    const mode = byId('web-extract-mode')?.value ?? 'markdown'
    return {
      url: byId('web-extract-url')?.value.trim() ?? '',
      html_input: htmlEnabled && html.trim() ? html : undefined,
      mode,
      selector: mode === 'feed' ? undefined : selector || undefined,
      max_chars: Number(byId('web-extract-max-chars')?.value ?? 12000),
      timeout_s: Number(byId('web-extract-timeout')?.value ?? 12),
      auto_ingest_knowledge: Boolean(byId('web-extract-auto-ingest')?.checked),
      knowledge_collection: byId('web-extract-collection')?.value.trim() || 'web-research',
      credential_profile_id: byId('web-extract-credential-profile')?.value.trim() || undefined,
    }
  }

  function renderPreview(result) {
    const card = byId('web-extract-preview-card')
    const json = byId('web-extract-test-result')
    if (json) json.textContent = JSON.stringify(result, null, 2)
    if (!card) return
    card.hidden = false
    card.replaceChildren()
    const heading = document.createElement('strong')
    heading.textContent = result.ok ? (result.title || 'Untitled page') : 'Extract failed'
    const meta = document.createElement('p')
    const entries = result.output?.feed_entries
    meta.textContent = result.ok
      ? Array.isArray(entries) ? `${entries.length} feed entries` : `${result.link_count ?? 0} links · ${result.char_count ?? 0} chars`
      : (result.error || 'Extraction failed')
    const snippet = document.createElement('pre')
    snippet.textContent = result.markdown_preview || result.markdown || ''
    card.append(heading, meta, snippet)
  }

  async function testExtract() {
    if (state.testing) return
    const binding = readInspector()
    state.testing = true
    const preview = byId('web-extract-test-result')
    if (preview) preview.textContent = 'Extracting…'
    try {
      const result = await request(scoped('/api/nodes/web_extract/test'), binding)
      renderPreview(result)
      if (result.ok) message('Web extract preview ready.')
      else message(result.error || 'Web extract failed.', true)
      return result
    } finally {
      state.testing = false
    }
  }

  return { defaultBinding, badges, fillInspector, readInspector, testExtract, syncHtmlFields }
}
