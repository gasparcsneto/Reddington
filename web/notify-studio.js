const byId = (id) => document.getElementById(id)

export function notifyStudio({ request, scoped, message }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      channel: 'in_app',
      title: 'Workflow alert',
      message: '{{input.prompt}}',
      severity: 'info',
      dry_run: true,
    }
  }

  function badges(node) {
    const binding = node.notify ?? defaultBinding()
    const channel = (binding.channel ?? 'in_app').replace('_', '-').toUpperCase()
    if (binding.channel === 'in_app' || !binding.channel) return ['IN-APP']
    return [`${channel} • ${binding.dry_run === false ? 'LIVE' : 'DRY'}`]
  }

  function syncCredentialFields() {
    const channel = byId('notify-channel')?.value ?? 'in_app'
    const webhook = byId('notify-webhook-fields')
    const telegram = byId('notify-telegram-fields')
    if (webhook) webhook.hidden = !['slack', 'discord', 'webhook'].includes(channel)
    if (telegram) telegram.hidden = channel !== 'telegram'
  }

  function fillInspector(node) {
    const section = byId('notify-fields')
    if (!section) return
    const active = node?.kind === 'notify'
    section.hidden = !active
    if (!active) return
    const binding = node.notify ?? defaultBinding()
    byId('notify-channel').value = binding.channel ?? 'in_app'
    byId('notify-severity').value = binding.severity ?? 'info'
    byId('notify-title').value = binding.title ?? 'Workflow alert'
    byId('notify-message').value = binding.message ?? '{{input.prompt}}'
    byId('notify-webhook-env').value = binding.webhook_url_env ?? ''
    byId('notify-bot-token-env').value = binding.bot_token_env ?? ''
    byId('notify-chat-id').value = binding.chat_id ?? ''
    byId('notify-dry-run').checked = binding.dry_run !== false
    if (byId('notify-credential-profile')) byId('notify-credential-profile').value = binding.credential_profile_id ?? ''
    syncCredentialFields()
  }

  function readInspector() {
    const next = {
      channel: byId('notify-channel')?.value ?? 'in_app',
      title: byId('notify-title')?.value.trim() || 'Workflow alert',
      message: byId('notify-message')?.value.trim() || '{{input.prompt}}',
      severity: byId('notify-severity')?.value ?? 'info',
      dry_run: Boolean(byId('notify-dry-run')?.checked),
    }
    const webhook = byId('notify-webhook-env')?.value.trim()
    const token = byId('notify-bot-token-env')?.value.trim()
    const chatId = byId('notify-chat-id')?.value.trim()
    if (webhook) next.webhook_url_env = webhook
    if (token) next.bot_token_env = token
    if (chatId) next.chat_id = chatId
    const credential = byId('notify-credential-profile')?.value.trim()
    if (credential) next.credential_profile_id = credential
    return next
  }

  function renderPreview(result) {
    const card = byId('notify-preview-card')
    const json = byId('notify-test-result')
    if (json) json.textContent = JSON.stringify(result, null, 2)
    if (!card) return
    const payload = result.payload ?? {}
    const title = payload.title || payload.text || payload.content || result.channel || 'Notify preview'
    const message = payload.message || payload.description || payload.embeds?.[0]?.description || payload.blocks?.[1]?.text?.text || ''
    card.hidden = false
    card.dataset.severity = payload.severity || byId('notify-severity')?.value || 'info'
    card.replaceChildren()
    const heading = document.createElement('strong')
    heading.textContent = `${(result.channel || 'notify').toUpperCase()} · ${result.status || 'preview'}`
    const body = document.createElement('p')
    body.textContent = `${title}${message ? ` — ${message}` : ''}`
    card.append(heading, body)
  }

  async function testPayload() {
    if (state.testing) return
    const binding = readInspector()
    state.testing = true
    const preview = byId('notify-test-result')
    if (preview) preview.textContent = 'Formatting payload…'
    try {
      const sample = byId('notify-sample-input')?.value.trim()
      let input = {
        prompt: 'Phase 26 notify preview',
        reply: 'Inbound alert triaged. Escalate if the request looks abusive.',
        text: 'Inbound alert for triage.',
      }
      if (sample) input = JSON.parse(sample)
      const result = await request(scoped('/api/nodes/notify/test'), { ...binding, input })
      renderPreview(result)
      if (result.ok) message('Notify payload preview ready.')
      else message(result.error || 'Notify preview failed.', true)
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
    testPayload,
    syncCredentialFields,
  }
}
