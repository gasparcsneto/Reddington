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
            const found = await request(`/api/integrations/mcp-connectors/${preset.id}/discover`, {})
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
          await request(`/api/integrations/oauth/${item.id}/refresh`, {})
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
    // The provider written on converted AI nodes: by default the one here that serves the model n8n used.
    const provider = element('select', { 'data-n8n-provider': 'true', title: 'Model provider for the AI nodes of the export' }, [
      element('option', { value: '', text: 'AI nodes: the provider that serves the same model' }),
    ])
    request('/api/model-providers', undefined, 'GET').then(providers => {
      for (const item of providers.filter(item => item.enabled)) {
        provider.append(element('option', { value: item.id, text: `AI nodes: ${item.name} (${item.model_id})` }))
      }
    }).catch(() => {})
    const convert = save => button(save ? 'Import as workflow' : 'Preview conversion', async () => {
      const asked = provider.value ? { model_provider_id: provider.value } : {}
      const done = await request(scoped('/api/integrations/n8n/convert'), { workflow: source.value, save, ...asked })
      report.replaceChildren(
        element('li', { class: 'hub-meta', 'data-n8n-summary': 'true', text: `${done.report.converted} of ${done.report.source_nodes} nodes converted · ${done.report.placeholders} kept as placeholders · ${done.report.dropped.length} notes left out · ${(done.report.attached ?? []).length ? `${done.report.attached.length} read with their AI node · ` : ''}${done.report.pending.length} to review` }),
        ...done.report.pending.map(item => row(item.node, item.reason)),
      )
      if (done.saved) {
        message(`Imported as ${done.saved.workflow_id} in plan mode.`)
        await onOpenWorkflow?.(done.saved.workflow_id)
      }
    })
    return section('Convert an n8n workflow', 'Best-effort: unmapped nodes become placeholders and are listed for review.', [source, provider, convert(false), convert(true), report])
  }

  function channelSection(channels) {
    const field = (placeholder, value = '') => element('input', { type: 'text', placeholder, value, spellcheck: 'false' })
    const kind = element('select', {}, ['telegram', 'slack', 'discord', 'whatsapp'].map(name => element('option', { value: name, text: name })))
    const id = field('Gateway id (e.g. support-bot)')
    const target = field('Workflow id to run for each message')
    const agent = field('…or an agent profile id that answers')
    const token = field('Bot token env var (e.g. TELEGRAM_BOT_TOKEN)')
    const secret = field('Verification secret env var')
    const baseUrl = field('API base URL (required for WhatsApp / Evolution)')
    const instance = field('Evolution instance (WhatsApp only)')
    const create = button('Create gateway', async () => {
      const draft = { id: id.value.trim(), name: id.value.trim(), channel: kind.value, token_env: token.value.trim(), secret_env: secret.value.trim() }
      if (target.value.trim()) draft.workflow_id = target.value.trim()
      if (agent.value.trim()) draft.agent_profile_id = agent.value.trim()
      if (baseUrl.value.trim()) draft.base_url = baseUrl.value.trim()
      if (instance.value.trim()) draft.instance = instance.value.trim()
      const made = await request(scoped('/api/channels'), draft)
      message(`Gateway ${made.id} created. Point the channel webhook at ${made.inbound_path}.`)
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    const log = element('ul', { class: 'hub-list' })
    for (const gateway of channels.gateways) {
      const ready = gateway.token_present && gateway.secret_present
      list.append(row(`${gateway.name} · ${gateway.channel}`,
        `${gateway.enabled ? 'enabled' : 'disabled'} · ${ready ? 'ENV SET' : 'MISSING ENV'} · runs ${gateway.workflow_id} · webhook ${gateway.inbound_path}`, [
          button('Messages', async () => {
            const { messages } = await get(`/api/channels/${gateway.id}/messages`)
            log.replaceChildren(...(messages.length ? messages : [{ direction: '', peer: 'No messages yet', status: 'waiting for the first inbound message', text: '' }]).map(item =>
              row(`${item.direction === 'in' ? '← ' : item.direction === 'out' ? '→ ' : ''}${item.peer}`, `${item.status}${item.detail ? ` (${item.detail})` : ''}${item.text ? ` · ${item.text}` : ''}`,
                item.run_id && item.direction === 'in' ? [button('Open workflow', () => onOpenWorkflow?.(gateway.workflow_id))] : [])))
          }),
          button('Send test', async () => {
            const chat = globalThis.prompt?.('Chat or channel id to send to')
            if (!chat) return
            await request(`/api/channels/${gateway.id}/send`, { chat_id: chat, text: 'Reddington channel gateway test message.' })
            message('Test message sent.')
          }),
          button('Forward routines', async () => {
            const chat = globalThis.prompt?.('Chat or channel id that receives routine deliveries')
            const profile = chat && globalThis.prompt?.('Agent profile whose routine inbox is forwarded')
            if (!profile) return
            await request(`/api/channels/${gateway.id}/routine-deliveries`, { chat_id: chat, profile })
            message(`Routine deliveries for ${profile} now go to ${chat}.`)
          }),
          button(gateway.enabled ? 'Disable' : 'Enable', async () => {
            await request(`/api/channels/${gateway.id}`, { enabled: !gateway.enabled }, 'PATCH')
            await refresh()
          }),
          button('Remove', async () => {
            await request(`/api/channels/${gateway.id}`, undefined, 'DELETE')
            await refresh()
          }),
        ]))
    }
    return section(`Channel gateways (${channels.gateways.length})`,
      'Receive messages from Telegram, Slack, a Discord relay or WhatsApp (Evolution API), run a workflow or agent, and reply in the same chat. Only environment variable names are stored.',
      [kind, id, target, agent, token, secret, baseUrl, instance, create, list, log])
  }

  // Packages: export chosen workflows as a .reddington.json file, and import one
  // with an assistant that maps its providers, credentials and connectors.
  // Machines the owner already has, reached over SSH. A session is a window of
  // time a person opens here; agents can ask for one and can never open it.
  function computeSection(compute, rented = { providers: [] }) {
    const providers = new Set(rented.providers.map(provider => provider.id))
    const field = (placeholder, value = '') => element('input', { type: 'text', placeholder, value, spellcheck: 'false' })
    const id = field('Host id (e.g. gpu-box)')
    const address = field('Host name or IP address')
    const port = field('SSH port', '22')
    const user = field('Unix user on the host')
    const keyEnv = field('Key path env var NAME (GPU_KEY_FILE)')
    const workdir = field('Folder on the host (/srv/reddington)')
    keyEnv.title = 'The NAME of a server environment variable that holds the path of the private key file. The key and its path are never stored.'
    workdir.title = 'Each session works in a folder of its own under this one.'
    const draftOf = host => ({
      id: host.id, name: host.name, host: host.host, port: host.port, username: host.username,
      identity_file_env: host.identity_file_env, workdir: host.workdir, max_minutes: host.max_minutes,
      idle_minutes: host.idle_minutes, enabled: host.enabled, ...(host.host_key ? { host_key: host.host_key } : {}),
    })
    const add = button('Add host', async () => {
      const made = await request(scoped('/api/compute/hosts'), {
        id: id.value.trim(), name: id.value.trim(), host: address.value.trim(), port: Number(port.value) || 22,
        username: user.value.trim(), identity_file_env: keyEnv.value.trim(), workdir: workdir.value.trim(),
      })
      message(`Host ${made.id} saved (key file: ${made.identity_status}). Scan and pin its host key next.`)
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    // A rental provider's machine is listed under GPU rental, where its price is approved.
    const own = compute.hosts.filter(host => !providers.has(host.id))
    for (const host of own) {
      const open = compute.sessions.find(session => session.host_id === host.id && ['active', 'requested'].includes(session.status))
      const machine = open?.info ? ` · ${open.info.system}, ${open.info.processors} CPU${open.info.gpus?.length ? `, ${open.info.gpus.join('; ')}` : ', no GPU found'}` : ''
      const state = open?.status === 'active'
        ? `session open until ${new Date(open.expires_ms).toLocaleTimeString()}${machine}`
        : open ? `${open.requested_by} asks for ${open.minutes} min${open.reason ? `: ${open.reason}` : ''}` : 'no session'
      const controls = []
      if (open?.status === 'active') {
        controls.push(button('Stop session', async () => {
          const ended = await request(scoped(`/api/compute/sessions/${open.id}/stop`), {})
          message(`Session ended. Jobs stopped on the host: ${ended.jobs_stopped ?? 'unknown'} (${ended.cleanup}).`)
          await refresh()
        }))
      } else {
        controls.push(button(open ? 'Grant' : 'Start session', async () => {
          const minutes = Number(globalThis.prompt?.(`Minutes (1–${host.max_minutes})`, String(open?.minutes ?? host.max_minutes)))
          if (!minutes) return
          await request(scoped('/api/compute/sessions'), { host_id: host.id, minutes })
          message(`Session open on ${host.id} for ${minutes} min. Agents with compute_run can now use it.`)
          await refresh()
        }))
        if (open) {
          controls.push(button('Deny', async () => {
            await request(scoped(`/api/compute/sessions/${open.id}/deny`), {})
            await refresh()
          }))
        }
      }
      controls.push(
        button('Scan key', async () => {
          const { keys } = await request(scoped(`/api/compute/hosts/${host.id}/scan`), {})
          const key = keys.find(item => item.host_key.startsWith('ssh-ed25519 ')) ?? keys[0]
          const agreed = globalThis.confirm?.(`The host offers ${key.fingerprint}.\n\nCompare it with the machine's own (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub) and pin it only if they match.`)
          if (!agreed) return
          await request(scoped('/api/compute/hosts'), { ...draftOf(host), host_key: key.host_key })
          message(`Host key pinned for ${host.id}.`)
          await refresh()
        }),
        button('Test', async () => {
          const { info } = await request(scoped(`/api/compute/hosts/${host.id}/test`), {})
          message(`${host.id}: ${info.system}, ${info.processors} CPU${info.gpus.length ? `, ${info.gpus.join('; ')}` : ', no GPU found'}.`)
        }),
        button('Remove', async () => {
          await request(scoped(`/api/compute/hosts/${host.id}`), undefined, 'DELETE')
          await refresh()
        }),
      )
      list.append(row(`${host.name} · ${host.username}@${host.host}:${host.port}`,
        `key file ${host.identity_status} · host key ${host.host_key_fingerprint ?? 'not pinned'} · ${state}`, controls))
    }
    return section(`Compute hosts (${own.length})`,
      'Your own machines, reached over SSH. Only the NAME of the variable that holds the key path is stored. Nothing runs on a host outside a session you open here.',
      [id, address, port, user, keyEnv, workdir, add, list])
  }

  const RENTAL_EXAMPLE = {
    id: 'gpu', name: 'My GPU provider', api_key_env: 'GPU_PROVIDER_API_KEY', auth_header: 'Authorization', auth_prefix: 'Bearer ',
    manifest: {
      base_url: 'https://api.provider.example',
      create: { method: 'POST', path: '/v1/instances', body: { name: '{{name}}', type: 'the-instance-type-you-priced' } },
      status: { method: 'GET', path: '/v1/instances/{{id}}' },
      destroy: { method: 'DELETE', path: '/v1/instances/{{id}}' },
      id_path: 'data.id', state_path: 'data.status', ready_values: ['running'], gone_values: ['terminated'],
      host_path: 'data.ip', start_minutes: 15,
    },
    hourly_usd: 0.5, max_session_usd: 2, max_month_usd: 20,
    username: 'ubuntu', identity_file_env: 'GPU_KEY_FILE', workdir: '/home/ubuntu/reddington', max_minutes: 240, idle_minutes: 20,
  }

  function rentalSection(compute, rented) {
    const usd = value => `$${Number(value).toFixed(2)}`
    const draft = element('textarea', { rows: '6', spellcheck: 'false', placeholder: 'Provider description (JSON): the three API calls, the price you saw, your ceilings. Use "Example" to start.' })
    draft.title = 'api_key_env and identity_file_env are NAMES of server environment variables. A key pasted here is refused.'
    const example = button('Example', async () => { draft.value = JSON.stringify(RENTAL_EXAMPLE, null, 2) })
    const save = button('Save provider', async () => {
      const made = await request(scoped('/api/compute/providers'), JSON.parse(draft.value))
      message(`Provider ${made.id} saved (API key: ${made.api_key_status}). Nothing is rented until you approve a price.`)
      await refresh()
    })
    const list = element('ul', { class: 'hub-list' })
    for (const provider of rented.providers) {
      const live = rented.rentals.find(rental => rental.provider_id === provider.id && ['creating', 'running', 'destroying', 'unconfirmed'].includes(rental.status))
      const session = compute.sessions.find(entry => entry.host_id === provider.id && ['active', 'requested'].includes(entry.status))
      const asked = session?.status === 'requested' ? session : null
      const state = live?.status === 'running' && session
        ? `RENTED · session open until ${new Date(session.expires_ms).toLocaleTimeString()} · about ${usd(live.cost_usd)} so far`
        : live?.status === 'creating' ? `starting ${live.label}…`
          : live?.status === 'unconfirmed' ? `CREATION NOT CONFIRMED for ${live.label} · reserved/estimated ${usd(live.cost_usd)} · check the provider's console before renting again`
          : live?.status === 'destroying' ? `DESTROY NOT CONFIRMED for ${live.label} (${live.attempts} tries: ${live.last_error ?? 'waiting'}) · still costing, about ${usd(live.cost_usd)} · check the provider's console`
            : asked ? `${asked.requested_by} asks for ${asked.minutes} min${asked.reason ? `: ${asked.reason}` : ''}` : 'nothing rented'
      const controls = []
      if (live?.status === 'unconfirmed') {
        controls.push(button('Reconcile', async () => {
          const label = globalThis.prompt?.(`Owner only: check your provider console for ${live.label}. Destroy it there if it exists. Only after confirming no instance remains, type the exact label to record your attestation. The estimate is retained; this is not a provider confirmation.`, '')
          if (label !== live.label) return
          await request(scoped(`/api/compute/rentals/${live.id}/reconcile`), { label, confirmed_absent: true })
          message('Owner attestation recorded. Check the actual bill in the provider console.')
          await refresh()
        }))
      } else if (live) {
        controls.push(button(live.status === 'destroying' ? 'Retry destroy' : 'Stop and destroy', async () => {
          const ended = await request(scoped(`/api/compute/rentals/${live.id}/stop`), {})
          message(ended.status === 'destroyed'
            ? `${ended.label} destroyed. About ${usd(ended.cost_usd)} at the declared price.`
            : `${ended.label}: the provider has not confirmed the destroy (${ended.last_error ?? 'no answer'}). It is asked again automatically; check the provider's console.`, ended.status !== 'destroyed')
          await refresh()
        }))
      } else {
        controls.push(button(asked ? 'Review price' : 'Rent', async () => {
          const minutes = Number(globalThis.prompt?.('Minutes', String(asked?.minutes ?? 30)))
          if (!minutes) return
          const card = await get(scoped(`/api/compute/providers/${provider.id}/quote?minutes=${minutes}`))
          const lines = [
            `Rent ${card.name} for ${card.minutes} min?`, '',
            `Price: $${card.hourly_usd}/h, about ${usd(card.session_usd)} for the session.`,
            `At most ${usd(card.max_usd)} before the destroy is asked for (includes up to ${card.start_minutes} min to start).`,
            `Ceilings: ${usd(card.max_session_usd)} per session, ${usd(card.month_usd)} of ${usd(card.max_month_usd)} used this month.`, '',
            "The instance is destroyed when the session ends. The price is the one you declared; the bill is the provider's.",
          ]
          if (!card.within_ceilings) {
            message(`${lines[3]} That is above a ceiling. ${lines[4]} Nothing was rented.`, true)
            return
          }
          if (!globalThis.confirm?.(lines.join('\n'))) return
          const rental = await request(scoped('/api/compute/rentals'), { provider_id: provider.id, minutes: card.minutes, accept_usd: card.max_usd })
          message(`${rental.label} is starting. The session opens when its SSH answers.`)
          await refresh()
        }))
        if (asked) {
          controls.push(button('Deny', async () => {
            await request(scoped(`/api/compute/sessions/${asked.id}/deny`), {})
            await refresh()
          }))
        }
        controls.push(button('Remove', async () => {
          await request(scoped(`/api/compute/providers/${provider.id}`), undefined, 'DELETE')
          await refresh()
        }))
      }
      list.append(row(`${provider.name} · $${provider.hourly_usd}/h`,
        `API key ${provider.api_key_status} · ceilings ${usd(provider.max_session_usd)}/session, ${usd(provider.month_usd)} of ${usd(provider.max_month_usd)} this month · ${state}`, controls))
    }
    const recent = rented.rentals.filter(rental => ['destroyed', 'failed', 'reconciled'].includes(rental.status)).slice(0, 5)
    for (const rental of recent) {
      list.append(row(`${rental.label} · ${rental.status}`,
        `${rental.minutes} min approved by ${rental.approved_by} · about ${usd(rental.cost_usd)}${rental.last_error ? ` · ${rental.last_error}` : ''}`))
    }
    return section(`GPU rental (${rented.providers.length})`,
      "A machine rented by the hour on your own provider account. You describe the provider's API and the price you saw; the key stays in a server environment variable. Nothing is rented until you approve a price inside your ceilings, and the instance is destroyed when its session ends.",
      [draft, example, save, list])
  }

  function packageSection(installed, available) {
    const field = (placeholder, value = '') => element('input', { type: 'text', placeholder, value, spellcheck: 'false' })
    // One checklist per kind of thing a package can carry; `picked()` returns the chosen keys.
    const checklist = (title, items, key = 'id') => {
      const boxes = items.map(item => {
        const box = element('input', { type: 'checkbox', value: item[key] })
        return { box, label: element('label', { class: 'hub-check' }, [box, element('span', { text: `${item.name ?? item[key]}${item.name && item.name !== item[key] ? ` · ${item[key]}` : ''}` })]) }
      })
      const group = element('fieldset', { class: 'hub-checklist' }, [
        element('legend', { text: `${title} (${items.length})` }),
        ...(boxes.length ? boxes.map(entry => entry.label) : [element('span', { class: 'hub-meta', text: 'None in this workspace.' })]),
      ])
      return { group, picked: () => boxes.filter(entry => entry.box.checked).map(entry => entry.box.value) }
    }
    const id = field('Package id (e.g. lead-kit)')
    const name = field('Package name')
    const flows = checklist('Workflows', available.workflows)
    const prompts = checklist('Prompts', available.prompts)
    const skills = checklist('Skills', available.skills)
    const tables = checklist('Data tables (schema only)', available.tables, 'name')
    const exportButton = button('Export package', async () => {
      const made = await request(scoped('/api/packages/export'), {
        id: id.value.trim(), name: name.value.trim() || id.value.trim(), workflow_ids: flows.picked(),
        prompt_ids: prompts.picked(), skill_ids: skills.picked(), table_names: tables.picked(),
      })
      const link = element('a', { href: URL.createObjectURL(new Blob([JSON.stringify(made, null, 2)], { type: 'application/json' })), download: `${made.id}.reddington.json` })
      link.click()
      URL.revokeObjectURL(link.href)
      message(`Package ${made.id} exported with ${made.contents.workflows.length} workflows. It holds no secret values.`)
    })
    const source = element('textarea', { rows: '4', spellcheck: 'false', placeholder: 'Paste a .reddington.json package, or choose a file' })
    const file = element('input', { type: 'file', accept: '.json,application/json' })
    const assistant = element('div', { class: 'hub-assistant' })
    let inspected = null
    let generation = 0
    const invalidate = () => {
      generation++
      inspected = null
      assistant.replaceChildren()
    }
    source.addEventListener('input', invalidate)
    file.onchange = async () => {
      invalidate()
      const ticket = generation
      if (file.files[0]) {
        source.value = ''
        const text = await file.files[0].text()
        if (ticket === generation) source.value = text
      }
    }
    const mapper = (maps, need, group, choices) => {
      if (need.status === 'available') return row(need.name || need.id, `${need.id} · available here`)
      const select = element('select', { 'aria-label': `Map ${need.id}` }, [
        element('option', { value: '', text: need.status === 'missing' ? 'No match here — leave unmapped' : 'Leave unmapped' }),
        ...choices.map(choice => element('option', { value: choice, text: choice })),
      ])
      select.value = need.suggested ?? ''
      if (select.value) maps[group][need.id] = select.value
      select.onchange = () => { if (select.value) maps[group][need.id] = select.value; else delete maps[group][need.id] }
      const detail = [need.model_tier, need.location, need.kind, need.transport].filter(Boolean).join(' · ')
      return row(`${need.name || need.id} → `, `${need.id}${detail ? ` · ${detail}` : ''} · ${need.status.replace('_', ' ')}`, [select])
    }
    const run = (dryRun, reviewed) => button(dryRun ? 'Preview import' : 'Import', async () => {
      if (inspected !== reviewed || source.value !== reviewed.text || scoped('/api/packages/import') !== reviewed.path) {
        invalidate()
        throw new Error('Inspect the current package again.')
      }
      const done = await request(reviewed.path, {
        package: reviewed.text, ...reviewed.maps, dry_run: dryRun, expected_sha256: reviewed.sha256,
      })
      const count = group => Object.entries(done[group] ?? {}).map(([kind, total]) => `${total} ${kind.replace('_', ' ')}`).join(', ') || 'nothing'
      const notes = [...done.blocking, ...done.warnings]
      message(`${dryRun ? 'Would create' : 'Created'} ${count('created')}; skipped ${count('skipped')}.${notes.length ? ` ${notes.join('; ')}.` : ''}`, notes.length > 0)
      if (!dryRun && inspected === reviewed) {
        await refresh()
        await onOpenWorkflow?.(JSON.parse(reviewed.text).contents.workflows[0]?.id)
      }
    })
    const inspect = button('Inspect package', async () => {
      invalidate()
      const ticket = generation
      const packageText = source.value
      const path = scoped('/api/packages/import')
      const report = await request(scoped('/api/packages/inspect'), { package: packageText })
      if (ticket !== generation || source.value !== packageText || scoped('/api/packages/import') !== path) return
      const maps = { provider_map: {}, credential_map: {}, connector_map: {} }
      const reviewed = { text: packageText, path, sha256: report.package.sha256, maps }
      const needs = report.requirements
      const list = element('ul', { class: 'hub-list' }, [
        row(`${report.package.name} v${report.package.version}`, `${report.contents.workflows.length} workflows · ${report.contents.prompt_templates} prompts · ${report.contents.skills} skills · ${report.contents.data_tables} tables · ${report.contents.variables} variables`),
        ...needs.providers.map(need => mapper(maps, need, 'provider_map', [...new Set([...need.candidates, ...need.all_local])])),
        ...needs.credentials.map(need => mapper(maps, need, 'credential_map', need.candidates)),
        ...needs.mcp_connectors.map(need => mapper(maps, need, 'connector_map', need.candidates)),
        ...needs.env.map(item => row(item.name, item.present ? 'ENV SET' : 'MISSING ENV — set it before running')),
        ...(report.conflicts.workflows.length ? [row('Already here', `${report.conflicts.workflows.join(', ')} — kept as they are unless you overwrite`)] : []),
      ])
      inspected = reviewed
      assistant.replaceChildren(list, run(true, reviewed), run(false, reviewed))
    })
    const list = element('ul', { class: 'hub-list' })
    for (const item of installed.packages) {
      list.append(row(`${item.name} v${item.version}`, `${item.id} · installed by ${item.installed_by} · ${item.sha256.slice(0, 12)}…`, [
        button('Forget', async () => {
          await request(scoped(`/api/packages/${item.id}`), undefined, 'DELETE')
          message(`Package ${item.id} forgotten. What it imported was kept.`)
          await refresh()
        }),
      ]))
    }
    return section(`Packages (${installed.packages.length} installed)`,
      'Share workflows with the prompts, skills, table schemas and variables they use. A package lists the providers and credentials it needs by name and never carries secret values.',
      [id, name, flows.group, prompts.group, skills.group, tables.group, exportButton, source, file, inspect, assistant, list])
  }

  // The Explorer asks for a render twice when the tab opens; one load serves both,
  // so a section the person has just opened is not replaced under them.
  let loading = null
  function refresh(host = state.host) {
    if (!host) return Promise.resolve()
    if (loading && state.host === host) return loading
    state.host = host
    loading = load(host).finally(() => { loading = null })
    return loading
  }

  async function load(host) {
    const [catalog, packages, templates, connections, plugins, channels, compute, rented, installed, workflows, prompts, skills, tables] = await Promise.all([
      get('/api/integrations/mcp-catalog'),
      get('/api/integrations/packages'),
      get('/api/integrations/credential-templates'),
      get('/api/integrations/oauth'),
      get('/api/integrations/plugins'),
      get('/api/channels'),
      get(scoped('/api/compute')),
      get(scoped('/api/compute/providers')),
      get(scoped('/api/packages')),
      get(scoped('/api/workflows')),
      get(scoped('/api/prompts')),
      get('/api/studio-skills'),
      get(scoped('/api/tables')),
    ])
    await loadActions()
    // A section someone opened stays open across a reload: the result of an action shows in place.
    const open = [...host.querySelectorAll('.hub-section')].map(node => node.open)
    host.replaceChildren(element('div', { class: 'integrations-hub' }, [
      actionsSection(),
      catalogSection(catalog),
      specSection(packages.packages),
      credentialSection(templates, connections),
      pluginSection(plugins),
      channelSection(channels),
      computeSection(compute, rented),
      rentalSection(compute, rented),
      packageSection(installed, { workflows, prompts, skills, tables: tables.tables }),
      n8nSection(),
    ]))
    host.querySelectorAll('.hub-section').forEach((node, index) => { node.open = open[index] ?? false })
    // A rental that is starting or being destroyed changes by itself: look again
    // soon, but never while someone is typing in a form of this panel.
    clearTimeout(state.poll)
    if (rented.rentals.some(rental => ['creating', 'destroying'].includes(rental.status))) {
      const again = () => {
        // The same panel shows other tabs: only a hub that is still on screen is redrawn.
        if (!host.isConnected || !host.querySelector('.integrations-hub')) return
        if (host.contains(document.activeElement) && /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName)) {
          state.poll = setTimeout(again, 3000)
          return
        }
        refresh(host).catch(() => {})
      }
      state.poll = setTimeout(again, 3000)
    }
  }

  return { refresh, loadActions, actions: () => state.actions }
}
