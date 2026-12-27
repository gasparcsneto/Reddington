const byId = (id) => document.getElementById(id)

const TTL_PRESETS = {
  '5m': 300,
  '1h': 3600,
  '24h': 86400,
  none: 0,
}

export function cacheStudio({ request, scoped, message }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      mode: 'get',
      namespace: 'default',
      key_template: '{{input.query}}',
      value_template: '{{input.reply}}',
      ttl_seconds: 3600,
    }
  }

  function ttlLabel(seconds) {
    const ttl = Number(seconds ?? 3600)
    if (ttl === 0) return 'TTL ∞'
    if (ttl % 86400 === 0) return `TTL ${ttl / 86400}d`
    if (ttl % 3600 === 0) return `TTL ${ttl / 3600}h`
    if (ttl % 60 === 0) return `TTL ${ttl / 60}m`
    return `TTL ${ttl}s`
  }

  function badges(node, runView) {
    const binding = node.cache ?? defaultBinding()
    const step = runView?.steps?.find(item => item.node_id === node.id)
    const status = step?.output?.status
    if (status === 'hit') return ['CACHE • HIT']
    if (status === 'miss') return ['CACHE • MISS']
    if (status === 'stored') return ['CACHE • SET']
    if (status === 'invalidated') return ['CACHE • INVALIDATE']
    if (binding.mode === 'set') return ['CACHE • SET', ttlLabel(binding.ttl_seconds)]
    if (binding.mode === 'invalidate') return ['CACHE • INVALIDATE']
    return [`CACHE • ${(binding.mode ?? 'get').toUpperCase()}`, ttlLabel(binding.ttl_seconds)]
  }

  function syncModeFields() {
    const mode = byId('cache-mode')?.value ?? 'get'
    const valueFields = byId('cache-value-fields')
    if (valueFields) valueFields.hidden = mode !== 'set'
  }

  function fillInspector(node) {
    const section = byId('cache-fields')
    if (!section) return
    const active = node?.kind === 'cache'
    section.hidden = !active
    if (!active) return
    const binding = node.cache ?? defaultBinding()
    byId('cache-mode').value = binding.mode ?? 'get'
    byId('cache-namespace').value = binding.namespace ?? 'default'
    byId('cache-key-template').value = binding.key_template ?? '{{input.query}}'
    byId('cache-value-template').value = binding.value_template ?? '{{input.reply}}'
    byId('cache-ttl-seconds').value = binding.ttl_seconds ?? 3600
    syncModeFields()
  }

  function readInspector() {
    return {
      mode: byId('cache-mode')?.value ?? 'get',
      namespace: byId('cache-namespace')?.value.trim() || 'default',
      key_template: byId('cache-key-template')?.value.trim() || '{{input.query}}',
      value_template: byId('cache-value-template')?.value.trim() || '{{input.reply}}',
      ttl_seconds: Number(byId('cache-ttl-seconds')?.value ?? 3600),
    }
  }

  function applyPreset(preset) {
    const seconds = TTL_PRESETS[preset]
    if (seconds === undefined) return
    byId('cache-ttl-seconds').value = seconds
  }

  function renderPreview(result) {
    const card = byId('cache-preview-card')
    const json = byId('cache-test-result')
    if (json) json.textContent = JSON.stringify(result, null, 2)
    if (!card) return
    const status = (result.status || 'preview').toUpperCase()
    card.hidden = false
    card.dataset.status = result.status || 'preview'
    card.replaceChildren()
    const heading = document.createElement('strong')
    heading.textContent = `CACHE PREVIEW · ${status}`
    const body = document.createElement('p')
    const key = result.cache_key || byId('cache-key-template')?.value || ''
    const hits = result.hit_count != null ? ` · hits ${result.hit_count}` : ''
    body.textContent = `${result.namespace || 'default'} · ${key}${hits}`
    card.append(heading, body)
  }

  async function testAction() {
    if (state.testing) return
    const binding = readInspector()
    state.testing = true
    const preview = byId('cache-test-result')
    if (preview) preview.textContent = 'Previewing cache action…'
    try {
      const sample = byId('cache-sample-input')?.value.trim()
      let input = { query: 'phase27-cache', reply: 'Cached smart pipeline reply.' }
      if (sample) input = JSON.parse(sample)
      const result = await request(scoped('/api/nodes/cache/test'), { ...binding, input, apply: false })
      renderPreview(result)
      const status = (result.status || '').toUpperCase()
      message(`Cache preview: ${status || 'ready'}. No changes saved.`)
      return result
    } finally {
      state.testing = false
    }
  }

  return {
    defaultBinding,
    badges,
    fillInspector,
    readInspector,
    testAction,
    syncModeFields,
    applyPreset,
  }
}
