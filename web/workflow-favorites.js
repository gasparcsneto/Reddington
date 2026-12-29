const MAX_FAVORITES = 200
const prefix = 'reddington.workflow-favorites.v1:'

export function workflowFavorites(currentScope) {
  const key = () => prefix + currentScope()

  function read() {
    try {
      const stored = JSON.parse(localStorage.getItem(key()) ?? '[]')
      if (Array.isArray(stored) && stored.length <= MAX_FAVORITES) {
        return new Set(stored.filter(id => typeof id === 'string' && /^[A-Za-z0-9_-]{1,64}$/.test(id)))
      }
    } catch {
      // An unreadable preference cannot change the workflow catalog.
    }
    return new Set()
  }

  function toggle(id, scope) {
    if (scope !== currentScope()) throw new Error('The workspace changed. Open its workflow list again.')
    const ids = read()
    if (!ids.delete(id)) {
      if (ids.size >= MAX_FAVORITES) throw new Error('Remove one of your 200 favorites before adding another.')
      ids.add(id)
    }
    try {
      if (ids.size) localStorage.setItem(key(), JSON.stringify([...ids]))
      else localStorage.removeItem(key())
    } catch {
      throw new Error('This browser could not save workflow favorites.')
    }
  }

  function first(entries, ids = read()) {
    return [...entries.filter(entry => ids.has(entry.id)), ...entries.filter(entry => !ids.has(entry.id))]
  }

  return { currentScope, read, toggle, first }
}
