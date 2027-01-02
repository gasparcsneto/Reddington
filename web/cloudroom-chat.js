import { keptTexts } from './chat-kept.js'
import { chatPersona } from './chat-persona.js'
import { chatSnippets } from './chat-snippets.js'
import { dispatchReceipts } from './dispatch-receipts.js'
import { runAnnotationButton } from './run-annotations.js'
import { waitWebhookButton } from './wait-webhook.js'
import { partialRunButton } from './partial-run.js'
import { runDiagnosticButton } from './run-diagnostics.js'

const byId = (id) => document.getElementById(id)

export function cloudroomChat({ request, apiFetch, scoped, message, getWorkflowId, getProviders, onTraceNode, onOpenWorkflow, onOpenRun, inspectRun, observeRun, streams }) {
  const state = {
    sessions: [],
    activeId: null,
    detail: null,
    query: '',
    collapsed: false,
    streaming: null,
    // Harnesses this server defines, and what the active thread's harness is set to.
    harnesses: null,
    harness: null,
    compactDraft: null,
  }

  const personaDialog = chatPersona({ request, scoped, onSaved: refresh })
  let sharing = null
  chatSnippets({ box: byId('cloudroom-prompt'), list: byId('cloudroom-snippets'), request, scoped, message })
  const kept = keptTexts({ box: byId('cloudroom-prompt'), openPlace, redraw: () => renderMessages(), message })
  let refreshes = 0
  let listedIn = null

  // What is open now: a thread, in a workspace.
  function openPlace() {
    return { thread: state.activeId, workspace: scoped('/') }
  }

  function sessions() {
    return state.sessions
  }

  function active() {
    return state.detail
  }

  function currentSession() {
    return state.detail?.session ?? state.detail
  }

  // What a thread can talk to: models, and harnesses this server defines.
  function chatProviders() {
    const defined = new Set((state.harnesses ?? []).filter(item => item.available).map(item => item.id))
    return (getProviders?.() ?? []).filter(item => item.kind !== 'acp' || defined.has(item.harness))
  }

  function defaultProvider() {
    return chatProviders().find(item => item.kind !== 'acp')?.id ?? 'llama-local'
  }

  function isHarness(session) {
    const provider = chatProviders().find(item => item.id === session?.provider_id)
    return session?.mode === 'direct_model' && provider?.kind === 'acp'
  }

  // Also one this server no longer defines, which no longer answers but was told.
  function toldToAHarness(session) {
    const provider = (getProviders?.() ?? []).find(item => item.id === session?.provider_id)
    return session?.mode === 'direct_model' && provider?.kind === 'acp'
  }

  // Only a local model is asked for a thread's name: the server refuses any other.
  function asksLocalModel(session) {
    const id = session?.provider_id || 'llama-local'
    return !isHarness(session) && chatProviders().find(item => item.id === id)?.locality === 'local'
  }

  async function refresh() {
    // Overtaken by a later one (another thread was opened), it draws nothing:
    // what it read may be of the thread that was open before.
    const mine = ++refreshes
    // The thread that was open stays in the workspace that was left.
    if (listedIn !== null && listedIn !== scoped('/')) {
      state.activeId = null
      state.detail = null
    }
    listedIn = scoped('/')
    const query = state.query ? `&q=${encodeURIComponent(state.query)}` : ''
    const listed = await request(scoped(`/api/chat/sessions?x=1${query}`), undefined, 'GET')
    if (mine !== refreshes) return state.detail
    state.sessions = listed.sessions ?? []
    // A search narrows the list. The open conversation stays open even when
    // it is not among the matches: it used to be swapped for the first match
    // while the person was still typing.
    const listedActive = state.sessions.some(item => item.id === state.activeId)
    if (state.activeId && !listedActive && !state.query) {
      state.activeId = state.sessions[0]?.id ?? null
    }
    if (!state.activeId && state.sessions[0]) state.activeId = state.sessions[0].id
    if (state.activeId) {
      const opened = state.activeId
      const detail = await request(`/api/chat/sessions/${opened}`, undefined, 'GET').catch(error => {
        if (mine !== refreshes) return null
        // Open, filtered out of the list and gone: fall back to a match.
        if (listedActive) throw error
        state.activeId = state.sessions[0]?.id ?? null
        return state.activeId ? request(`/api/chat/sessions/${state.activeId}`, undefined, 'GET') : null
      })
      if (mine !== refreshes) return state.detail
      state.detail = detail
    } else {
      state.detail = null
    }
    if (state.harnesses === null) {
      const listed = await request('/api/harnesses', undefined, 'GET').catch(() => null)
      state.harnesses = listed?.harnesses ?? []
    }
    const harness = state.activeId
      ? await request(`/api/chat/sessions/${state.activeId}/harness`, undefined, 'GET').catch(() => null)
      : null
    if (mine !== refreshes) return state.detail
    state.harness = harness
    render()
    return state.detail
  }

  // A thread starts on the open workflow; one that was never saved has nothing
  // to run, so the thread starts on a model instead.
  async function openThread() {
    const workflowId = getWorkflowId?.()
    const path = scoped('/api/chat/sessions')
    const direct = { title: 'Untitled thread', mode: 'direct_model', provider_id: defaultProvider() }
    if (!workflowId) return request(path, direct)
    try {
      return await request(path, { title: 'Untitled thread', mode: 'workflow', workflow_id: workflowId })
    } catch {
      return request(path, direct)
    }
  }

  async function ensureSession() {
    await threadToSendTo()
    return state.detail
  }

  // The open thread, or a new one. Another may be open by the time this is
  // answered: what is sent goes to the one that is named here.
  async function threadToSendTo() {
    if (state.activeId) return state.activeId
    const place = openPlace()
    const created = await openThread()
    if (kept.isOpen(place)) state.activeId = created.id
    await refresh()
    return created.id
  }

  async function createThread() {
    const created = await openThread()
    state.activeId = created.id
    await refresh()
    message(`Opened thread ${created.title}.`)
  }

  async function selectThread(id) {
    state.activeId = id
    await refresh()
  }

  async function renameThread(id, title) {
    await request(`/api/chat/sessions/${id}`, { title }, 'PATCH')
    await refresh()
  }

  // One call to the thread's own model, only when asked for.
  async function suggestTitle(session, button) {
    button.disabled = true
    button.textContent = 'Naming…'
    try {
      await request(`/api/chat/sessions/${session.id}/title/suggest`, {}, 'POST')
      await refresh()
    } finally {
      button.disabled = false
      button.textContent = 'Suggest name'
    }
  }

  async function togglePin(session) {
    await request(`/api/chat/sessions/${session.id}`, { pinned: !session.pinned }, 'PATCH')
    await refresh()
  }

  async function deleteThread(id) {
    await request(`/api/chat/sessions/${id}`, undefined, 'DELETE')
    if (state.activeId === id) state.activeId = null
    await refresh()
  }

  async function patchActive(update) {
    const thread = await threadToSendTo()
    await request(`/api/chat/sessions/${thread}`, update, 'PATCH')
    await refresh()
  }

  function queueActive(harness = state.harness) {
    return Boolean(harness?.queue?.items?.length)
  }

  function syncSendButton() {
    const button = byId('cloudroom-send')
    if (!button) return
    const running = Boolean(state.streaming || state.harness?.background_stream)
    const waiting = queueActive()
    const exhausted = isHarness(currentSession()) && state.harness?.time_budget?.next_turn_seconds === 0
    button.textContent = running ? 'Stop' : waiting ? 'Queued prompts' : exhausted ? 'Time allowance exhausted' : 'Send Thread'
    button.disabled = document.body.dataset.role === 'viewer' || (!running && (waiting || exhausted))
    button.dataset.streaming = String(running)
    const enqueue = byId('cloudroom-queue')
    if (enqueue) {
      const local = state.streaming?.sessionId === state.activeId && isHarness(currentSession())
      enqueue.hidden = !(local || state.harness?.background_stream || waiting)
      enqueue.disabled = document.body.dataset.role === 'viewer' || exhausted
        || (state.harness?.queue?.used ?? 0) >= (state.harness?.queue?.capacity ?? 8)
    }
  }

  // A returning tab can tail the bounded live event window. The final
  // transcript and current permission cards remain authoritative.
  let followTimer = null
  let followThread = null
  let recent = null

  async function replayBackground(thread, latest) {
    const stream = latest.background_stream
    if (!stream || !latest.event_replay) {
      recent = null
      return
    }
    if (recent?.stream !== stream || recent.thread !== thread) {
      recent = { stream, thread, after: 0, text: '', gap: false }
    }
    const cursor = recent
    const query = new URLSearchParams({ stream_id: stream, after: String(cursor.after) })
    try {
      const page = await request(`/api/chat/sessions/${thread}/harness/events?${query}`, undefined, 'GET')
      if (recent !== cursor || state.activeId !== thread || state.harness?.background_stream !== stream || page.stream_id !== stream) return
      if (page.gap) {
        cursor.gap = true
        cursor.text = ''
      }
      for (const event of page.events ?? []) {
        if (event.sequence <= cursor.after || event.name !== 'token') continue
        cursor.text += event.data.delta ?? ''
      }
      cursor.after = page.next
      if (cursor.text.length > 65536) {
        cursor.text = cursor.text.slice(-65536)
        cursor.gap = true
      }
    } catch {
      // A turn may finish between the status and event request. The next
      // poll will retrieve its authoritative stored transcript.
    }
  }
  function scheduleBackgroundPoll() {
    if (followTimer !== null) {
      clearTimeout(followTimer)
      followTimer = null
    }
    const thread = state.activeId
    if (state.harness?.background_stream || queueActive()) followThread = thread
    if (followThread !== thread || (!state.harness?.running && !queueActive())) {
      followThread = null
      recent = null
      return
    }
    if (state.streaming?.sessionId === thread) return
    followTimer = setTimeout(async () => {
      followTimer = null
      try {
        const latest = await request(`/api/chat/sessions/${thread}/harness`, undefined, 'GET')
        if (state.activeId !== thread || state.streaming?.sessionId === thread) return
        const changedTurn = state.harness?.background_stream !== latest.background_stream
        state.harness = latest
        if (!latest.running || changedTurn) {
          if (!latest.running && !queueActive(latest)) followThread = null
          await refresh()
        } else {
          await replayBackground(thread, latest)
          if (state.activeId !== thread || state.streaming?.sessionId === thread) return
          fillModeControls()
          renderMessages()
          syncSendButton()
          scheduleBackgroundPoll()
        }
      } catch {
        // If this login is revoked, polling cannot keep it alive.
        // A subsequent explicit refresh can recover with a valid login.
        followThread = null
      }
    }, 1000)
  }

  function appendLive(role, content, keep = true) {
    const article = document.createElement('article')
    article.className = `cloudroom-message cloudroom-message-${role}`
    const heading = document.createElement('strong')
    heading.textContent = role
    const body = document.createElement('p')
    body.textContent = content
    article.append(heading, body)
    showLive(article, keep)
    return body
  }

  // Shows a node of the reply being streamed. The panel is redrawn whenever
  // the thread list is refreshed (a search, another thread opened): the
  // turn keeps its nodes so the redraw puts them back, and a node of a
  // thread that is not the open one is not drawn into the open one.
  function showLive(article, keep = true) {
    const turn = state.streaming
    if (turn && keep) turn.nodes.push(article)
    if (turn && turn.sessionId !== state.activeId) return
    const host = byId('cloudroom-messages')
    if (!host) return
    host.querySelector('.explorer-empty')?.remove()
    host.append(article)
    host.scrollTop = host.scrollHeight
  }

  async function send(content, attachments = [], { thread: named, onStart } = {}) {
    const text = String(content ?? '').trim()
    if (!text) throw new Error('Enter a chat message.')
    const thread = named ?? state.activeId ?? await threadToSendTo().catch(error => {
      error.unsent = true
      throw error
    })
    const path = `/api/chat/sessions/${thread}/messages`
    if (!streams) {
      const result = await request(path, { content: text, attachments }).catch(error => {
        throw Object.assign(error, { unsent: true, thread })
      })
      onStart?.()
      await refresh()
      return result
    }
    const shown = currentSession()
    const target = shown?.id === thread ? shown : state.sessions.find(item => item.id === thread)
    const background = isHarness(target)
    const workflow = target?.mode === 'workflow'
    const place = { thread, workspace: scoped('/') }
    const turn = streams.session()
    turn.sessionId = thread
    turn.nodes = []
    state.streaming = turn
    syncSendButton()
    let live = null
    let result = null
    let failure = null
    try {
      if (state.activeId === thread) renderMessages()
      await streams.events(`${path}/stream`, {
        payload: { content: text, attachments, ...(background ? { background: true } : {}) },
        signal: turn.signal,
        onEvent(name, data) {
          if (name === 'start') {
            onStart?.()
            turn.started(data.stream_id)
            appendLive('user', data.user.content, false)
            live = appendLive('assistant', '')
            live?.parentElement.setAttribute('data-streaming', 'true')
          }
          if (name === 'run' && live && workflow && data.run_id != null) {
            live.parentElement.append(diagnosticButton(data.run_id, place))
          }
          if (name === 'token' && live) {
            live.textContent += data.delta
            const host = byId('cloudroom-messages')
            if (host) host.scrollTop = host.scrollHeight
          }
          if (name === 'tool' && live) showTool(live.parentElement, data)
          if (name === 'permission') askLeave(data)
          if (name === 'permission_resolved') settleLeave(data)
          if (name === 'notice') appendLive('system', data.message)
          if (name === 'done') result = data
          if (name === 'error') failure = new Error(data.message)
        },
      })
    } catch (error) {
      if (!turn.stopped) failure = error
    } finally {
      state.streaming = null
      syncSendButton()
      await refresh()
    }
    if (failure) {
      // Nothing reached the thread: the caller puts the text back in the box.
      // A detached request that lost its response may already be running.
      // Never imply it is safe to resend just because its start frame was lost.
      const refused = [400, 401, 403, 404, 409, 413, 422].includes(failure.status)
      failure.unsent = !live && !result && (!(background || workflow) || refused)
      failure.thread = thread
      throw failure
    }
    if (result?.cancelled) message('Chat reply stopped.')
    return result
  }

  async function forkFrom(messageId) {
    if (!state.activeId) return
    const forked = await request(`/api/chat/sessions/${state.activeId}/fork`, { from_message_id: messageId })
    state.activeId = forked.id
    await refresh()
    message(`Forked thread from ${messageId}.`)
  }

  // The last message and its answer go. When no answer came to the request the
  // thread is read again: `sure` is false then, and `gone` says what it showed.
  async function takeBack(place, item, through) {
    const path = `/api/chat/sessions/${place.thread}`
    try {
      const { undone, messages } = await request(`${path}/undo`, { message_id: item.id, through })
      return { undone, messages, sure: true, gone: true }
    } catch (error) {
      if (error.cause !== undefined) throw error
      const now = await request(path, undefined, 'GET').catch(() => null)
      if (now?.messages.some(message => message.id === item.id)) throw error
      return { undone: item, messages: null, sure: false, gone: now !== null }
    }
  }

  async function undoLast(item, place) {
    await backToTheBox(item, place)
  }

  // An earlier message: what was said after it goes too, so it is asked first.
  async function editEarlier(item, place, _mode, messages) {
    emptyBox()
    const later = messages.length - 1 - messages.findIndex(message => message.id === item.id)
    if (!window.confirm(`Edit this message? The ${later} messages after it are deleted from the thread. To keep them, fork the thread first.`)) return
    await backToTheBox(item, place, messages.at(-1).id)
  }

  function emptyBox() {
    if (byId('cloudroom-prompt')?.value.trim()) throw new Error('Send or clear what is in the message box first.')
  }

  async function backToTheBox(item, place, through) {
    if (state.streaming?.sessionId === place.thread) {
      throw new Error('Wait for the reply that is being written, or stop it, first.')
    }
    emptyBox()
    const { undone, gone } = await takeBack(place, item, through)
    const inTheBox = kept.giveBack(place, undone.content)
    await refresh()
    if (!gone) throw new Error('No answer came: the message may have been taken back. Its text is kept for you; look at the thread before sending it.')
    message(inTheBox ? 'Message taken back: change it and send it again.' : 'Message taken back. Its text is kept in its thread.')
  }

  // Sent once, to the thread it was in, and only while that thread is open:
  // otherwise the text is kept there for the person to send.
  async function askAgain(item, place, mode) {
    if (state.streaming) throw new Error('Wait for the reply that is being written, or stop it, first.')
    if (mode === 'workflow' && !window.confirm('Run the workflow again with this message? What the earlier run did, sent or changed is not undone.')) return
    const taken = await takeBack(place, item)
    const { content, attachments } = taken.undone
    if (!taken.sure || !kept.isOpen(place) || state.streaming) {
      kept.giveBack(place, content)
      await refresh()
      message('The message was not sent again. Its text is kept for you in its thread.', true)
      return
    }
    if (currentSession()?.id === place.thread) {
      state.detail = { session: currentSession(), messages: taken.messages }
      render()
    }
    let started = false
    let failure = null
    await send(content, attachments, { thread: place.thread, onStart: () => { started = true } }).catch(error => { failure = error })
    if (!started) {
      // Unless the server refused it, only the thread can tell whether it
      // arrived, and one that does not show it may be about to.
      const refused = failure?.status >= 400 && failure.status < 500
      const before = new Set(taken.messages.map(message => message.id))
      const now = await request(`/api/chat/sessions/${place.thread}`, undefined, 'GET').catch(() => null)
      if (now?.messages.some(message => message.role === 'user' && !before.has(message.id))) {
        throw new Error('The message was sent and its answer was not seen. Open the thread again to look for it.')
      }
      kept.giveBack(place, content)
      throw new Error(`${refused ? 'The message was not sent' : 'The message may not have been sent: look at the thread before sending it again'}. ${failure?.message ?? ''}`.trim())
    }
    if (failure) throw failure
  }

  // On the messages of the person, unless something is still being answered
  // or a harness was told it: the server refuses those.
  function takeBackButtons(item, isLast, buttons) {
    // The thread whose messages are drawn here, whatever is opened later.
    const place = { ...openPlace(), thread: currentSession()?.id }
    const mode = currentSession()?.mode
    const messages = state.detail?.messages ?? []
    for (const [label, title, act] of isLast ? [
      ['Undo', 'Take this message and its answer out of the thread, and put it back in the box', undoLast],
      ['Ask again', 'Take the answer out of the thread and send this message again (a linked workflow runs again)', askAgain],
    ] : [
      ['Edit', 'Put this message back in the box, and take it and all that came after it out of the thread', editEarlier],
    ]) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'cloudroom-fork'
      button.textContent = label
      button.title = title
      button.onclick = () => {
        const hold = held => { for (const other of buttons.querySelectorAll('button')) other.disabled = held }
        hold(true)
        act(item, place, mode, messages).catch(error => message(error.message, true)).finally(() => hold(false))
      }
      buttons.append(button)
    }
  }

  // Fetched with the session (a new tab would not carry it) and handed over as a file.
  async function exportThread(format) {
    const thread = state.activeId
    if (!thread) return
    const [extension, type] = {
      markdown: ['md', 'text/markdown;charset=utf-8'],
      json: ['json', 'application/json'],
      jsonl: ['jsonl', 'application/x-ndjson'],
    }[format]
    const text = await request(scoped(`/api/chat/sessions/${thread}/export?format=${format}`), undefined, 'GET', undefined, body => body)
    const url = URL.createObjectURL(new Blob([text], { type }))
    const link = document.createElement('a')
    link.href = url
    link.download = `thread-${thread}.${extension}`
    link.click()
    URL.revokeObjectURL(url)
  }

  function sharingStatus(text) {
    byId('thread-search-status').textContent = text
  }

  async function showSearchReaders(context) {
    const { grants } = await request(context.path(), undefined, 'GET')
    if (context !== sharing) return
    const rows = grants.map(grant => {
      const row = document.createElement('li')
      const label = `${grant.reader_workflow_id} · revision ${grant.reader_revision}`
      const revoke = document.createElement('button')
      revoke.type = 'button'
      revoke.textContent = 'Revoke'
      revoke.setAttribute('aria-label', `Revoke search for ${label}`)
      revoke.onclick = async () => {
        revoke.disabled = true
        try {
          await request(context.path(grant.id), undefined, 'DELETE')
          await showSearchReaders(context)
        } catch (error) {
          if (context === sharing) sharingStatus(error.message)
          revoke.disabled = false
        }
      }
      row.append(document.createTextNode(`${label} `), revoke)
      return row
    })
    byId('thread-search-readers').replaceChildren(...rows)
    sharingStatus(rows.length ? '' : 'No workflow revisions have access.')
  }

  async function openSearchSharing() {
    const session = currentSession()
    if (session?.mode !== 'workflow' || !session.workflow_id) return
    const workspace = encodeURIComponent(session.workspace_id)
    const base = `/api/chat/sessions/${encodeURIComponent(session.id)}/search-grants`
    const context = {
      path: grant => `${base}${grant ? `/${encodeURIComponent(grant)}` : ''}?workspace_id=${workspace}`,
      workflows: [],
    }
    sharing = context
    const choice = byId('thread-search-reader')
    const submit = byId('thread-search-save')
    choice.replaceChildren()
    submit.disabled = true
    byId('thread-search-readers').replaceChildren()
    byId('thread-search-grants-title').textContent = `Shared search · ${session.title}`
    sharingStatus('Loading workspace workflows…')
    byId('thread-search-grants').showModal()
    const [workflows] = await Promise.all([
      request(`/api/workflows?workspace_id=${workspace}`, undefined, 'GET'),
      showSearchReaders(context),
    ])
    if (sharing !== context) return
    context.workflows = workflows
    choice.replaceChildren(...workflows.map(item => new Option(`${item.name} · revision ${item.revision}`, item.id)))
    submit.disabled = !workflows.length
  }

  function renderThreadButton(session) {
    const row = document.createElement('div')
    row.className = 'cloudroom-thread'
    row.dataset.session = session.id
    row.setAttribute('aria-pressed', String(session.id === state.activeId))
    const title = document.createElement('button')
    title.type = 'button'
    title.className = 'cloudroom-thread-title'
    title.textContent = session.title
    title.onclick = () => selectThread(session.id).catch(error => message(error.message, true))
    const meta = document.createElement('span')
    meta.textContent = `${session.mode}${session.pinned ? ' · pinned' : ''}`
    const actions = document.createElement('div')
    actions.className = 'cloudroom-thread-actions'
    const rename = document.createElement('button')
    rename.type = 'button'
    rename.textContent = 'Rename'
    rename.onclick = () => {
      const next = window.prompt('Rename thread', session.title)
      if (next) renameThread(session.id, next).catch(error => message(error.message, true))
    }
    const pin = document.createElement('button')
    pin.type = 'button'
    pin.textContent = session.pinned ? 'Unpin' : 'Pin'
    pin.onclick = () => togglePin(session).catch(error => message(error.message, true))
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = 'Delete'
    remove.onclick = () => deleteThread(session.id).catch(error => message(error.message, true))
    const persona = document.createElement('button')
    persona.type = 'button'
    persona.textContent = session.system_prompt ? 'Persona ✓' : 'Persona'
    persona.title = session.system_prompt || 'Set a system prompt for direct-model replies'
    persona.onclick = () => personaDialog.open(session)
    actions.append(rename)
    if (asksLocalModel(session)) {
      const suggest = document.createElement('button')
      suggest.type = 'button'
      suggest.textContent = 'Suggest name'
      suggest.title = "Ask this thread's local model for a name (one model call)"
      suggest.onclick = () => suggestTitle(session, suggest).catch(error => message(error.message, true))
      actions.append(suggest)
    }
    actions.append(pin, persona, remove)
    if (isHarness(session) && !session.parent_session_id) {
      const child = document.createElement('button')
      child.type = 'button'
      child.textContent = 'New child'
      child.title = 'Create an empty child thread; no context or permissions are copied'
      child.onclick = async () => {
        const title = window.prompt('Name the new child thread', 'Child task')
        if (!title?.trim()) return
        child.disabled = true
        try {
          const created = await request(`/api/chat/sessions/${session.id}/harness/children`, {
            title, provider_id: session.provider_id
          }, 'POST')
          state.activeId = created.id
          await refresh()
          message('Created an empty child thread. Send a prompt to start it.')
        } catch (error) {
          message(error.message, true)
        } finally {
          child.disabled = false
        }
      }
      actions.append(child)
      const children = document.createElement('button')
      children.type = 'button'
      children.textContent = 'Children'
      children.setAttribute('aria-expanded', 'false')
      const list = document.createElement('div')
      list.hidden = true
      children.onclick = async () => {
        if (!list.hidden) {
          list.hidden = true
          children.setAttribute('aria-expanded', 'false')
          return
        }
        children.disabled = true
        try {
          const result = await request(`/api/chat/sessions/${session.id}/harness/children`, undefined, 'GET')
          list.replaceChildren()
          const selected = new Set()
          const send = document.createElement('button')
          send.type = 'button'
          send.textContent = 'Send to selected children'
          send.disabled = true
          send.onclick = async () => {
            const content = window.prompt('Prompt for the selected children')
            if (!content?.trim() || !selected.size) return
            if (!window.confirm(`Start ${selected.size} separate background turns using their configured providers?`)) return
            send.disabled = true
            try {
              const receipt = await request(`/api/chat/sessions/${session.id}/harness/children/send`, {
                child_ids: [...selected], content
              }, 'POST')
              const started = (receipt.children ?? []).filter(item => item.state === 'started').length
              const refused = (receipt.children ?? []).length - started
              message(`Started ${started}; not admitted ${refused}. Open each child for its result.`, !!refused)
              await refresh()
            } catch (error) {
              message(error.message, true)
            } finally {
              send.disabled = !selected.size
            }
          }
          for (const item of result.children ?? []) {
            const target = document.createElement('button')
            target.type = 'button'
            const status = item.running ? 'running' : (item.last_turn_state ?? 'not started')
            target.textContent = `${item.title} · ${status}`
            target.onclick = () => selectThread(item.id).catch(error => message(error.message, true))
            const label = document.createElement('label')
            const choice = document.createElement('input')
            choice.type = 'checkbox'
            choice.disabled = item.running
            choice.onchange = () => {
              if (choice.checked) selected.add(item.id)
              else selected.delete(item.id)
              send.disabled = !selected.size
            }
            label.append(choice, document.createTextNode(`Select ${item.title}`))
            list.append(target, label)
          }
          if (!list.childElementCount) list.textContent = 'No child threads'
          else list.append(send)
          list.hidden = false
          children.setAttribute('aria-expanded', 'true')
        } catch (error) {
          message(error.message, true)
        } finally {
          children.disabled = false
        }
      }
      actions.append(children, list)
    }
    if (session.parent_session_id && !session.forked_from_message_id) {
      meta.textContent += ' · child'
      const parent = document.createElement('button')
      parent.type = 'button'
      parent.textContent = 'Parent'
      parent.onclick = () => selectThread(session.parent_session_id).catch(error => message(error.message, true))
      if (state.sessions.some(item => item.id === session.parent_session_id)) actions.append(parent)
    }
    row.append(title, meta, actions)
    return row
  }

  function renderThreads() {
    const host = byId('cloudroom-thread-list')
    if (!host) return
    host.replaceChildren()
    const pinned = state.sessions.filter(item => item.pinned)
    const rest = state.sessions.filter(item => !item.pinned)
    if (pinned.length) {
      const heading = document.createElement('p')
      heading.className = 'cloudroom-thread-heading'
      heading.textContent = 'Pinned'
      host.append(heading)
      for (const session of pinned) host.append(renderThreadButton(session))
    }
    const heading = document.createElement('p')
    heading.className = 'cloudroom-thread-heading'
    heading.textContent = 'Threads'
    host.append(heading)
    if (!rest.length && !pinned.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No threads yet. Create one to persist Chat history.'
      host.append(empty)
      return
    }
    for (const session of rest) host.append(renderThreadButton(session))
  }

  function fillModeControls() {
    const session = currentSession()
    const mode = byId('cloudroom-mode')
    const workflow = byId('cloudroom-workflow')
    const provider = byId('cloudroom-provider')
    const model = byId('cloudroom-model')
    if (!mode) return
    mode.value = session?.mode ?? 'workflow'
    if (workflow) {
      const current = getWorkflowId?.() ?? ''
      if (![...workflow.options].some(option => option.value === current) && current) {
        const option = document.createElement('option')
        option.value = current
        option.textContent = current
        workflow.append(option)
      }
      workflow.value = session?.workflow_id ?? current
      workflow.hidden = mode.value !== 'workflow'
    }
    const providers = chatProviders()
    if (provider) {
      provider.replaceChildren()
      for (const item of providers) {
        const option = document.createElement('option')
        option.value = item.id
        option.textContent = item.kind === 'acp'
          ? `${item.name} · harness`
          : `${item.name} · ${item.classification} · ${item.locality}`
        provider.append(option)
      }
      provider.value = session?.provider_id ?? providers[0]?.id ?? 'llama-local'
      provider.hidden = mode.value !== 'direct_model'
    }
    if (model) {
      const selected = providers.find(item => item.id === (provider?.value || session?.provider_id))
      model.value = session?.model_id ?? selected?.model_id ?? ''
      model.hidden = mode.value !== 'direct_model' || isHarness(session)
    }
    fillHarnessMode(session, model)
  }

  // A harness thread chooses what its harness may do without asking a person.
  function fillHarnessMode(session, model) {
    let leave = byId('cloudroom-harness-mode')
    if (!leave && model) {
      leave = document.createElement('select')
      leave.id = 'cloudroom-harness-mode'
      leave.setAttribute('aria-label', 'What the harness may do without asking')
      const choices = [
        ['plan', 'Harness: refuse requests'],
        ['manual', 'Harness: ask me'],
        ['auto', 'Harness: ask before running'],
        ['full_access', 'Harness: allow requests'],
      ]
      for (const [value, label] of choices) {
        const option = document.createElement('option')
        option.value = value
        option.textContent = label
        leave.append(option)
      }
      leave.addEventListener('change', () => {
        request(`/api/chat/sessions/${state.activeId}/harness`, { permission_mode: leave.value }, 'PATCH')
          .then(() => refresh())
          .catch(error => {
            message(error.message, true)
            refresh().catch(() => {})
          })
      })
      // Laid out like the thread's other controls: a labelled field in the same row.
      const field = document.createElement('label')
      field.htmlFor = leave.id
      field.textContent = 'Harness'
      field.append(leave)
      ;(model.closest('label') ?? model).after(field)
    }
    if (!leave) return
    const harness = isHarness(session)
    leave.hidden = !harness
    leave.parentElement.hidden = !harness
    leave.value = state.harness?.permission_mode ?? 'manual'
    const project = state.harness?.git_project
    const seeded = harness && state.harness?.harness?.git_project
    const last = state.harness?.last_turn
    const interrupted = last?.state === 'interrupted'
    leave.parentElement.firstChild.textContent = (seeded ? 'Harness · Git' : 'Harness') + (interrupted ? ' · Interrupted' : '')
    const git = seeded ? (project ? `; Git ${project.branch ?? ''}: ${project.state}` : '; Git project will be prepared on first turn') : ''
    leave.title = harness && state.harness
      ? `Runs in this thread's sandbox (isolation: ${state.harness.isolation?.offered ?? 'unknown'})${git}${last ? `; last turn: ${last.state}` : ''}`
      : ''
  }

  function toolMark(status) {
    return status === 'completed' ? '✓' : status === 'failed' ? '✕' : '•'
  }

  function showTool(article, tool) {
    let pills = article.querySelector('.cloudroom-trace-pills')
    if (!pills) {
      pills = document.createElement('div')
      pills.className = 'cloudroom-trace-pills'
      pills.setAttribute('aria-label', 'Harness tool calls')
      article.append(pills)
    }
    let pill = [...pills.children].find(item => item.dataset.tool === tool.id)
    if (!pill) {
      pill = document.createElement('span')
      pill.className = 'cloudroom-trace-pill'
      pill.dataset.tool = tool.id
      pills.append(pill)
    }
    if (tool.title) pill.dataset.title = tool.title
    pill.textContent = `${toolMark(tool.status)} ${pill.dataset.title ?? tool.id}`
  }

  // A request of the running harness that this thread's mode leaves to a person.
  function permissionArticle(card, sessionId) {
    const article = document.createElement('article')
    article.className = 'cloudroom-message cloudroom-permission'
    article.dataset.request = card.request_id
    const heading = document.createElement('strong')
    heading.textContent = 'harness asks'
    const body = document.createElement('p')
    body.textContent = `${card.tool.title ?? card.tool.id}${card.tool.kind ? ` (${card.tool.kind})` : ''}`
    article.append(heading, body)
    for (const [label, allow] of [['Allow once', true], ['Refuse', false]]) {
      const button = document.createElement('button')
      button.type = 'button'
      button.dataset.allow = String(allow)
      button.textContent = label
      button.onclick = () => {
        article.querySelectorAll('button').forEach(item => { item.disabled = true })
        request(`/api/chat/sessions/${sessionId}/harness/permissions/${card.request_id}`, { allow })
          .catch(error => message(error.message, true))
      }
      article.append(button)
    }
    return article
  }

  function askLeave(card) {
    // The thread that asked, not whichever is open when the button is pressed.
    showLive(permissionArticle(card, state.streaming?.sessionId ?? state.activeId))
  }

  function settleLeave(resolved) {
    const article = [
      ...(state.streaming?.nodes ?? []),
      ...(byId('cloudroom-messages')?.querySelectorAll('.cloudroom-permission') ?? []),
    ].find(item => item.dataset.request === resolved.request_id)
    if (!article) return
    article.querySelectorAll('button').forEach(item => item.remove())
    const outcome = document.createElement('em')
    outcome.textContent = resolved.allowed ? 'Allowed once.' : 'Refused.'
    article.append(outcome)
  }

  function diagnosticButton(runId, place = openPlace()) {
    const workspaceId = new URL(place.workspace, location.origin).searchParams.get('workspace_id') || 'default'
    return runDiagnosticButton({
      apiFetch, runId, workspaceId, onInspect: inspectRun, onObserve: observeRun,
      isCurrent: () => {
        const active = openPlace()
        return active.thread === place.thread && active.workspace === place.workspace
      },
    })
  }

  function renderMessages() {
    const host = byId('cloudroom-messages')
    if (!host) return
    host.replaceChildren()
    const messages = state.detail?.messages ?? []
    const completedRuns = new Set(messages.filter(item => item.role === 'assistant' && item.run_id != null)
      .map(item => String(item.run_id)))
    const last = messages.findLast(item => item.role === 'user')
    const canUndo = last && state.streaming?.sessionId !== state.activeId && !toldToAHarness(currentSession())
    if (!messages.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'Send a message to run the linked workflow or a direct model.'
      host.append(empty)
    }
    for (const item of messages) {
      const article = document.createElement('article')
      article.className = `cloudroom-message cloudroom-message-${item.role}`
      article.dataset.message = item.id
      const heading = document.createElement('strong')
      heading.textContent = item.role
      const body = document.createElement('p')
      body.textContent = item.content
      article.append(heading, body)
      if (state.harness?.archive_ids?.includes(item.id)) {
        const details = document.createElement('details')
        const summary = document.createElement('summary')
        summary.textContent = 'Recorded event metadata'
        const record = document.createElement('pre')
        const thread = state.activeId
        details.append(summary, record)
        details.addEventListener('toggle', async () => {
          if (!details.open) return
          record.textContent = 'Loading…'
          try {
            const page = await request(`/api/chat/sessions/${thread}/harness/turns/${item.id}/events`, undefined, 'GET')
            const lines = page.events.map(event => {
              const decision = event.name === 'permission_resolved' ? (event.allowed ? ' (allowed)' : ' (refused)') : ''
              const resumed = event.name === 'session' ? (event.resumed ? ' (resumed)' : ' (new)') : ''
              return `${event.sequence} · ${event.name}${decision}${resumed}`
            })
            if (page.gap) lines.unshift('Earlier events are not retained.')
            record.textContent = lines.join('\n')
          } catch {
            record.textContent = 'Event metadata is no longer available.'
          }
        })
        article.append(details)
      }
      if (item.trace_nodes?.length) {
        const traces = document.createElement('div')
        traces.className = 'cloudroom-trace-pills'
        traces.setAttribute('aria-label', 'Canvas node trace')
        for (const node of item.trace_nodes) {
          // A harness's tool call is not a node on the canvas: it is shown, not linked.
          if (node.kind === 'harness_tool') {
            const pill = document.createElement('span')
            pill.className = 'cloudroom-trace-pill'
            pill.dataset.tool = node.node_id
            pill.textContent = `${toolMark(node.status)} ${node.label || node.node_id}`
            traces.append(pill)
            continue
          }
          const pill = document.createElement('button')
          pill.type = 'button'
          pill.className = 'cloudroom-trace-pill'
          pill.dataset.node = node.node_id
          const ok = ['succeeded', 'ok', 'success'].includes(node.status)
          const failed = ['failed', 'error', 'dead_letter'].includes(node.status)
          const mark = ok ? '✓' : failed ? '✕' : '•'
          pill.textContent = `${mark} ${node.label || node.node_id} • ${node.duration_ms ?? 0}ms`
          pill.onclick = () => onTraceNode?.(node.node_id)
          traces.append(pill)
        }
        article.append(traces)
      }
      const fork = document.createElement('button')
      fork.type = 'button'
      fork.className = 'cloudroom-fork'
      fork.textContent = 'Fork from here'
      fork.onclick = () => forkFrom(item.id).catch(error => message(error.message, true))
      article.append(fork)
      if (currentSession()?.mode === 'workflow') {
        const workflowRun = item.role === 'assistant' ? item.run_id : item.workflow_run_id
        if (workflowRun != null && (item.role === 'assistant' || !completedRuns.has(String(workflowRun)))) {
          article.append(diagnosticButton(workflowRun))
        }
      }
      if (item.role === 'assistant' && item.run_id != null) {
        article.append(runAnnotationButton(request, item.run_id))
        if (item === messages.at(-1) && currentSession()?.mode === 'workflow') {
          const place = openPlace()
          const workspaceId = new URL(place.workspace, location.origin).searchParams.get('workspace_id') || 'default'
          const isCurrent = () => {
            const current = openPlace()
            return current.thread === place.thread && current.workspace === place.workspace
          }
          article.append(waitWebhookButton({ request, runId: item.run_id, workspaceId, isCurrent }))
          article.append(partialRunButton({
            request,
            getContext: () => isCurrent() ? { source: item.run_id, workspace: workspaceId, isCurrent } : null,
            onViewRun: onOpenRun,
            message,
          }))
        }
        const receipts = dispatchReceipts(request, item.run_id)
        if (receipts) article.append(receipts)
      }
      if (canUndo && item.role === 'user') takeBackButtons(item, item === last, article)
      host.append(article)
    }
    host.append(...kept.notices())
    // The reply still being streamed into this thread is put back after a redraw.
    const turn = state.streaming
    if (turn?.sessionId === state.activeId && turn.nodes.length) {
      host.querySelector('.explorer-empty')?.remove()
      host.append(...turn.nodes)
    } else if (state.harness?.background_stream) {
      const status = document.createElement('p')
      status.className = 'explorer-empty'
      status.textContent = 'Harness running in the background. The reply will appear here when finished.'
      host.append(status)
      if (recent?.stream === state.harness.background_stream && recent.thread === state.activeId) {
        if (recent.gap) {
          const gap = document.createElement('p')
          gap.className = 'explorer-empty'
          gap.textContent = 'Earlier live events are no longer available. The final transcript will replace this preview.'
          host.append(gap)
        }
        if (recent.text) {
          const article = document.createElement('article')
          article.className = 'cloudroom-message cloudroom-message-assistant'
          article.dataset.reconnected = 'true'
          const heading = document.createElement('strong')
          heading.textContent = 'assistant · live preview'
          const body = document.createElement('p')
          body.textContent = recent.text
          article.append(heading, body)
          host.append(article)
        }
      }
      for (const card of state.harness.pending ?? []) {
        host.append(permissionArticle(card, state.activeId))
      }
    }
    renderQueue(host)
    renderTimeBudget(host)
    renderCompaction(host, messages)
    host.scrollTop = host.scrollHeight
  }

  // Secondary action inside the conversation. Preview is never applied
  // automatically; the operator reviews or writes the summary first.
  function renderTimeBudget(host) {
    const time = state.harness?.time_budget
    if (time?.limit_seconds == null) return
    const note = document.createElement('p')
    note.className = 'explorer-empty'
    note.dataset.harnessTimeBudget = 'true'
    note.textContent = time.next_turn_seconds === 0
      ? `ACP protocol-time allowance exhausted (${time.reserved_seconds}s reserved of ${time.limit_seconds}s).`
      : `ACP protocol-time: ${time.reserved_seconds}s reserved of ${time.limit_seconds}s; next turn at most ${time.next_turn_seconds}s.`
    host.append(note)
  }

  function renderCompaction(host, messages) {
    if (!isHarness(currentSession()) || !messages.length || document.body.dataset.role === 'viewer') return
    if (state.harness?.running || queueActive() || state.streaming?.sessionId === state.activeId) return
    const thread = state.activeId
    const latest = messages.at(-1).id
    const current = state.harness?.compaction
    if (state.compactDraft?.thread !== thread) {
      state.compactDraft = { thread, anchor: latest, text: current?.summary ?? '', open: false, busy: false }
    }
    const draft = state.compactDraft
    const panel = document.createElement('details')
    panel.className = 'cloudroom-message'
    panel.open = draft.open
    panel.addEventListener('toggle', () => { draft.open = panel.open })
    const title = document.createElement('summary')
    title.textContent = current ? `Compact context · ${current.covered_messages} messages covered` : 'Compact context'
    const source = document.createElement('select')
    source.setAttribute('aria-label', 'Local model for summary draft')
    for (const provider of chatProviders().filter(item => item.enabled && item.locality === 'local' && item.kind !== 'acp'
      && !item.input_cost_per_1m && !item.output_cost_per_1m)) {
      const option = document.createElement('option')
      option.value = provider.id
      option.textContent = `${provider.name} · ${provider.classification}`
      source.append(option)
    }
    source.value = draft.provider ?? source.options[0]?.value ?? ''
    source.onchange = () => { draft.provider = source.value }
    const preview = document.createElement('button')
    preview.type = 'button'
    preview.textContent = 'Draft with local model'
    const summary = document.createElement('textarea')
    summary.rows = 5
    summary.maxLength = 4000
    summary.setAttribute('aria-label', 'Reviewed context summary')
    summary.placeholder = 'Write or review a compact summary for the next fresh ACP session.'
    summary.value = draft.text
    const apply = document.createElement('button')
    apply.type = 'button'
    apply.textContent = 'Apply reviewed summary'
    const anchor = document.createElement('button')
    anchor.type = 'button'
    anchor.textContent = 'Review latest messages'
    const sync = () => {
      source.disabled = draft.busy
      preview.disabled = draft.busy || !source.value
      summary.disabled = draft.busy
      anchor.hidden = draft.anchor === latest
      anchor.disabled = draft.busy
      apply.disabled = draft.busy || !draft.text.trim() || draft.anchor !== latest
    }
    summary.oninput = () => { draft.text = summary.value; sync() }
    source.addEventListener('change', sync)
    anchor.onclick = () => {
      draft.anchor = latest
      sync()
    }
    preview.onclick = async () => {
      draft.busy = true
      draft.provider = source.value
      sync()
      try {
        const result = await request(`/api/chat/sessions/${thread}/harness/compact/preview`, { provider_id: draft.provider }, 'POST')
        draft.anchor = result.through_message_id
        draft.text = result.summary
        summary.value = draft.text
      } catch (error) {
        message(error.message, true)
      } finally {
        draft.busy = false
        if (state.activeId === thread) renderMessages()
      }
    }
    apply.onclick = async () => {
      if (!window.confirm('Start a fresh ACP session on the next turn using this summary? The transcript and sandbox remain unchanged.')) return
      draft.busy = true
      sync()
      try {
        await request(`/api/chat/sessions/${thread}/harness/compact`, {
          through_message_id: draft.anchor, summary: draft.text,
        }, 'POST')
        message('Reviewed context summary applied. The next ACP session starts fresh.')
        if (state.activeId === thread) await refresh()
      } catch (error) {
        message(error.message, true)
      } finally {
        draft.busy = false
        if (state.activeId === thread) renderMessages()
      }
    }
    sync()
    panel.append(title, source, preview, summary, anchor, apply)
    host.append(panel)
  }

  function renderQueue(host) {
    const queue = state.harness?.queue
    if (!queue) return
    const thread = state.activeId
    for (const item of queue.items ?? []) {
      const article = document.createElement('article')
      article.className = 'cloudroom-message cloudroom-message-user'
      article.dataset.queued = item.id
      const heading = document.createElement('strong')
      heading.textContent = item.state === 'starting' ? 'Starting queued prompt' : 'Queued prompt'
      const body = document.createElement('p')
      body.textContent = item.content
      article.append(heading, body)
      const update = async (change) => {
        try {
          await request(`/api/chat/sessions/${thread}/harness/queue/${item.id}`, change, 'PATCH')
          await refresh()
        } catch (error) {
          message(error.message, true)
        }
      }
      if (item.can_edit) {
        const edit = document.createElement('button')
        edit.type = 'button'
        edit.textContent = 'Edit queued prompt'
        edit.onclick = () => {
          const content = window.prompt('Edit queued prompt', item.content)
          if (content !== null) update({ content })
        }
        article.append(edit)
      }
      for (const [allowed, label, move] of [[item.can_move_up, 'Move up', 'up'], [item.can_move_down, 'Move down', 'down']]) {
        if (!allowed) continue
        const button = document.createElement('button')
        button.type = 'button'
        button.textContent = label
        button.onclick = () => update({ move })
        article.append(button)
      }
      if (item.can_cancel) {
        const cancel = document.createElement('button')
        cancel.type = 'button'
        cancel.textContent = 'Cancel queued prompt'
        cancel.onclick = async () => {
          try {
            await request(`/api/chat/sessions/${thread}/harness/queue/${item.id}`, undefined, 'DELETE')
            await refresh()
          } catch (error) {
            message(error.message, true)
          }
        }
        article.append(cancel)
      }
      host.append(article)
    }
    for (const item of queue.recovered ?? []) {
      const article = document.createElement('article')
      article.className = 'cloudroom-message cloudroom-message-user'
      article.dataset.recovered = item.id
      const heading = document.createElement('strong')
      heading.textContent = 'Recovered prompt — awaiting authorization'
      const content = document.createElement('p')
      content.textContent = item.content
      article.append(heading, content)
      if (item.can_recover) {
        const recover = document.createElement('button')
        recover.type = 'button'
        recover.textContent = 'Requeue at end'
        recover.onclick = async () => {
          if (!window.confirm('Authorize this recovered prompt using your current login and append it to the live queue?')) return
          try {
            await request(`/api/chat/sessions/${thread}/harness/queue/${item.id}/recover`, undefined, 'POST')
            await refresh()
          } catch (error) {
            message(error.message, true)
          }
        }
        article.append(recover)
      }
      if (item.can_cancel) {
        const discard = document.createElement('button')
        discard.type = 'button'
        discard.textContent = 'Discard recovered prompt'
        discard.onclick = async () => {
          try {
            await request(`/api/chat/sessions/${thread}/harness/queue/${item.id}`, undefined, 'DELETE')
            await refresh()
          } catch (error) {
            message(error.message, true)
          }
        }
        article.append(discard)
      }
      host.append(article)
    }
    for (const item of queue.recent ?? []) {
      if (item.state === 'admitted') continue
      const notice = document.createElement('p')
      notice.className = 'explorer-empty'
      notice.textContent = `Queued prompt ${item.state}: ${item.reason ?? ''}`
      host.append(notice)
    }
  }

  function render() {
    const sidebar = byId('cloudroom-threads')
    if (sidebar) sidebar.hidden = state.collapsed
    const toggle = byId('cloudroom-threads-toggle')
    if (toggle) toggle.setAttribute('aria-pressed', String(!state.collapsed))
    renderThreads()
    fillModeControls()
    renderMessages()
    syncSendButton()
    scheduleBackgroundPoll()
    const session = currentSession()
    const title = byId('cloudroom-thread-title')
    if (title) title.textContent = session?.title ?? 'No thread selected'
    const purpose = byId('cloudroom-thread-purpose')
    if (purpose) {
      purpose.textContent = session?.purpose ?? ''
      purpose.hidden = !purpose.textContent
    }
    const editPurpose = byId('cloudroom-edit-purpose')
    if (editPurpose) editPurpose.disabled = !session
    const exportJsonl = byId('cloudroom-export-jsonl')
    if (exportJsonl) exportJsonl.disabled = !session
    const sharingButton = byId('share-thread-search')
    if (sharingButton) sharingButton.disabled = session?.mode !== 'workflow' || !session.workflow_id
  }

  function bind() {
    byId('share-thread-search')?.addEventListener('click', () => {
      const menu = byId('header-overflow-menu')
      if (menu) menu.dataset.open = 'false'
      openSearchSharing().catch(error => sharingStatus(error.message))
    })
    byId('thread-search-close')?.addEventListener('click', () => byId('thread-search-grants').close())
    byId('thread-search-grants')?.addEventListener('close', () => { sharing = null })
    byId('thread-search-grants-form')?.addEventListener('submit', async event => {
      event.preventDefault()
      const context = sharing
      const workflow = context?.workflows.find(item => item.id === byId('thread-search-reader').value)
      if (!workflow) return
      const submit = byId('thread-search-save')
      submit.disabled = true
      try {
        await request(context.path(), { reader_workflow_id: workflow.id, reader_revision: workflow.revision }, 'POST')
        await showSearchReaders(context)
      } catch (error) {
        if (context === sharing) sharingStatus(error.message)
      } finally {
        if (context === sharing) submit.disabled = false
      }
    })
    byId('cloudroom-edit-purpose')?.addEventListener('click', async () => {
      const session = currentSession()
      if (!session) return
      const menu = byId('header-overflow-menu')
      if (menu) menu.dataset.open = 'false'
      const purpose = window.prompt('Thread purpose (leave blank to clear)', session.purpose ?? '')
      if (purpose === null) return
      try {
        await request(`/api/chat/sessions/${session.id}`, { purpose }, 'PATCH')
        await refresh()
      } catch (error) {
        message(error.message, true)
      }
    })
    byId('cloudroom-new-thread')?.addEventListener('click', () => {
      createThread().catch(error => message(error.message, true))
    })
    byId('cloudroom-thread-search')?.addEventListener('input', event => {
      state.query = event.target.value.trim()
      refresh().catch(error => message(error.message, true))
    })
    byId('cloudroom-threads-toggle')?.addEventListener('click', () => {
      state.collapsed = !state.collapsed
      render()
    })
    byId('cloudroom-export-md')?.addEventListener('click', () => exportThread('markdown').catch(error => message(error.message, true)))
    byId('cloudroom-export-json')?.addEventListener('click', () => exportThread('json').catch(error => message(error.message, true)))
    byId('cloudroom-export-jsonl')?.addEventListener('click', () => {
      const menu = byId('header-overflow-menu')
      if (menu) menu.dataset.open = 'false'
      exportThread('jsonl').catch(error => message(error.message, true))
    })
    byId('cloudroom-mode')?.addEventListener('change', () => {
      const mode = byId('cloudroom-mode').value
      const update = { mode }
      if (mode === 'workflow') update.workflow_id = byId('cloudroom-workflow')?.value || getWorkflowId?.()
      if (mode === 'direct_model') {
        update.provider_id = byId('cloudroom-provider')?.value || defaultProvider()
        update.model_id = byId('cloudroom-model')?.value || undefined
      }
      patchActive(update).catch(error => message(error.message, true))
    })
    byId('cloudroom-workflow')?.addEventListener('change', () => {
      const workflowId = byId('cloudroom-workflow').value
      patchActive({ mode: 'workflow', workflow_id: workflowId }).catch(error => message(error.message, true))
      if (workflowId) onOpenWorkflow?.(workflowId)
    })
    byId('cloudroom-provider')?.addEventListener('change', () => {
      const providerId = byId('cloudroom-provider').value
      const selected = chatProviders().find(item => item.id === providerId)
      patchActive({
        mode: 'direct_model',
        provider_id: providerId,
        model_id: selected?.model_id,
      }).catch(error => message(error.message, true))
    })
    byId('cloudroom-model')?.addEventListener('change', () => {
      patchActive({
        mode: 'direct_model',
        provider_id: byId('cloudroom-provider')?.value,
        model_id: byId('cloudroom-model').value,
      }).catch(error => message(error.message, true))
    })
    byId('cloudroom-queue')?.addEventListener('click', async () => {
      const box = byId('cloudroom-prompt')
      const content = box?.value.trim()
      if (!content) {
        message('Enter a prompt to queue.', true)
        return
      }
      const thread = state.activeId
      try {
        await request(`/api/chat/sessions/${thread}/harness/queue`, { content })
        if (state.activeId === thread && box.value.trim() === content) box.value = ''
        await refresh()
      } catch (error) {
        message(error.message, true)
      }
    })
    byId('cloudroom-send')?.addEventListener('click', async () => {
      const backgroundStream = state.harness?.background_stream
      if (backgroundStream && state.streaming?.sessionId !== state.activeId) {
        try {
          await request(`/api/streams/${backgroundStream}/cancel`, {}, 'POST')
          message('Harness stop requested.')
        } catch (error) {
          message(error.message, true)
        }
        return
      }
      if (state.streaming) {
        state.streaming.stop()
        return
      }
      const box = byId('cloudroom-prompt')
      const prompt = box?.value ?? ''
      const place = openPlace()
      try {
        if (prompt.trim() && box) box.value = ''
        await send(prompt)
      } catch (error) {
        // A message that was never sent is not lost with the error.
        if (error.unsent) kept.giveBack({ ...place, thread: error.thread ?? place.thread }, prompt)
        message(error.message, true)
      }
    })
  }

  bind()

  return {
    refresh,
    send,
    sessions,
    active,
    ensureSession,
    selectThread,
  }
}
