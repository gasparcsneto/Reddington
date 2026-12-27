const byId = (id) => document.getElementById(id)

export function credentialProfiles({ request, scoped, message }) {
  const state = { profiles: [], template: '' }

  function profiles() {
    return state.profiles
  }

  function statusLabel(profile) {
    const primary = profile.env_present ? 'SET' : 'MISSING ENV'
    if (profile.kind === 'basic_auth') {
      return profile.env_present && profile.secondary_env_present ? 'SET' : 'MISSING ENV'
    }
    return primary
  }

  async function refresh() {
    const listed = await request(scoped('/api/credentials'), undefined, 'GET')
    state.profiles = listed.profiles ?? []
    fillInspectorSelects()
    return state.profiles
  }

  async function createFromForm() {
    const payload = {
      name: byId('credential-name')?.value.trim(),
      kind: byId('credential-kind')?.value ?? 'bearer_token',
      env_var_name: byId('credential-env')?.value.trim(),
      header_name: byId('credential-header')?.value.trim() || undefined,
      prefix: byId('credential-prefix')?.value ?? undefined,
      secondary_env_var_name: byId('credential-secondary-env')?.value.trim() || undefined,
      base_url: byId('credential-base-url')?.value.trim() || undefined,
      notes: byId('credential-notes')?.value.trim() || undefined,
    }
    await request(scoped('/api/credentials'), payload)
    await refresh()
    redraw(false)
    message(`Saved credential profile ${payload.name}.`)
  }

  async function testProfile(id) {
    const report = await request(`/api/credentials/${id}/test`, {})
    const preview = JSON.stringify(report.header_preview ?? {})
    const blocked = report.base_url_status === 'ssrf_blocked'
    message(report.ready && !blocked ? `${report.message} · ${preview}` : report.message, !report.ready || blocked)
    return report
  }

  async function copyTemplate() {
    // `request` carries the session when sign-in is on, and fails on an error instead of copying it.
    const text = await request(scoped('/api/credentials/env-template'), undefined, 'GET', undefined, body => body)
    state.template = text
    try {
      await navigator.clipboard.writeText(text)
      message('Copied .env template.')
    } catch {
      message(text)
    }
    return text
  }

  async function removeProfile(id) {
    await request(`/api/credentials/${id}`, undefined, 'DELETE')
    await refresh()
    redraw(true)
  }

  // Draws the list again where it is shown. It used to keep showing a profile that had just
  // been deleted, and not the one just saved, until the tab was opened again.
  function redraw(keepForm) {
    const host = state.host
    const form = byId('credential-create-form')
    if (!host?.isConnected || !form || !host.contains(form)) return
    const typed = keepForm
      ? [...form.querySelectorAll('input, select')].map(field => [field.id, field.value])
      : []
    const open = keepForm && !form.hidden
    renderExplorer(host)
    for (const [id, value] of typed) {
      const field = byId(id)
      if (field) field.value = value
    }
    const drawn = byId('credential-create-form')
    if (drawn && open) drawn.hidden = false
  }

  function fillInspectorSelects() {
    for (const id of ['http-credential-profile', 'web-extract-credential-profile', 'notify-credential-profile']) {
      const select = byId(id)
      if (!select) continue
      const current = select.value
      select.replaceChildren()
      const empty = document.createElement('option')
      empty.value = ''
      empty.textContent = 'None'
      select.append(empty)
      for (const profile of state.profiles) {
        const option = document.createElement('option')
        option.value = profile.id
        option.textContent = `${profile.name} · ${statusLabel(profile)}`
        select.append(option)
      }
      if ([...select.options].some(option => option.value === current)) select.value = current
    }
  }

  function selectedProfileId(kind) {
    const id = kind === 'http'
      ? 'http-credential-profile'
      : kind === 'web_extract'
        ? 'web-extract-credential-profile'
        : 'notify-credential-profile'
    return byId(id)?.value || ''
  }

  function fillInspector(kind, profileId) {
    fillInspectorSelects()
    const id = kind === 'http'
      ? 'http-credential-profile'
      : kind === 'web_extract'
        ? 'web-extract-credential-profile'
        : 'notify-credential-profile'
    const select = byId(id)
    if (select) select.value = profileId ?? ''
    const badge = byId(`${id}-status`)
    if (!badge) return
    const profile = state.profiles.find(item => item.id === (profileId ?? ''))
    badge.textContent = profile ? statusLabel(profile) : ''
    badge.dataset.state = profile ? (statusLabel(profile) === 'SET' ? 'set' : 'missing') : ''
  }

  function renderExplorer(host) {
    state.host = host
    host.replaceChildren()
    const toolbar = document.createElement('div')
    toolbar.className = 'credential-toolbar'
    const create = document.createElement('button')
    create.type = 'button'
    create.id = 'credential-new'
    create.textContent = '+ New Credential'
    create.onclick = () => {
      const form = byId('credential-create-form')
      if (form) form.hidden = !form.hidden
    }
    const copy = document.createElement('button')
    copy.type = 'button'
    copy.id = 'credential-copy-env'
    copy.textContent = 'Copy .env Template'
    copy.onclick = () => copyTemplate().catch(error => message(error.message, true))
    toolbar.append(create, copy)
    host.append(toolbar)

    const form = document.createElement('form')
    form.id = 'credential-create-form'
    form.className = 'credential-create-form'
    form.hidden = true
    form.innerHTML = `
      <label>Name <input id="credential-name" maxlength="80" required></label>
      <label>Kind
        <select id="credential-kind">
          <option value="bearer_token">bearer_token</option>
          <option value="api_key_header">api_key_header</option>
          <option value="basic_auth">basic_auth</option>
          <option value="webhook_secret">webhook_secret</option>
          <option value="custom_headers">custom_headers</option>
        </select>
      </label>
      <label>Env var name <input id="credential-env" maxlength="64" placeholder="HTTP_API_TOKEN" autocomplete="off"></label>
      <label>Secondary env var <input id="credential-secondary-env" maxlength="64" placeholder="HTTP_API_PASSWORD" autocomplete="off"></label>
      <label>Header name <input id="credential-header" maxlength="64" placeholder="Authorization"></label>
      <label>Prefix <input id="credential-prefix" maxlength="32" placeholder="Bearer "></label>
      <label>Base URL <input id="credential-base-url" maxlength="512" placeholder="https://api.example.com"></label>
      <label>Notes <input id="credential-notes" maxlength="400"></label>
      <button type="submit">Save Credential</button>
    `
    form.onsubmit = event => {
      event.preventDefault()
      createFromForm().catch(error => message(error.message, true))
    }
    host.append(form)

    if (!state.profiles.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No credential profiles yet. Store env var names only.'
      host.append(empty)
      return
    }
    for (const profile of state.profiles) {
      const card = document.createElement('article')
      card.className = 'explorer-item credential-card'
      card.dataset.credential = profile.id
      const title = document.createElement('strong')
      title.textContent = profile.name
      const meta = document.createElement('span')
      meta.textContent = `${profile.kind} · ${profile.env_var_name} · used by ${profile.usage_count}`
      const badge = document.createElement('span')
      const ready = statusLabel(profile) === 'SET'
      badge.className = `credential-badge ${ready ? 'credential-badge-set' : 'credential-badge-missing'}`
      badge.textContent = ready ? 'SET' : 'MISSING ENV'
      const actions = document.createElement('div')
      actions.className = 'explorer-actions'
      const test = document.createElement('button')
      test.type = 'button'
      test.textContent = 'Check configuration'
      test.onclick = event => {
        event.stopPropagation()
        testProfile(profile.id).catch(error => message(error.message, true))
      }
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Delete'
      remove.onclick = event => {
        event.stopPropagation()
        removeProfile(profile.id).catch(error => message(error.message, true))
      }
      actions.append(test, remove)
      card.append(title, meta, badge, actions)
      host.append(card)
    }
  }

  return {
    refresh,
    profiles,
    renderExplorer,
    fillInspector,
    fillInspectorSelects,
    selectedProfileId,
    copyTemplate,
    testProfile,
  }
}
