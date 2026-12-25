// Integrations hub: MCP presets, imported API operations, credential templates,
// OAuth2 connections, plugins and the n8n converter. Every action it lists is an
// ordinary node config, so adding one drops a normal node on the canvas.

function element(tag, props = {}, children = []) {
  const node = document.createElement(tag)
  for (const [key, value] of Object.entries(props)) {
    if (key === 'class') node.className = value
    else if (key === 'text') node.textContent = value
    else if (key.startsWith('on')) node[key] = value
    else node.setAttribute(key, value)
  }
  node.append(...children)
  return node
}

export function integrationsHub({ request, scoped = path => path, onAddNode, onOpenWorkflow, message = () => {} }) {
  const state = { actions: [], host: null, query: '' }
  const get = path => request(path, undefined, 'GET')

  function button(label, handler) {
    return element('button', {
      type: 'button',
      text: label,
      onclick: async event => {
        event.stopPropagation()
        try {
          await handler()
        } catch (error) {
          message(error.message, true)
        }
      },
    })
  }

  function section(title, hint, body) {
    return element('details', { class: 'hub-section' }, [
      element('summary', { text: title }),
      ...(hint ? [element('p', { class: 'hub-hint', text: hint })] : []),
      ...body,
    ])
  }

  function row(title, meta, controls = []) {
    return element('li', { class: 'hub-row' }, [
      element('strong', { text: title }),
      element('span', { class: 'hub-meta', text: meta }),
      element('span', { class: 'explorer-actions' }, controls),
    ])
  }

  // Mirror the actions into the node drawer so they sit beside the built-in nodes.
  function mountPalette() {
    const palette = document.querySelector('.node-palette-nodes')
    if (!palette) return
    for (const stale of palette.querySelectorAll('button[data-integration]')) stale.remove()
    for (const action of state.actions) {
      const entry = element('button', {
        type: 'button',
        'data-kind': action.node.kind,
        'data-category': 'integrations',
        'data-integration': action.id,
        title: action.description || action.label,
        onclick: () => onAddNode?.(structuredClone(action.node), action),
      }, [`＋ ${action.label}`, element('span', { class: 'node-palette-hint', text: `${action.group} · ${action.source}` })])
      palette.append(entry)
    }
    document.dispatchEvent(new CustomEvent('reddington:palette-changed'))
  }

  async function loadActions() {
    state.actions = (await get('/api/integrations/actions')).actions
    mountPalette()
    return state.actions
  }

  function actionsSection() {
    const list = element('ul', { class: 'hub-list' })
    const fill = () => {
      list.replaceChildren()
      const query = state.query.trim().toLowerCase()
      const shown = state.actions.filter(action =>
        !query || `${action.label} ${action.group} ${action.description}`.toLowerCase().includes(query))
      for (const action of shown.slice(0, 80)) {
        list.append(row(action.label, `${action.group} · ${action.source} · ${action.node.kind}`, [
          button('Add to canvas', () => onAddNode?.(structuredClone(action.node), action)),
        ]))
      }
      if (!shown.length) list.append(element('li', { class: 'hub-meta', text: 'No actions yet. Install an MCP server, import an API spec, or add a plugin below.' }))
    }
    const search = element('input', { type: 'search', maxlength: '80', placeholder: 'Search actions', spellcheck: 'false' })
    search.value = state.query
    search.oninput = () => {
      state.query = search.value
      fill()
    }
    fill()
    const block = section(`Actions (${state.actions.length})`, 'Ready-made nodes from your integrations. They also appear in the node drawer.', [search, list])
    block.open = true
    return block
  }

  function catalogSection(catalog) {
    const list = element('ul', { class: 'hub-list' })
    for (const preset of catalog.presets) {
      const target = element('input', {
        type: 'text', maxlength: '512', spellcheck: 'false',
        placeholder: preset.transport === 'http' ? 'https://… MCP endpoint' : 'command, e.g. npx -y some-mcp-server',
      })
      target.value = preset.endpoint ?? preset.command ?? ''
      const env = element('input', { type: 'text', maxlength: '64', spellcheck: 'false', placeholder: 'TOKEN_ENV_VAR (name only)' })
      env.value = preset.api_key_env ?? ''
      const controls = preset.installed
        ? [button('Discover tools', async () => {
            const found = await request(`/api/integrations/mcp-connectors/${preset.id}/discover`)
            message(`${preset.name}: ${found.saved} tools discovered.`)
            await refresh()
          })]
        : [target, env, button('Install', async () => {
            const value = target.value.trim()
            const payload = { ...(env.value.trim() ? { api_key_env: env.value.trim() } : {}) }
            if (value) payload[/^https?:\/\//.test(value) ? 'endpoint' : 'command'] = value
            const done = await request(`/api/integrations/mcp-catalog/${preset.id}/install`, payload)
            message(done.discovery?.error
              ? `${preset.name} installed; tool discovery failed: ${done.discovery.error}`
              : `${preset.name} installed with ${done.discovery?.saved ?? 0} tools.`)
            await refresh()
          })]
      const status = preset.installed ? `installed · ${preset.tools.length} tools` : preset.ready ? 'template' : 'needs your server'
      list.append(row(preset.name, `${preset.category} · ${preset.transport} · ${status}`, controls))
    }
    return section('MCP server catalog', catalog.note, [list])
  }

  function specSection(packages) {
    const url = element('input', { type: 'url', maxlength: '2048', placeholder: 'https://…/openapi.json or .yaml', spellcheck: 'false' })
    const paste = element('textarea', { rows: '4', spellcheck: 'false', placeholder: 'or paste OpenAPI 3 / Swagger 2 (JSON or YAML) or a Postman collection' })
    const run = button('Import', async () => {
      const payload = paste.value.trim() ? { spec: paste.value } : { url: url.value.trim() }
      const done = await request('/api/integrations/import-spec', payload)
      message(`${done.name}: ${done.operation_count} operations imported${done.skipped.length ? `, ${done.skipped.length} skipped` : ''}.`)
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    for (const item of packages) {
      list.append(row(item.name, `${item.source} · ${item.operation_count} operations · auth: ${item.auth?.type ?? 'none'}`, [
        button('Remove', async () => {
          await request(`/api/integrations/packages/${item.id}`, undefined, 'DELETE')
          await refresh()
        }),
      ]))
    }
    return section('Import an API (OpenAPI / Swagger / Postman)', 'Each operation becomes a configurable HTTP node. Attach a credential profile for authentication.', [url, paste, run, list])
  }

  function credentialSection(templates, connections) {
    const pick = element('select', {}, templates.templates.map(template =>
      element('option', { value: template.id, text: `${template.name} — ${template.profile_ready ? template.kind : 'connection string'}${template.oauth ? ' · OAuth2' : ''}` })))
    const current = () => templates.templates.find(template => template.id === pick.value)
    const apply = button('Create credential profile', async () => {
      const created = await request(`/api/integrations/credential-templates/${pick.value}/apply`, {})
      message(`Profile ${created.id} created. Set ${created.env_var_name} in the server environment.`)
    })
    const clientId = element('input', { type: 'text', maxlength: '64', placeholder: 'CLIENT_ID env var name', spellcheck: 'false' })
    const clientSecret = element('input', { type: 'text', maxlength: '64', placeholder: 'CLIENT_SECRET env var name', spellcheck: 'false' })
    const scopes = element('input', { type: 'text', maxlength: '400', placeholder: 'scopes (space separated)', spellcheck: 'false' })
    const connect = button('Create OAuth2 connection', async () => {
      const template = current()
      if (!template?.oauth) throw new Error(`${template?.name ?? 'This template'} has no OAuth2 settings.`)
      await request('/api/integrations/oauth', {
        id: `${template.id}-oauth`, name: `${template.name} OAuth2`, template_id: template.id,
        client_id_env: clientId.value.trim(), client_secret_env: clientSecret.value.trim() || undefined,
        ...(scopes.value.trim() ? { scopes: scopes.value.trim() } : {}),
      })
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    for (const item of connections.connections) {
      const status = item.status.authorized ? 'authorized' : item.status.client_id_present ? 'not authorized' : 'MISSING ENV'
      list.append(row(item.name, `${item.grant_type} · ${status} · use as credential profile "${item.id}"`, [
        ...(item.grant_type === 'authorization_code' ? [button('Authorize', async () => {
          const begun = await request(`/api/integrations/oauth/${item.id}/authorize`, {})
          window.open(begun.authorize_url, '_blank', 'noopener')
        })] : []),
        button('Refresh', async () => {
          await request(`/api/integrations/oauth/${item.id}/refresh`)
          await refresh()
        }),
        button('Remove', async () => {
          await request(`/api/integrations/oauth/${item.id}`, undefined, 'DELETE')
          await refresh()
        }),
      ]))
    }
    return section('Credential templates & OAuth2', `${templates.note} Only environment variable names are stored; tokens stay in server memory.`,
      [pick, apply, clientId, clientSecret, scopes, connect, list])
  }

  function pluginSection(plugins) {
    const manifest = element('textarea', { rows: '4', spellcheck: 'false', placeholder: '{"manifest_version": 1, "id": "…", "name": "…", "version": "1.0.0", "operations": [ … ]}' })
    const parse = () => JSON.parse(manifest.value)
    const check = button('Validate', async () => {
      const verdict = await request('/api/integrations/plugins/validate', parse())
      message(verdict.valid ? 'Manifest is valid.' : verdict.error, !verdict.valid)
    })
    const install = button('Install', async () => {
      const done = await request('/api/integrations/plugins', parse())
      message(`Plugin ${done.name} installed with ${done.operations.length} operations.`)
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    for (const plugin of plugins.plugins) {
      list.append(row(plugin.name, `v${plugin.version} · ${plugin.operations.length} operations · ${plugin.enabled ? 'enabled' : 'disabled'}`, [
        button(plugin.enabled ? 'Disable' : 'Enable', async () => {
          await request(`/api/integrations/plugins/${plugin.id}`, { enabled: !plugin.enabled }, 'PATCH')
          await refresh()
        }),
        button('Remove', async () => {
          await request(`/api/integrations/plugins/${plugin.id}`, undefined, 'DELETE')
          await refresh()
        }),
      ]))
    }
    return section('Community plugins', 'Declarative JSON manifests (http, mcp, script operations) installed at runtime.', [manifest, check, install, list])
  }

  function n8nSection() {
    const source = element('textarea', { rows: '4', spellcheck: 'false', placeholder: 'Paste an exported n8n workflow JSON' })
    const report = element('ul', { class: 'hub-list' })
    const convert = save => button(save ? 'Import as workflow' : 'Preview conversion', async () => {
      const done = await request(scoped('/api/integrations/n8n/convert'), { workflow: JSON.parse(source.value), save })
      report.replaceChildren(
        element('li', { class: 'hub-meta', text: `${done.report.mapped.length} of ${done.report.source_nodes} nodes mapped · ${done.report.pending.length} to review` }),
        ...done.report.pending.map(item => row(item.node, item.reason)),
      )
      if (done.saved) {
        message(`Imported as ${done.saved.workflow_id} in plan mode.`)
        await onOpenWorkflow?.(done.saved.workflow_id)
      }
    })
    return section('Convert an n8n workflow', 'Best-effort: unmapped nodes become placeholders and are listed for review.', [source, convert(false), convert(true), report])
  }

  async function refresh(host = state.host) {
    if (!host) return
    state.host = host
    const [catalog, packages, templates, connections, plugins] = await Promise.all([
      get('/api/integrations/mcp-catalog'),
      get('/api/integrations/packages'),
      get('/api/integrations/credential-templates'),
      get('/api/integrations/oauth'),
      get('/api/integrations/plugins'),
      loadActions(),
    ])
    host.replaceChildren(element('div', { class: 'integrations-hub' }, [
      actionsSection(),
      catalogSection(catalog),
      specSection(packages.packages),
      credentialSection(templates, connections),
      pluginSection(plugins),
      n8nSection(),
    ]))
  }

  return { refresh, loadActions, actions: () => state.actions }
}
