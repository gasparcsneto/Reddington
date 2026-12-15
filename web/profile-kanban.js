const byId = id => document.getElementById(`kanban-${id}`)
const states = { todo: 'To do', in_progress: 'In progress', done: 'Done', cancelled: 'Cancelled' }
const eventLabels = {
  create_board: 'Board created', create_card: 'Card created', rename_card: 'Card renamed',
  add_dependency: 'Prerequisite added', remove_dependency: 'Prerequisite removed',
  start: 'Card started', pause: 'Card paused', complete: 'Card completed', cancel: 'Card cancelled',
}

function keyInput(id) {
  const key = byId(id).value.trim()
  if (!/^[a-zA-Z0-9_-]{1,64}$/.test(key)) {
    throw new Error('Use letters, numbers, underscores or hyphens for the key.')
  }
  return key
}

function titleInput(id) {
  const title = byId(id).value
  if (!title.trim() || new TextEncoder().encode(title).length > 160) {
    throw new Error('Enter a title of up to 160 UTF-8 bytes.')
  }
  return title
}

function pageUrl(path, cursors) {
  const after = cursors.at(-1)
  return `${path}?limit=10${after == null ? '' : `&after=${encodeURIComponent(after)}`}`
}

function entry(text, handler) {
  const item = document.createElement('li')
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = text
  button.onclick = handler
  item.append(button)
  return { item, button }
}

