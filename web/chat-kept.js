// Texts that were given back to the person: a message taken out of a thread,
// or one that was not sent. A text belongs to the thread it came from. It goes
// into the message box only while that thread is the open one and the box is
// empty; otherwise it is kept, and shown in its thread until it is used. A
// text whose thread was never made is shown in every thread of its workspace.

export function keptTexts({ box, openPlace, redraw, message }) {
  const kept = new Map()

  const keyOf = place => place.thread ?? `in ${place.workspace}`

  // Whether the thread and the workspace are still the open ones.
  function isOpen(place) {
    const now = openPlace()
    return now.thread === place.thread && now.workspace === place.workspace
  }

  function drop(key, text) {
    const left = (kept.get(key) ?? []).filter(item => item !== text)
    if (left.length) kept.set(key, left)
    else kept.delete(key)
  }

  // True when the text is in the box; false when it is kept in its thread.
  function giveBack(place, text) {
    if (box && !box.value.trim() && isOpen(place)) {
      box.value = text
      return true
    }
    const key = keyOf(place)
    drop(key, text)
    kept.set(key, [...(kept.get(key) ?? []), text])
    redraw()
    return false
  }

  function notices() {
    const place = openPlace()
    const keys = new Set([keyOf(place), keyOf({ ...place, thread: null })])
    return [...keys].flatMap(key => (kept.get(key) ?? []).map(text => {
      const notice = document.createElement('section')
      notice.className = 'cloudroom-kept'
      notice.setAttribute('aria-label', 'Text kept from this thread')
      const said = document.createElement('strong')
      said.textContent = 'Not in the thread, kept for you:'
      const body = document.createElement('p')
      body.textContent = text
      const use = document.createElement('button')
      use.type = 'button'
      use.textContent = 'Put in the message box'
      use.onclick = () => {
        if (box.value.trim()) return message('Send or clear what is in the message box first.', true)
        box.value = text
        drop(key, text)
        redraw()
      }
      const discard = document.createElement('button')
      discard.type = 'button'
      discard.textContent = 'Discard'
      discard.onclick = () => {
        drop(key, text)
        redraw()
      }
      notice.append(said, body, use, discard)
      return notice
    }))
  }

  return { isOpen, giveBack, notices }
}
