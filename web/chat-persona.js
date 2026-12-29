// The persona of a chat thread: written by hand, or begun from a prompt of
// the workspace's prompt library, and kept there for other threads.

// Prompts that say how to answer; one with only a user template has no persona to give.
export function personas(templates) {
  return (templates ?? [])
    .filter(item => (item.system_prompt ?? '').trim())
    .sort((a, b) => a.name.localeCompare(b.name))
}

// Names between double braces. A thread's persona is sent as it is written: nothing fills them in.
export function placeholders(text) {
  return [...new Set([...String(text ?? '').matchAll(/\{\{([A-Za-z_][A-Za-z0-9_]*)\}\}/g)].map(match => match[1]))]
}

export function chatPersona({ request, scoped, onSaved }) {
  const byId = id => document.getElementById(id)
  const dialog = byId('thread-persona')
  const text = byId('thread-persona-text')
  const choice = byId('thread-persona-library')
  const name = byId('thread-persona-name')
  const status = byId('thread-persona-status')
  const beginning = byId('thread-persona-default')
  let session = null
  let library = []

  function say(message, failed = false) {
    status.textContent = message
    status.dataset.error = String(failed)
  }

  function remind() {
    const names = placeholders(text.value)
    say(names.length ? `Write something in place of ${names.map(item => `{{${item}}}`).join(', ')}: a persona is sent as it is written.` : '')
  }

  function offer(selected = '') {
    const none = new Option(library.length ? 'Choose a prompt' : 'No prompt with a system prompt', '')
    choice.replaceChildren(none, ...library.map(item => new Option(item.name, item.id)))
    choice.value = selected
    choice.disabled = !library.length
  }

  async function load(selected) {
    const opened = session
    const found = personas(await request(scoped('/api/prompts'), undefined, 'GET'))
    // The dialog may have been closed, or opened for another thread, meanwhile.
    if (session !== opened) return
    library = found
    offer(selected)
  }

  function tell(persona) {
    const start = persona && [...persona.replace(/\s+/g, ' ')]
    beginning.textContent = start
      ? `New threads of this workspace begin with: “${start.slice(0, 80).join('')}${start.length > 80 ? '…' : ''}”`
      : 'New threads of this workspace begin with no persona.'
  }

  async function loadDefault() {
    const opened = session
    const { system_prompt: persona } = await request(scoped('/api/chat/default-persona'), undefined, 'GET')
    if (session === opened) tell(persona)
  }

  // Empty text is how it is taken away.
  async function useForNew() {
    const { system_prompt: persona } = await request(scoped('/api/chat/default-persona'), { system_prompt: text.value }, 'PUT')
    tell(persona)
    say(persona ? 'New threads begin with this persona. This thread changes when you save.' : 'New threads begin with no persona.')
  }

  async function open(thread) {
    session = thread
    library = []
    byId('thread-persona-title').textContent = `Persona · ${thread.title}`
    text.value = thread.system_prompt ?? ''
    name.value = ''
    offer()
    beginning.textContent = ''
    remind()
    dialog.showModal()
    text.focus()
    loadDefault().catch(error => say(`The persona of new threads could not be read: ${error.message}`, true))
    await load().catch(error => say(`The prompt library could not be read: ${error.message}`, true))
  }

  async function save(value) {
    await request(`/api/chat/sessions/${session.id}`, { system_prompt: value }, 'PATCH')
    dialog.close()
    await onSaved()
  }

  async function keep() {
    const title = name.value.trim()
    if (!title || !text.value.trim()) throw new Error('Write a persona, and a name to keep it under.')
    const id = `persona-${Date.now().toString(36)}`
    await request(scoped('/api/prompts'), {
      id, name: title, description: 'Persona kept from a chat thread', system_prompt: text.value.trim(),
      user_template: '{{message}}', variables: ['message'], tags: ['persona'],
    }, 'POST')
    name.value = ''
    await load(id)
    say(`Kept in the prompt library as ${title}. The thread changes when you save.`)
  }

  const run = action => event => {
    event.preventDefault()
    action().catch(error => say(error.message, true))
  }
  choice?.addEventListener('change', () => {
    const chosen = library.find(item => item.id === choice.value)
    if (!chosen) return
    text.value = chosen.system_prompt
    remind()
  })
  text?.addEventListener('input', remind)
  byId('thread-persona-form')?.addEventListener('submit', run(() => save(text.value)))
  byId('thread-persona-clear')?.addEventListener('click', run(() => save('')))
  byId('thread-persona-new')?.addEventListener('click', run(useForNew))
  byId('thread-persona-keep')?.addEventListener('click', run(keep))
  byId('thread-persona-cancel')?.addEventListener('click', () => dialog.close())
  dialog?.addEventListener('close', () => { session = null })

  return { open }
}
