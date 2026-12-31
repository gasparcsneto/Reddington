const byId = (id) => document.getElementById(id)

function defaultField(index = 0) {
  return {
    key: index === 0 ? 'notes' : `field_${index + 1}`,
    label: index === 0 ? 'Review notes' : `Field ${index + 1}`,
    field_type: index === 0 ? 'textarea' : 'text',
    required: index === 0,
    default_value: '',
    options: [],
  }
}

export function humanInputStudio({ request, scoped, message, getRun, selectNode, watchRun }) {
  const state = { fields: [], tasks: [], active: null }

  function defaultBinding() {
    return {
      title: 'Human review',
      instructions: 'Review {{input}} and submit the form to continue.',
      require_decision: true,
      on_reject: 'cancel',
      fields: [
        { key: 'notes', label: 'Review notes', field_type: 'textarea', required: true },
        { key: 'audience', label: 'Audience', field_type: 'select', required: true, options: ['internal', 'public'], default_value: 'internal' },
        { key: 'publish', label: 'Publish this draft', field_type: 'boolean', required: false, default_value: true },
      ],
    }
  }

  function badges(node, run) {
    const binding = node.human_input ?? defaultBinding()
    const chips = [`${(binding.fields ?? []).length} fields`]
    const waiting = run?.steps?.some(step => step.node_id === node.id && step.state === 'waiting_human')
    if (waiting) chips.push('WAITING')
    if (binding.require_decision) chips.push('APPROVAL')
    return chips
  }

  function syncDeadline() {
    const action = byId('human-input-on-timeout')
    const approval = byId('human-input-require-decision').checked
    action.disabled = !byId('human-input-timeout').value || approval
    if (approval) action.value = 'cancel'
  }

  function fillInspector(node) {
    const section = byId('human-input-fields')
    if (!section) return
    const active = node?.kind === 'human_input'
    section.hidden = !active
    if (!active) return
    const binding = node.human_input ?? defaultBinding()
    byId('human-input-title').value = binding.title ?? ''
    byId('human-input-instructions').value = binding.instructions ?? ''
    byId('human-input-require-decision').checked = Boolean(binding.require_decision)
    byId('human-input-on-reject').value = binding.on_reject ?? 'continue'
    byId('human-input-timeout').value = binding.deadline?.after_ms ?? ''
    byId('human-input-on-timeout').value = binding.deadline?.action ?? 'cancel'
    syncDeadline()
    state.fields = (binding.fields ?? []).map(field => ({
      key: field.key,
      label: field.label,
      field_type: field.field_type ?? 'text',
      required: Boolean(field.required),
      default_value: field.default_value ?? '',
      options: [...(field.options ?? [])],
    }))
    renderFieldBuilder()
  }

  function readInspector() {
    const timeout = byId('human-input-timeout')?.value
    return {
      title: byId('human-input-title')?.value.trim() || 'Human review',
      instructions: byId('human-input-instructions')?.value.trim() || 'Review {{input}}',
      require_decision: Boolean(byId('human-input-require-decision')?.checked),
      on_reject: byId('human-input-on-reject')?.value || 'continue',
      ...(timeout ? { deadline: { after_ms: Number(timeout), action: byId('human-input-on-timeout').value } } : {}),
      fields: state.fields.map(field => {
        const next = {
          key: field.key.trim(),
          label: field.label.trim(),
          field_type: field.field_type,
          required: Boolean(field.required),
        }
        if (field.default_value !== '' && field.default_value !== undefined && field.default_value !== null) {
          next.default_value = field.field_type === 'boolean'
            ? field.default_value === true || field.default_value === 'true'
            : field.default_value
        }
        if (field.field_type === 'select') {
          next.options = (field.options ?? []).map(item => String(item).trim()).filter(Boolean)
        }
        return next
      }),
    }
  }

  function renderFieldBuilder() {
    const host = byId('human-input-field-list')
    if (!host) return
    host.replaceChildren()
    state.fields.forEach((field, index) => {
      const card = document.createElement('article')
      card.className = 'human-input-field-card'
      card.innerHTML = ''
      const key = labeledInput('Key', field.key, value => { field.key = value })
      const label = labeledInput('Label', field.label, value => { field.label = value })
      const typeLabel = document.createElement('label')
      typeLabel.textContent = 'Type'
      const type = document.createElement('select')
      for (const value of ['text', 'textarea', 'select', 'boolean', 'number', 'date', 'email', 'time']) {
        const option = document.createElement('option')
        option.value = value
        option.textContent = value
        type.append(option)
      }
      type.value = field.field_type
      type.onchange = () => {
        field.field_type = type.value
        if (field.field_type === 'select' && !(field.options ?? []).length) field.options = ['option-a', 'option-b']
        renderFieldBuilder()
      }
      typeLabel.append(type)
      const requiredLabel = document.createElement('label')
      requiredLabel.className = 'checkbox-row'
      const required = document.createElement('input')
      required.type = 'checkbox'
      required.checked = Boolean(field.required)
      required.onchange = () => { field.required = required.checked }
      requiredLabel.append(required, document.createTextNode(' Required'))
      const defaults = labeledInput('Default', field.default_value ?? '', value => { field.default_value = value })
      card.append(key, label, typeLabel, requiredLabel, defaults)
      if (field.field_type === 'select') {
        const options = labeledInput('Options (comma separated)', (field.options ?? []).join(', '), value => {
          field.options = value.split(',').map(item => item.trim()).filter(Boolean)
        })
        card.append(options)
      }
      const remove = document.createElement('button')
      remove.type = 'button'
      remove.textContent = 'Remove field'
      remove.onclick = () => {
        state.fields.splice(index, 1)
        renderFieldBuilder()
      }
      card.append(remove)
      host.append(card)
    })
  }

  function labeledInput(title, value, onChange) {
    const label = document.createElement('label')
    label.textContent = title
    const input = document.createElement('input')
    input.value = value ?? ''
    input.onchange = () => onChange(input.value)
    label.append(input)
    return label
  }

  async function refreshTasks() {
    try {
      state.tasks = await request(scoped('/api/human-tasks?status=pending'), undefined, 'GET')
    } catch {
      state.tasks = []
    }
    renderInbox()
    renderRun(getRun?.())
    return state.tasks
  }

  function pendingForRun(run) {
    if (!run) return state.tasks
    return state.tasks.filter(task => task.run_id === run.id)
  }

  function renderInbox() {
    const host = byId('human-tasks-inbox-list')
    if (!host) return
    if (!state.tasks.length) {
      host.replaceChildren()
      const empty = document.createElement('li')
      empty.className = 'approvals-empty'
      empty.textContent = 'No pending human input forms.'
      host.append(empty)
      return
    }
    syncCards(host, state.tasks, 'inbox')
  }

  // Shows a card for each of these tasks and leaves a card that is already there as it is.
  // Every run event used to rebuild the forms, wiping what somebody was typing in one.
  function syncCards(host, tasks, hostKind) {
    const wanted = new Set(tasks.map(task => String(task.id)))
    const shown = new Set()
    for (const child of [...host.children]) {
      const id = child.dataset?.taskId
      if (id && wanted.has(id) && !shown.has(id)) shown.add(id)
      else child.remove()
    }
    for (const task of tasks) {
      if (!shown.has(String(task.id))) host.append(formCard(task, hostKind))
    }
  }

  function renderRun(run) {
    for (const id of ['human-input-form-inspector', 'human-input-form-chat', 'human-input-form-output']) {
      const host = byId(id)
      if (!host) continue
      const tasks = pendingForRun(run)
      host.hidden = tasks.length === 0
      syncCards(host, tasks, id)
    }
  }

  function renderReplay(step) {
    const host = byId('human-input-form-replay')
    if (!host) return
    host.replaceChildren()
    const output = step?.output_preview
    const visible = step?.node_kind === 'human_input' && output && typeof output === 'object'
    host.hidden = !visible
    if (!visible) return
    const card = document.createElement('article')
    card.className = 'human-input-form-card'
    const title = document.createElement('strong')
    title.textContent = `Human input · ${step.node_id}`
    const body = document.createElement('pre')
    body.textContent = JSON.stringify(output, null, 2)
    card.append(title, body)
    host.append(card)
  }

  function formCard(task, hostKind) {
    const card = document.createElement('article')
    card.className = 'human-input-form-card'
    card.dataset.taskId = task.id
    card.dataset.nodeId = task.node_id
    const title = document.createElement('strong')
    title.textContent = task.title || 'Human review'
    const meta = document.createElement('p')
    meta.textContent = `${task.workflow_id} · run #${task.run_id} · ${task.node_id}`
    const instructions = document.createElement('p')
    instructions.className = 'human-input-instructions'
    instructions.textContent = task.instructions || ''
    card.append(title, meta, instructions)
    if (Number.isSafeInteger(task.expires_at)) {
      const deadline = document.createElement('p')
      deadline.textContent = `Respond by ${new Date(task.expires_at).toLocaleString()}`
      card.append(deadline)
    }
    const values = {}
    for (const field of task.fields ?? []) {
      const label = document.createElement('label')
      label.textContent = `${field.label}${field.required ? ' *' : ''}`
      let control
      if (field.field_type === 'textarea') {
        control = document.createElement('textarea')
        control.rows = 3
        control.value = field.default_value ?? ''
      } else if (field.field_type === 'select') {
        control = document.createElement('select')
        for (const optionValue of field.options ?? []) {
          const option = document.createElement('option')
          option.value = optionValue
          option.textContent = optionValue
          control.append(option)
        }
        if (field.default_value) control.value = field.default_value
      } else if (field.field_type === 'boolean') {
        control = document.createElement('input')
        control.type = 'checkbox'
        control.checked = field.default_value === true || field.default_value === 'true'
        label.className = 'checkbox-row'
      } else {
        control = document.createElement('input')
        // The browser's own number, date and address fields; the server checks again.
        if (['number', 'date', 'email', 'time'].includes(field.field_type)) control.type = field.field_type
        if (field.field_type === 'number') control.step = 'any'
        if (field.field_type === 'time') control.step = '1'
        control.value = field.default_value ?? ''
      }
      control.dataset.fieldKey = field.key
      control.dataset.fieldType = field.field_type
      if (field.field_type === 'boolean') label.prepend(control)
      else label.append(control)
      card.append(label)
      values[field.key] = control
    }
    const comment = document.createElement('textarea')
    comment.rows = 2
    comment.placeholder = 'Optional comment'
    comment.setAttribute('aria-label', `Comment for ${task.node_id}`)
    card.append(comment)
    const actions = document.createElement('div')
    actions.className = 'human-input-actions'
    const collect = () => {
      const payload = {}
      for (const [key, control] of Object.entries(values)) {
        payload[key] = control.dataset.fieldType === 'boolean' ? control.checked : control.value
      }
      return payload
    }
    const submit = async (decision) => {
      try {
        await request(`/api/human-tasks/${encodeURIComponent(task.id)}/respond`, {
          decision,
          values: collect(),
          comment: comment.value.trim() || undefined,
        })
        message?.(`Submitted ${decision} for ${task.node_id}.`)
        await refreshTasks()
        if (watchRun) await watchRun(task.run_id)
      } catch (error) {
        message?.(error.message, true)
      }
    }
    if (task.require_decision) {
      const approve = document.createElement('button')
      approve.type = 'button'
      approve.className = 'primary'
      approve.textContent = 'Approve'
      approve.onclick = () => submit('approve')
      const reject = document.createElement('button')
      reject.type = 'button'
      reject.textContent = 'Reject'
      reject.onclick = () => submit('reject')
      actions.append(approve, reject)
    }
    const send = document.createElement('button')
    send.type = 'button'
    send.className = task.require_decision ? '' : 'primary'
    send.textContent = 'Submit'
    send.onclick = () => submit('submit')
    actions.append(send)
    const jump = document.createElement('button')
    jump.type = 'button'
    jump.textContent = 'Jump to Node'
    jump.onclick = () => selectNode?.(task.node_id)
    actions.append(jump)
    card.append(actions)
    card.dataset.host = hostKind
    return card
  }

  async function openTaskForNode(nodeId) {
    await refreshTasks()
    const task = state.tasks.find(item => item.node_id === nodeId)
    if (!task) return null
    state.active = task
    selectNode?.(nodeId)
    renderRun(getRun?.())
    byId('human-input-form-inspector')?.scrollIntoView({ block: 'nearest' })
    return task
  }

  byId('human-input-add-field')?.addEventListener('click', () => {
    state.fields.push(defaultField(state.fields.length))
    renderFieldBuilder()
  })
  byId('human-input-require-decision')?.addEventListener('change', syncDeadline)
  byId('human-input-timeout')?.addEventListener('input', syncDeadline)

  return {
    defaultBinding,
    badges,
    fillInspector,
    readInspector,
    refreshTasks,
    renderRun,
    renderReplay,
    openTaskForNode,
    pendingTasks: () => state.tasks,
  }
}
