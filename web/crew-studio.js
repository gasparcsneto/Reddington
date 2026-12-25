const byId = (id) => document.getElementById(id)

function badge(text, kind) {
  const span = document.createElement('span')
  span.className = `explorer-badge explorer-badge-${kind}`
  span.textContent = text
  return span
}

function modeBadge(mode) {
  if (mode === 'parallel_merge') return 'PARALLEL'
  if (mode === 'debate') return 'DEBATE'
  return 'SEQUENTIAL'
}

function defaultMembers(providers) {
  const enabled = (providers?.providers?.() ?? []).filter(item => item.enabled !== false && item.kind !== 'acp')
  const standard = enabled.find(item => item.classification === 'standard' && !item.builtin)
    ?? enabled.find(item => item.classification === 'standard')
    ?? { id: 'llama-local' }
  const abliterated = enabled.find(item => item.classification === 'abliterated') ?? standard
  return [
    {
      id: 'researcher',
      name: 'Researcher',
      role: 'Researcher',
      provider_id: standard.id,
      system_prompt: 'Gather facts and write a structured brief.',
    },
    {
      id: 'critic',
      name: 'Red-Team Critic',
      role: 'Critic',
      provider_id: abliterated.id,
      system_prompt: 'Challenge assumptions and red-team the brief.',
    },
    {
      id: 'synthesizer',
      name: 'Synthesizer',
      role: 'Synthesizer',
      provider_id: standard.id,
      system_prompt: 'Merge the research and critique into a final answer.',
    },
  ]
}