export function profileKanban(request) {
  const panel = document.getElementById('profile-kanban')
  let current

  function selected(view) {
    return view.snapshot?.cards.find(card => card.id === view.cardId)
  }

  function controls(view) {
    const { busy, stale, page, snapshot, review, editing } = view
    const card = selected(view)
    const todo = card?.state === 'todo'
    const active = card?.state === 'in_progress'
    const locked = busy || stale
    byId('board').hidden = !snapshot
    byId('card-detail').hidden = !card
    byId('card-controls').hidden = Boolean(review || editing)
    byId('review').hidden = !review
    byId('rename-form').hidden = !editing
    byId('rename').hidden = !todo
    byId('start').hidden = !todo
    byId('pause').hidden = !active
    byId('complete').hidden = !active
    byId('cancel').hidden = !(todo || active)
    for (const id of ['rename', 'pause', 'complete', 'cancel', 'link-fields', 'card-fields', 'rename-fields', 'confirm']) {
      byId(id).disabled = locked
    }
    byId('start').disabled = locked || Boolean(card?.blocked)
    for (const id of ['boards-prev', 'boards-next', 'boards-refresh', 'board-fields', 'refresh', 'events-prev', 'events-next', 'review-back']) {
      byId(id).disabled = busy
    }
    for (const button of byId('linked').querySelectorAll('button')) button.disabled = locked
    byId('boards-prev').hidden = view.boardPages.length < 2
    byId('boards-next').hidden = page?.next_after == null
    byId('events-prev').hidden = view.eventPages.length < 2
    byId('events-next').hidden = snapshot?.next_after == null

    for (const button of byId('boards').querySelectorAll('button')) {
      button.disabled = busy
      button.setAttribute('aria-current', String(button.dataset.key === snapshot?.board.key))
    }
    for (const state of Object.keys(states)) {
      for (const button of byId(state).querySelectorAll('button')) {
        button.disabled = busy
        button.setAttribute('aria-current', String(Number(button.dataset.card) === card?.id))
      }
    }
  }

  function run(operation) {
    return async () => {
      const view = current
      if (!view || view.busy) return
      let focus
      view.busy = true
      byId('status').textContent = ''
      controls(view)
      try {
        focus = await operation(view)
      } catch (error) {
        if (current === view) byId('status').textContent = error.message
      } finally {
        if (current === view) {
          view.busy = false
          controls(view)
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

  function clearSelection(view) {
    view.cardId = undefined
    view.review = undefined
    view.editing = false
    byId('rename-form').reset()
    byId('review-context').textContent = ''
  }

  function drawCard(view) {
    const card = selected(view)
    const list = byId('linked')
    const field = byId('prerequisite')
    list.replaceChildren()
    field.replaceChildren()
    byId('selected-title').textContent = card?.title ?? ''
    byId('card-meta').textContent = card
      ? `${states[card.state]}${card.blocked ? ' · Blocked' : ''} · ${card.key}` : ''
    if (!card) return

    const cards = new Map(view.snapshot.cards.map(item => [item.id, item]))
    const linked = new Set(view.snapshot.dependencies.filter(edge => edge.card === card.id).map(edge => edge.requires))
    const todo = card.state === 'todo'
    for (const id of linked) {
      const prerequisite = cards.get(id)
      if (!prerequisite) continue
      const item = document.createElement('li')
      item.append(`${prerequisite.title} · ${states[prerequisite.state]}`)
      if (todo) {
        const button = document.createElement('button')
        button.type = 'button'
        button.textContent = 'Remove'
        button.setAttribute('aria-label', `Remove prerequisite ${prerequisite.title}`)
        button.onclick = run(active => mutate(active, card.key, { command: 'remove_dependency', requires: prerequisite.key }))
        item.append(button)
      }
      list.append(item)
    }
    byId('dependencies').hidden = !linked.size
    const options = view.snapshot.cards.filter(item => item.id !== card.id && !linked.has(item.id) && item.state !== 'cancelled')
    if (options.length) {
      const placeholder = new Option('Select a card', '', true, true)
      placeholder.disabled = true
      field.replaceChildren(placeholder, ...options.map(item => new Option(`${item.title} · ${item.key}`, item.key)))
    }
    byId('link-form').hidden = !todo || !options.length
  }

  async function loadBoards(view, cursors) {
    const page = await get(view, pageUrl(view.path, cursors))
    if (current !== view) return
    view.page = page
    view.boardPages = cursors
    byId('boards').replaceChildren(...page.boards.map(board => {
      const { item, button } = entry(board.title, run(async active => {
        await loadBoard(active, board.key)
        return byId('heading')
      }))
      button.dataset.key = board.key
      return item
    }))
    if (!page.boards.length) byId('status').textContent = 'No Kanban boards on this page.'
  }

  function drawBoard(view) {
    const { board, cards, events } = view.snapshot
    byId('heading').textContent = board.title
    byId('revision').textContent = `Revision ${board.revision} · ${board.key}`
    const columns = Object.fromEntries(Object.keys(states).map(state => [state, []]))
    for (const card of cards) {
      const { item, button } = entry(card.title, () => {
        if (current !== view || view.busy) return
        clearSelection(view)
        view.cardId = card.id
        drawCard(view)
        controls(view)
        byId('selected-title').focus()
      })
      button.dataset.card = card.id
      if (card.blocked) {
        const status = document.createElement('span')
        status.textContent = 'Blocked'
        button.append(status)
      }
      columns[card.state].push(item)
    }
    for (const [state, items] of Object.entries(columns)) byId(state).replaceChildren(...items)

    const titles = new Map(cards.map(card => [card.id, card.title]))
    byId('events').replaceChildren(...events.map(event => {
      const item = document.createElement('li')
      const title = titles.get(event.card)
      const related = titles.get(event.related)
      const time = document.createElement('time')
      const date = new Date(event.recorded_ms)
      time.dateTime = date.toISOString()
      time.textContent = date.toLocaleString()
      item.append(`Revision ${event.revision} · ${eventLabels[event.command]}`,
        title ? ` · ${title}` : '', related ? ` · ${related}` : '', ' · ', time)
      return item
    }))
    drawCard(view)
  }

  async function loadBoard(view, key, cursors = [null]) {
    const snapshot = await get(view, pageUrl(`${view.path}/${encodeURIComponent(key)}`, cursors))
    if (current !== view) return
    if (view.snapshot?.board.key !== key) {
      clearSelection(view)
      byId('history').open = false
      byId('create-card').open = false
      byId('card-form').reset()
    }
    view.snapshot = snapshot
    view.eventPages = cursors
    view.stale = false
    view.review = undefined
    view.editing = false
    drawBoard(view)
  }

  async function mutate(view, card, change, { revision = view.snapshot.board.revision, onSaved } = {}) {
    if (view.stale) throw new Error('Refresh the board before making changes.')
    const key = view.snapshot.board.key
    try {
      await post(view, `${view.path}/${encodeURIComponent(key)}/commands`, { expected_revision: revision, card, change })
    } catch (error) {
      if (current !== view) return
      if (!error.cause || error.cause.error === 'storage') {
        view.stale = true
        throw new Error('The update could not be confirmed. Refresh the board before making changes.')
      }
      if (error.cause.error !== 'conflict') throw error
      view.stale = true
      await loadBoard(view, key)
      if (current !== view) return
      if (view.snapshot.board.revision === revision) throw error
      byId('status').textContent = 'Board changed. Review the latest revision before trying again.'
      return selected(view) ? byId('selected-title') : byId('heading')
    }
    if (current !== view) return
    view.stale = true
    try {
      await loadBoard(view, key)
    } catch {
      if (current === view) byId('status').textContent = 'Change saved. Refresh the board to load the new revision.'
      return byId('refresh')
    }
    if (current !== view) return
    byId('status').textContent = `${eventLabels[change.command]}.`
    onSaved?.()
    return selected(view) ? byId('selected-title') : byId('heading')
  }

  const setSubmit = (id, operation) => {
    byId(id).onsubmit = event => {
      event.preventDefault()
      return run(operation)()
    }
  }

  panel.ontoggle = run(async view => {
    if (panel.open && !view.page) await loadBoards(view, [null])
  })
  byId('boards-refresh').onclick = run(view => loadBoards(view, [null]))
  byId('boards-prev').onclick = run(async view => {
    await loadBoards(view, view.boardPages.slice(0, -1))
    return byId('boards').querySelector('button') ?? byId('boards-refresh')
  })
  byId('boards-next').onclick = run(async view => {
    await loadBoards(view, [...view.boardPages, view.page.next_after])
    return byId('boards').querySelector('button') ?? byId('boards-refresh')
  })
  byId('refresh').onclick = run(async view => {
    await loadBoard(view, view.snapshot.board.key)
    return byId('refresh')
  })
  byId('events-prev').onclick = run(async view => {
    await loadBoard(view, view.snapshot.board.key, view.eventPages.slice(0, -1))
    return byId('history').querySelector('summary')
  })
  byId('events-next').onclick = run(async view => {
    await loadBoard(view, view.snapshot.board.key, [...view.eventPages, view.snapshot.next_after])
    return byId('history').querySelector('summary')
  })

  setSubmit('board-form', async view => {
    const draft = { key: keyInput('board-key'), title: titleInput('board-title') }
    const board = await post(view, view.path, draft)
    if (current !== view) return
    byId('board-form').reset()
    byId('create-board').open = false
    try {
      await loadBoards(view, [null])
      if (current === view) await loadBoard(view, board.key)
    } catch {
      if (current === view) byId('status').textContent = 'Board created. Refresh boards to open it.'
      return byId('boards-refresh')
    }
    if (current === view) byId('status').textContent = 'Board created.'
    return byId('heading')
  })
  setSubmit('card-form', async view => {
    const key = keyInput('card-key')
    return mutate(view, key, { command: 'create_card', title: titleInput('card-title') }, {
      onSaved() {
        const card = view.snapshot.cards.find(item => item.key === key)
        byId('card-form').reset()
        byId('create-card').open = false
        clearSelection(view)
        view.cardId = card?.id
        drawCard(view)
      },
    })
  })
  setSubmit('link-form', view => mutate(view, selected(view).key,
    { command: 'add_dependency', requires: byId('prerequisite').value }))
  setSubmit('rename-form', view => mutate(view, selected(view).key,
    { command: 'rename_card', title: titleInput('rename-title') }))
  byId('rename').onclick = () => {
    current.editing = true
    byId('rename-title').value = selected(current).title
    controls(current)
    byId('rename-title').focus()
  }
  byId('rename-back').onclick = () => {
    current.editing = false
    controls(current)
    byId('rename').focus()
  }
  for (const command of ['start', 'pause']) {
    byId(command).onclick = run(view => mutate(view, selected(view).key, { command }))
  }
  for (const command of ['complete', 'cancel']) {
    byId(command).onclick = () => {
      const card = selected(current)
      const revision = current.snapshot.board.revision
      current.review = { card: card.key, command, revision }
      byId('review-title').textContent = command === 'complete' ? 'Confirm card completion' : 'Confirm card cancellation'
      byId('review-context').textContent = `${card.title} · Revision ${revision}`
      byId('confirm').textContent = command === 'complete' ? 'Complete card' : 'Cancel card'
      controls(current)
      byId('confirm').focus()
    }
  }
  byId('review-back').onclick = () => {
    const { command } = current.review
    current.review = undefined
    controls(current)
    byId(command).focus()
  }
  byId('confirm').onclick = run(view => {
    const { card, command, revision } = view.review
    view.review = undefined
    return mutate(view, card, { command, confirmed: true }, { revision })
  })

  function reset() {
    current?.controller.abort()
    current = undefined
    panel.hidden = true
    panel.open = false
    byId('board').hidden = true
    byId('card-detail').hidden = true
    for (const id of ['create-board', 'create-card', 'history']) byId(id).open = false
    for (const id of ['board-form', 'card-form', 'rename-form']) byId(id).reset()
    for (const id of ['status', 'boards', 'heading', 'revision', 'selected-title', 'card-meta',
      'linked', 'prerequisite', 'events', 'review-context', ...Object.keys(states)]) byId(id).replaceChildren()
  }

  return {
    attach(profile) {
      reset()
      current = {
        path: `/api/agents/${encodeURIComponent(profile)}/kanban/boards`,
        controller: new AbortController(),
        boardPages: [null],
        eventPages: [null],
      }
      panel.hidden = false
      controls(current)
    },
    reset,
  }
}
