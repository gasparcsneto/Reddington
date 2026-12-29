// Prompts of the workspace's library put into a message where it is written:
// a slash and some letters of the name, and the text takes their place.
import { placeholders } from './chat-persona.js'

const SHOWN = 8

// The slash and the letters after it, when the caret ends such a word: at the
// start of the text or after a space, so that "and/or" and dates are left alone.
export function slashWord(text, caret) {
  const found = /(^|\s)\/([^\s/]*)$/.exec(text.slice(0, caret))
  return found && { start: caret - found[2].length - 1, letters: found[2] }
}

// A prompt that is only a persona has no text of its own to put in a message.
export function snippets(templates, letters = '') {
  const wanted = letters.toLowerCase()
  const rank = item => {
    const names = [item.id.toLowerCase(), item.name.toLowerCase()]
    if (names.some(name => name.startsWith(wanted))) return 0
    return names.some(name => name.includes(wanted)) ? 1 : 2
  }
  return (templates ?? [])
    .filter(item => (item.user_template ?? '').replace(/\{\{[A-Za-z_][A-Za-z0-9_]*\}\}/g, '').trim())
    .map(item => [rank(item), item])
    .filter(([place]) => place < 2)
    .sort(([a, one], [b, two]) => a - b || one.name.localeCompare(two.name))
    .map(([, item]) => item)
    .slice(0, SHOWN)
}

export function chatSnippets({ box, list, request, scoped, message }) {
  if (!box || !list) return
  let library = null
  let offered = []
  let marked = -1

  const word = () => (box.selectionStart === box.selectionEnd ? slashWord(box.value, box.selectionEnd) : null)

  function close() {
    library = null
    offered = []
    marked = -1
    list.hidden = true
    list.replaceChildren()
    box.removeAttribute('aria-activedescendant')
  }

  function mark(index) {
    marked = index
    for (const [place, option] of [...list.children].entries()) {
      option.setAttribute('aria-selected', String(place === index))
      if (place === index) option.scrollIntoView({ block: 'nearest' })
    }
    if (index < 0) box.removeAttribute('aria-activedescendant')
    else box.setAttribute('aria-activedescendant', list.children[index].id)
  }

  function put(item) {
    const at = word()
    if (!at) return close()
    const text = item.user_template
    if (box.value.length - at.letters.length - 1 + text.length > box.maxLength) {
      message(`${item.name} does not fit in the message.`, true)
      return close()
    }
    box.setRangeText(text, at.start, at.start + at.letters.length + 1, 'end')
    close()
    // The first name to be filled in is selected: typing takes its place.
    const names = placeholders(text)
    if (names.length) {
      const first = `{{${names[0]}}}`
      const from = at.start + text.indexOf(first)
      box.setSelectionRange(from, from + first.length)
      message(`Write something in place of ${names.map(name => `{{${name}}}`).join(', ')}: a message is sent as it is written.`)
    }
    box.focus()
  }

  function show() {
    const at = word()
    offered = at && library ? snippets(library, at.letters) : []
    list.replaceChildren(...offered.map((item, index) => {
      const option = document.createElement('li')
      option.id = `cloudroom-snippet-${index}`
      option.setAttribute('role', 'option')
      const name = document.createElement('strong')
      name.textContent = item.name
      const start = document.createElement('span')
      start.textContent = item.user_template
      option.append(name, start)
      // Before the box loses the caret.
      option.addEventListener('mousedown', event => {
        event.preventDefault()
        put(item)
      })
      return option
    }))
    list.hidden = !offered.length
    // With no letter yet, Enter is still a new line and Tab still leaves the box.
    mark(offered.length && at.letters ? 0 : -1)
  }

  async function look() {
    if (!word()) return close()
    if (library) return show()
    // Read once for as long as the word is being written.
    const reading = library = []
    let found = []
    try {
      found = await request(scoped('/api/prompts'), undefined, 'GET')
    } catch (error) {
      message(`The prompt library could not be read: ${error.message}`, true)
    }
    if (library !== reading) return
    library = found
    show()
  }

  box.addEventListener('input', look)
  box.addEventListener('click', () => { if (!word()) close() })
  box.addEventListener('blur', close)
  box.addEventListener('keydown', event => {
    if (list.hidden || event.isComposing) return
    if (event.key === 'ArrowDown') mark((marked + 1) % offered.length)
    else if (event.key === 'ArrowUp') mark(marked <= 0 ? offered.length - 1 : marked - 1)
    else if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey && marked >= 0) put(offered[marked])
    else if (event.key === 'Escape') close()
    else return
    event.preventDefault()
  })
}
