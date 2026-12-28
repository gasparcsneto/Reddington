const modes = ['canvas', 'split', 'chat']

export function studioViews() {
  const workspace = document.getElementById('workspace')
  const buttons = [...document.querySelectorAll('[data-studio-view]')]
  const state = { mode: 'canvas' }
  const listeners = new Set()

  function apply(mode) {
    if (!modes.includes(mode)) return
    const changed = state.mode !== mode
    state.mode = mode
    workspace.dataset.view = mode
    const workbench = document.querySelector('.workbench')
    if (workbench) workbench.dataset.view = mode
    for (const button of buttons) {
      button.setAttribute('aria-pressed', String(button.dataset.studioView === mode))
    }
    const canvas = document.querySelector('.canvas-viewport')
    const chat = document.getElementById('studio-chat')
    if (canvas) canvas.hidden = mode === 'chat'
    if (chat) chat.hidden = mode === 'canvas'
    if (changed) for (const listener of listeners) listener(mode)
  }

  for (const button of buttons) {
    button.onclick = () => apply(button.dataset.studioView)
  }
  apply('canvas')

  return {
    mode: () => state.mode,
    apply,
    onChange: listener => listeners.add(listener),
  }
}
