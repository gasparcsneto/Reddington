const byId = id => document.getElementById(`goal-${id}`)
const labels = {
  draft: 'Draft', active: 'Active', paused: 'Paused', completed: 'Completed', cancelled: 'Cancelled',
}
const commands = {
  create: 'Created', activate: 'Activated', pause: 'Paused', revise: 'Definition edited',
  complete: 'Completed', cancel: 'Cancelled',
}

function definition(prefix) {
  const title = byId(`${prefix}-title`).value
  const criteria = byId(`${prefix}-criteria`).value
  const utf8 = new TextEncoder()
  if (!title.trim() || utf8.encode(title).length > 160) {
    throw new Error('Enter a goal title of up to 160 UTF-8 bytes.')
  }
  if (!criteria.trim() || utf8.encode(criteria).length > 2048) {
    throw new Error('Enter completion criteria of up to 2,048 UTF-8 bytes.')
  }
  return { title, criteria }
}

function pageUrl(path, after) {
  return `${path}?limit=10${after == null ? '' : `&after=${encodeURIComponent(after)}`}`
}

export function profileGoals(request) {
  const panel = document.getElementById('profile-goals')
  let current

  function render(view) {
    const { busy, goal, review, editing, listCursors, page, eventCursors, history } = view
    const state = goal?.state
    const editable = state === 'draft' || state === 'paused'
    const active = state === 'active'
    byId('detail').hidden = !goal
    byId('title').textContent = goal?.title ?? ''
    byId('meta').textContent = goal ? `${labels[state]} · Revision ${goal.revision} · ${goal.key}` : ''
    byId('criteria').textContent = goal?.criteria ?? ''
    byId('definition').hidden = Boolean(review)
    byId('revise').hidden = !editable
    byId('activate').hidden = !editable
    byId('pause').hidden = !active
    byId('complete').hidden = !active
    byId('cancel').hidden = !(editable || active)
    for (const id of ['revise', 'activate', 'pause', 'complete', 'cancel']) {
      byId(id).disabled = busy || Boolean(review || editing)
    }
    byId('edit').hidden = !editing
    byId('review').hidden = !review
    byId('review-title').textContent = review?.command === 'complete' ? 'Confirm completion' : 'Confirm cancellation'
    byId('review-context').textContent = review
      ? `Revision ${review.revision}${review.command === 'complete' ? `\n${goal.criteria}` : ''}` : ''
    byId('review-confirm').textContent = review?.command === 'complete' ? 'Complete goal' : 'Cancel goal'
    for (const id of ['create-fields', 'edit-fields', 'review-confirm', 'review-back', 'refresh',
      'prev', 'next', 'events-prev', 'events-next']) {
      byId(id).disabled = busy
    }
    byId('prev').hidden = listCursors.length === 1
    byId('next').hidden = page?.next_after == null
    byId('events-prev').hidden = eventCursors.length === 1
    byId('events-next').hidden = history?.next_after == null
    for (const button of byId('list').querySelectorAll('button')) {
      button.disabled = busy
      button.setAttribute('aria-current', String(button.dataset.key === goal?.key))
    }
  }

  function run(operation) {
    return async () => {
      const view = current
      if (!view || view.busy) return
      let focus
      view.busy = true
      byId('status').textContent = ''
      render(view)
      try {
        focus = await operation(view)
      } catch (error) {
        if (current === view) byId('status').textContent = error.message
      } finally {
        if (current === view) {
          view.busy = false
          render(view)
          focus?.focus()
        }
      }
    }
  }

  function get(view, path) {
    return request(path, undefined, 'GET', view.controller.signal)
  }

  function post(view, path, data) {
    return request(path, data, 'POST', view.controller.signal)
  }

  function drawList(view) {
    const items = (view.page?.goals ?? []).map(goal => {
      const item = document.createElement('li')
      const button = document.createElement('button')
      button.type = 'button'
      button.dataset.key = goal.key
      button.textContent = `${goal.title} · ${labels[goal.state]}`
      button.onclick = run(async active => {
        await loadGoal(active, goal.key)
        return byId('title')
      })
      item.append(button)
      return item
    })
    byId('list').replaceChildren(...items)
  }

  async function loadList(view, cursors) {
    const page = await get(view, pageUrl(view.path, cursors.at(-1)))
    if (current !== view) return
    view.page = page
    view.listCursors = cursors
    drawList(view)
    if (!page.goals.length) byId('status').textContent = 'No goals on this page.'
  }

  function showHistory(view, history, cursors) {
    const goal = history.goal
    view.goal = goal
    view.history = history
    view.eventCursors = cursors
    view.review = null
    view.editing = false
    if (view.page?.goals.some(item => item.key === goal.key)) {
      view.page.goals = view.page.goals.map(item => item.key === goal.key ? goal : item)
      drawList(view)
    }
    const items = history.events.map(event => {
      const item = document.createElement('li')
      const time = document.createElement('time')
      const date = new Date(event.recorded_ms)
      time.dateTime = date.toISOString()
      time.textContent = date.toLocaleString()
      item.append(`Revision ${event.revision} · ${commands[event.command]} · `, time)
      return item
    })
    byId('events').replaceChildren(...items)
  }

  async function loadGoal(view, key, cursors = [null]) {
    const history = await get(view, pageUrl(`${view.path}/${encodeURIComponent(key)}/events`, cursors.at(-1)))
    if (current === view) showHistory(view, history, cursors)
  }

  async function change(view, change, revision = view.goal.revision) {
    const key = view.goal.key
    const path = `${view.path}/${encodeURIComponent(key)}/commands`
    let goal
    try {
      goal = await post(view, path, { expected_revision: revision, change })
    } catch (error) {
      if (current !== view || error.cause?.error !== 'conflict') throw error
      await loadGoal(view, key)
      if (current === view) byId('status').textContent = 'Goal changed. Review the latest revision before trying again.'
      return byId('title')
    }
    if (current !== view) return
    showHistory(view, { goal, events: [], next_after: null }, [null])
    byId('status').textContent = `Goal ${commands[change.command].toLowerCase()}.`
    try {
      await loadGoal(view, key)
    } catch {
      if (current === view) byId('status').textContent = 'Goal saved. Refresh goals to load its history.'
    }
    return byId('title')
  }

  panel.ontoggle = run(async view => {
    if (panel.open && !view.page) await loadList(view, [null])
  })
  byId('refresh').onclick = run(async view => {
    await loadList(view, [null])
    if (current === view && view.goal) await loadGoal(view, view.goal.key)
    return byId('refresh')
  })
  for (const [id, direction] of [['prev', -1], ['next', 1]]) {
    byId(id).onclick = run(async view => {
      await loadList(view, direction < 0 ? view.listCursors.slice(0, -1)
        : [...view.listCursors, view.page.next_after])
      return byId('list').querySelector('button') ?? byId('refresh')
    })
  }
  for (const [id, direction] of [['events-prev', -1], ['events-next', 1]]) {
    byId(id).onclick = run(async view => {
      await loadGoal(view, view.goal.key, direction < 0 ? view.eventCursors.slice(0, -1)
        : [...view.eventCursors, view.history.next_after])
      return byId('history').querySelector('summary')
    })
  }
  byId('create-form').onsubmit = event => {
    event.preventDefault()
    return run(async view => {
      const key = byId('new-key').value.trim()
      if (!/^[a-zA-Z0-9_-]{1,64}$/.test(key)) throw new Error('Use letters, numbers, underscores or hyphens for the key.')
      const goal = await post(view, view.path, { key, definition: definition('new') })
      if (current !== view) return
      event.target.reset()
      byId('create').open = false
      byId('history').open = false
      showHistory(view, { goal, events: [], next_after: null }, [null])
      byId('status').textContent = 'Goal created.'
      try {
        await loadList(view, [null])
        if (current === view) await loadGoal(view, goal.key)
      } catch {
        if (current === view) byId('status').textContent = 'Goal created. Refresh goals to load its history.'
      }
      return byId('title')
    })()
  }
  byId('activate').onclick = run(view => change(view, { command: 'activate' }))
  byId('pause').onclick = run(view => change(view, { command: 'pause' }))
  byId('revise').onclick = () => {
    current.editing = true
    byId('edit-title').value = current.goal.title
    byId('edit-criteria').value = current.goal.criteria
    render(current)
    byId('edit-title').focus()
  }
  byId('edit-back').onclick = () => {
    current.editing = false
    render(current)
    byId('revise').focus()
  }
  byId('edit').onsubmit = event => {
    event.preventDefault()
    return run(view => change(view, { command: 'revise', ...definition('edit') }))()
  }
  for (const command of ['complete', 'cancel']) {
    byId(command).onclick = () => {
      current.review = { command, revision: current.goal.revision }
      render(current)
      byId('review-confirm').focus()
    }
  }
  byId('review-back').onclick = () => {
    const { command } = current.review
    current.review = null
    render(current)
    byId(command).focus()
  }
  byId('review-confirm').onclick = run(view => {
    const { command, revision } = view.review
    view.review = null
    return change(view, command === 'complete' ? { command, confirmed: true } : { command }, revision)
  })

  function reset() {
    current?.controller.abort()
    current = undefined
    panel.open = false
    panel.hidden = true
    byId('create').open = false
    byId('history').open = false
    byId('detail').hidden = true
    byId('create-form').reset()
    byId('edit').reset()
    for (const id of ['list', 'title', 'meta', 'criteria', 'events', 'status', 'review-context']) {
      byId(id).replaceChildren()
    }
  }

  return {
    attach(profile) {
      reset()
      current = {
        path: `/api/agents/${encodeURIComponent(profile)}/goals`, controller: new AbortController(),
        busy: false, listCursors: [null], eventCursors: [null],
      }
      panel.hidden = false
      render(current)
    },
    reset,
  }
}
