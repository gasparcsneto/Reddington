const CATEGORIES = {
  all: null,
  io: ['trigger', 'media', 'web_extract', 'http', 'mcp_pure', 'notify'],
  ai: ['llm', 'agent', 'crew', 'router', 'compare'],
  data: ['data_table', 'knowledge', 'memory', 'cache', 'set', 'transform', 'code'],
  flow: ['condition', 'switch', 'loop', 'wait', 'join', 'batch', 'subworkflow'],
  safety: ['guardrail', 'checkpoint', 'human_input'],
  integrations: [],
}

function isTypingTarget(target) {
  return Boolean(target?.closest?.('input, textarea, select, [contenteditable="true"]'))
}

export function nodePalette() {
  const palette = document.querySelector('.node-palette')
  const search = document.getElementById('node-palette-search')
  const pills = [...document.querySelectorAll('[data-palette-category]')]
  // Queried live: integration actions are added to the palette at runtime.
  const buttons = () => [...document.querySelectorAll('.node-palette button[data-kind]')]
  const state = { query: '', category: 'all' }

  function apply() {
    const query = state.query.trim().toLowerCase()
    const allowed = CATEGORIES[state.category]
    for (const button of buttons()) {
      const kind = button.dataset.kind ?? ''
      const haystack = `${kind} ${button.textContent} ${button.title} ${button.dataset.category ?? ''}`.toLowerCase()
      const categoryOk = state.category === 'integrations'
        ? Boolean(button.dataset.integration)
        : !allowed || (allowed.includes(kind) && !button.dataset.integration)
      const queryOk = !query || haystack.includes(query)
      button.classList.toggle('palette-filtered', !(categoryOk && queryOk))
    }
    for (const pill of pills) {
      pill.setAttribute('aria-pressed', pill.dataset.paletteCategory === state.category ? 'true' : 'false')
    }
  }

  search?.addEventListener('input', () => {
    state.query = search.value
    apply()
  })
  for (const pill of pills) {
    pill.addEventListener('click', () => {
      state.category = pill.dataset.paletteCategory || 'all'
      apply()
    })
  }
  window.addEventListener('keydown', (event) => {
    if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) return
    if (isTypingTarget(event.target)) return
    if (document.querySelector('dialog[open]')) return
    event.preventDefault()
    const drawer = document.getElementById('node-drawer')
    if (drawer) {
      drawer.hidden = false
      drawer.dataset.open = 'true'
    }
    search?.focus()
    search?.select()
  })
  document.addEventListener('reddington:palette-changed', apply)
  apply()
  return { apply, palette }
}
