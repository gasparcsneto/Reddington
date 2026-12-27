const byId = (id) => document.getElementById(id)

export function mediaStudio({ request, scoped, message, files }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      mode: 'extract_text',
      max_chars: 12000,
      auto_ingest: false,
    }
  }

  function badges(node, runView) {
    const binding = node.media ?? defaultBinding()
    const step = runView?.steps?.find(item => item.node_id === node.id)
    const output = step?.output
    const file = (files?.list?.() ?? []).find(item => item.id === (output?.file_id || binding.file_id))
    const kind = output?.kind || file?.kind
    const meta = output?.meta || file?.extracted_meta || {}
    if (kind === 'data' || meta.format === 'csv' || meta.format === 'json') {
      const rows = meta.row_count ?? output?.records?.length ?? 0
      return [`CSV • ${rows} rows`]
    }
    if (kind === 'image') {
      return [meta.vision_ready === true ? 'IMG • Header checked' : 'IMG • Unverified']
    }
    if (binding.mode === 'vision_payload') {
      return ['Vision • Needs image']
    }
    if (file || output?.filename) {
      const size = Number(file?.size_bytes ?? meta.chars ?? output?.text?.length ?? 0)
      const label = size >= 1024 ? `${(size / 1024).toFixed(1)} KB` : `${size} B`
      return [`DOC • ${label}`]
    }
    if (binding.file_id) return [`FILE • ${binding.file_id}`]
    return ['NO FILE']
  }

  async function refreshPicker(selectedId) {
    const select = byId('media-file-id')
    if (!select) return
    const items = files?.refresh ? await files.refresh() : await request(scoped('/api/files'), undefined, 'GET')
    select.replaceChildren()
    select.add(new Option('Select a workspace file', ''))
    for (const item of items) {
      select.add(new Option(`${item.filename} · ${item.kind}`, item.id))
    }
    if (selectedId) select.value = selectedId
  }

  function fillInspector(node) {
    const section = byId('media-fields')
    if (!section) return
    const active = node?.kind === 'media'
    section.hidden = !active
    if (!active) return
    const binding = node.media ?? defaultBinding()
    byId('media-mode').value = binding.mode ?? 'extract_text'
    byId('media-max-chars').value = binding.max_chars ?? 12000
    byId('media-collection').value = binding.knowledge_collection ?? ''
    byId('media-auto-ingest').checked = Boolean(binding.auto_ingest)
    refreshPicker(binding.file_id).catch(() => {})
  }

  function readInspector() {
    const next = {
      mode: byId('media-mode')?.value ?? 'extract_text',
      max_chars: Number(byId('media-max-chars')?.value || 12000),
      auto_ingest: Boolean(byId('media-auto-ingest')?.checked),
    }
    const fileId = byId('media-file-id')?.value.trim()
    const collection = byId('media-collection')?.value.trim()
    if (fileId) next.file_id = fileId
    if (collection) next.knowledge_collection = collection
    return next
  }

  async function uploadSelected(file) {
    if (!file) return
    const uploaded = await files.upload(file)
    await refreshPicker(uploaded.id || uploaded.file?.id)
    byId('media-file-id').value = uploaded.id || uploaded.file?.id
    message(`Uploaded ${uploaded.filename || uploaded.file?.filename}.`)
    return uploaded
  }

  async function testExtract() {
    if (state.testing) return
    const binding = readInspector()
    state.testing = true
    const preview = byId('media-test-result')
    const thumb = byId('media-test-thumb')
    preview.textContent = 'Extracting…'
    if (thumb) {
      thumb.hidden = true
      thumb.removeAttribute('src')
    }
    try {
      const result = await request(scoped('/api/nodes/media/test'), {
        ...binding,
        file_id: binding.file_id,
      })
      preview.textContent = JSON.stringify(result.output ?? result, null, 2)
      if (result.ok && binding.file_id && (result.output?.kind === 'image' || binding.mode === 'vision_payload')) {
        const detail = await request(scoped(`/api/files/${encodeURIComponent(binding.file_id)}?include_data_uri=1`), undefined, 'GET')
        if (thumb && detail.base64_data_uri) {
          thumb.src = detail.base64_data_uri
          thumb.hidden = false
        }
      }
      if (result.ok) message('Media extraction preview ready.')
      else message(result.error || 'Media extraction failed.', true)
      return result
    } finally {
      state.testing = false
    }
  }

  function bindDropzone() {
    const zone = byId('media-dropzone')
    const input = byId('media-file-input')
    if (!zone || zone.dataset.bound) return
    zone.dataset.bound = 'true'
    zone.addEventListener('dragover', event => {
      event.preventDefault()
      zone.dataset.drop = 'true'
    })
    zone.addEventListener('dragleave', () => {
      zone.dataset.drop = 'false'
    })
    zone.addEventListener('drop', async event => {
      event.preventDefault()
      zone.dataset.drop = 'false'
      const file = event.dataTransfer?.files?.[0]
      if (file) await uploadSelected(file)
    })
    input?.addEventListener('change', async () => {
      const file = input.files?.[0]
      if (file) await uploadSelected(file)
      input.value = ''
    })
  }

  return { defaultBinding, badges, fillInspector, readInspector, testExtract, bindDropzone, refreshPicker }
}