export function crewStudio({ providers, picker, skills }) {
  const state = { members: [] }

  function defaultBinding() {
    return {
      mode: 'sequential',
      rounds: 2,
      task_prompt: '{{input.prompt}}',
      members: defaultMembers(providers),
    }
  }

  function badges(node) {
    const binding = node.crew ?? defaultBinding()
    const roles = (binding.members ?? []).map(member => member.role || member.name).filter(Boolean)
    return [modeBadge(binding.mode), roles.join(' · ') || 'crew']
  }

  function renderMemberList() {
    const host = byId('crew-member-list')
    if (!host) return
    host.replaceChildren()
    state.members.forEach((member, index) => {
      const card = document.createElement('article')
      card.className = 'crew-member-card'
      card.dataset.member = member.id
      const heading = document.createElement('strong')
      heading.textContent = `${index + 1}. ${member.name || member.id}`
      const grid = document.createElement('div')
      grid.className = 'crew-member-grid'
      const fields = [
        ['id', 'Id', member.id],
        ['name', 'Name', member.name],
        ['role', 'Role', member.role],
      ]
      for (const [key, label, value] of fields) {
        const wrap = document.createElement('label')
        wrap.textContent = label
        const input = document.createElement('input')
        input.value = value ?? ''
        input.maxLength = key === 'id' ? 64 : 80
        input.dataset.memberField = key
        input.dataset.memberIndex = String(index)
        wrap.append(input)
        grid.append(wrap)
      }
      const providerWrap = document.createElement('label')
      providerWrap.textContent = 'Provider'
      const select = document.createElement('select')
      select.id = `crew-member-provider-${index}`
      select.dataset.memberField = 'provider_id'
      select.dataset.memberIndex = String(index)
      providerWrap.append(select)
      grid.append(providerWrap)
      const skillWrap = document.createElement('label')
      skillWrap.textContent = 'Skill (optional)'
      const skill = document.createElement('select')
      skill.dataset.memberField = 'skill_id'
      skill.dataset.memberIndex = String(index)
      skill.add(new Option('None', ''))
      for (const item of skills?.skills?.() ?? []) {
        skill.add(new Option(item.title ?? item.id, item.id))
      }
      skill.value = member.skill_id ?? ''
      skillWrap.append(skill)
      grid.append(skillWrap)
      const promptWrap = document.createElement('label')
      promptWrap.textContent = 'System prompt'
      const prompt = document.createElement('textarea')
      prompt.rows = 3
      prompt.maxLength = 4096
      prompt.value = member.system_prompt ?? ''
      prompt.dataset.memberField = 'system_prompt'
      prompt.dataset.memberIndex = String(index)
      promptWrap.append(prompt)
      const actions = document.createElement('div')
      actions.className = 'crew-member-actions'
      const up = document.createElement('button')
      up.type = 'button'
      up.textContent = 'Move up'
      up.disabled = index === 0
      up.onclick = () => moveMember(index, -1)
      const down = document.createElement('button')
      down.type = 'button'
      down.textContent = 'Move down'
      down.disabled = index === state.members.length - 1
      down.onclick = () => moveMember(index, 1)
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove'
      remove.disabled = state.members.length <= 2
      remove.onclick = () => removeMember(index)
      actions.append(up, down, remove)
      card.append(heading, grid, promptWrap, actions)
      host.append(card)
      if (picker?.attach && !select.dataset.pickerBound) {
        picker.attach(select, 'Select a provider')
        select.dataset.pickerBound = '1'
      } else {
        picker?.fillSelect?.(select, 'Select a provider')
      }
      if (member.provider_id && ![...select.options].some(option => option.value === member.provider_id)) {
        select.add(new Option(member.provider_id, member.provider_id))
      }
      select.value = member.provider_id ?? ''
      picker?.renderBadges?.(select)
    })
  }

  function syncMembersFromDom() {
    const host = byId('crew-member-list')
    if (!host) return
    for (const field of host.querySelectorAll('[data-member-field]')) {
      const index = Number(field.dataset.memberIndex)
      const key = field.dataset.memberField
      if (!state.members[index]) continue
      const value = field.value.trim()
      if (key === 'skill_id') {
        if (value) state.members[index].skill_id = value
        else delete state.members[index].skill_id
      } else {
        state.members[index][key] = value
      }
    }
  }

  function moveMember(index, delta) {
    syncMembersFromDom()
    const next = index + delta
    if (next < 0 || next >= state.members.length) return
    const [member] = state.members.splice(index, 1)
    state.members.splice(next, 0, member)
    renderMemberList()
    byId('crew-member-list')?.dispatchEvent(new Event('change', { bubbles: true }))
  }

  function removeMember(index) {
    syncMembersFromDom()
    if (state.members.length <= 2) return
    state.members.splice(index, 1)
    renderMemberList()
    byId('crew-member-list')?.dispatchEvent(new Event('change', { bubbles: true }))
  }

  function addMember() {
    syncMembersFromDom()
    if (state.members.length >= 8) throw new Error('Crew nodes support at most 8 members.')
    const fallback = defaultMembers(providers)[0]
    state.members.push({
      id: `member-${state.members.length + 1}`,
      name: `Member ${state.members.length + 1}`,
      role: 'Specialist',
      provider_id: fallback.provider_id,
      system_prompt: 'Contribute your specialty to the crew task.',
    })
    renderMemberList()
  }

  function syncModeFields() {
    const mode = byId('crew-mode')?.value ?? 'sequential'
    const rounds = byId('crew-rounds-control')
    if (rounds) rounds.hidden = mode !== 'debate'
  }

  function fillInspector(node) {
    const panel = byId('crew-fields')
    if (!panel) return
    panel.hidden = node?.kind !== 'crew'
    if (node?.kind !== 'crew') return
    const binding = node.crew ?? defaultBinding()
    byId('crew-mode').value = binding.mode ?? 'sequential'
    byId('crew-rounds').value = binding.rounds ?? 2
    byId('crew-prompt').value = binding.task_prompt ?? '{{input.prompt}}'
    state.members = (binding.members ?? defaultBinding().members).map(member => ({ ...member }))
    syncModeFields()
    renderMemberList()
  }

  function readInspector() {
    syncMembersFromDom()
    return {
      mode: byId('crew-mode')?.value ?? 'sequential',
      rounds: Number(byId('crew-rounds')?.value || 2),
      task_prompt: byId('crew-prompt')?.value.trim() || '{{input.prompt}}',
      members: state.members.map(member => ({
        id: member.id,
        name: member.name,
        role: member.role,
        provider_id: member.provider_id,
        system_prompt: member.system_prompt,
        ...(member.skill_id ? { skill_id: member.skill_id } : {}),
      })),
    }
  }

  function transcriptFrom(run) {
    const steps = run?.steps ?? []
    for (const step of [...steps].reverse()) {
      if (step.output?.kind === 'crew' || Array.isArray(step.output?.transcript)) {
        return step.output
      }
    }
    if (run?.output?.kind === 'crew' || Array.isArray(run?.output?.transcript)) return run.output
    return null
  }

  function renderTranscript(host, output) {
    if (!host) return
    host.replaceChildren()
    const raw = output?.transcript ?? []
    const turns = Array.isArray(raw) ? raw : []
    host.hidden = turns.length === 0
    if (!turns.length) return
    const title = document.createElement('h3')
    title.textContent = 'Team Transcript / Handoff Viewer'
    const meta = document.createElement('p')
    meta.className = 'crew-transcript-meta'
    meta.textContent = `${modeBadge(output.mode)} · ${output.handoffs ?? turns.length} handoffs · ${(output.members_ran ?? []).join(', ')}`
    host.append(title, meta)
    for (const turn of turns) {
      const card = document.createElement('article')
      card.className = 'crew-turn'
      card.dataset.status = turn.status ?? 'ok'
      const head = document.createElement('strong')
      head.textContent = `Turn ${turn.turn} · ${turn.name} · ${turn.role}`
      const route = document.createElement('span')
      route.textContent = `${turn.from} → ${turn.to} · ${turn.provider_id}${turn.round ? ` · round ${turn.round}` : ''}`
      const body = document.createElement('pre')
      body.textContent = turn.content ?? ''
      card.append(head, route, body)
      if (turn.status) card.append(badge(turn.status, turn.status === 'error' ? 'abliterated' : 'skill'))
      host.append(card)
    }
    if (output.final_output) {
      const finale = document.createElement('article')
      finale.className = 'crew-turn crew-turn-final'
      const head = document.createElement('strong')
      head.textContent = 'Final output'
      const body = document.createElement('pre')
      body.textContent = output.final_output
      finale.append(head, body)
      host.append(finale)
    }
  }

  function renderRun(run) {
    const output = transcriptFrom(run)
    renderTranscript(byId('crew-transcript-inspector'), output)
    renderTranscript(byId('crew-transcript-chat'), output)
    renderTranscript(byId('crew-transcript-output'), output)
  }

  function renderReplay(step) {
    const host = byId('crew-transcript-replay')
    if (!host) return
    if (step?.node_kind === 'crew' || step?.transcript) {
      renderTranscript(host, {
        mode: step.crew_mode,
        transcript: step.transcript,
        final_output: typeof step.final_output === 'string' ? step.final_output : undefined,
        handoffs: step.transcript?.length,
      })
    } else {
      host.hidden = true
      host.replaceChildren()
    }
  }

  byId('crew-mode')?.addEventListener('change', syncModeFields)
  byId('crew-add-member')?.addEventListener('click', () => {
    try {
      addMember()
    } catch (error) {
      byId('status').textContent = error.message
    }
  })

  return {
    defaultBinding,
    badges,
    fillInspector,
    readInspector,
    renderRun,
    renderReplay,
    modeBadge,
  }
}
