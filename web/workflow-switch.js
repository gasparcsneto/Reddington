const byId = (id) => document.getElementById(id)
const maxRules = 8
const fixedPorts = new Set(['main', 'true', 'false'])
const identifier = /^[A-Za-z0-9_-]{1,64}$/

export function switchPorts(node) {
  return [...node.routes.map(({ port }) => port), node.fallback_port]
}

function labeled(text, control) {
  const label = document.createElement('label')
  label.textContent = text
  label.append(control)
  return label
}

function textInput(value) {
  const input = document.createElement('input')
  input.value = value
  input.spellcheck = false
  input.autocomplete = 'off'
  return input
}

export function workflowSwitchEditor({ readPredicate, edges, updateGraph, action }) {
  const section = byId('switch-fields')
  const container = byId('switch-rules')
  const fallback = byId('switch-fallback')
  const validation = byId('switch-validation')
  const add = byId('switch-add-rule')
  let active = null
  let fields = []

  function store(node) {
    if (node !== active || !active) return
    try {
      const names = fields.map(({ name }) => name.value).concat(fallback.value)
      if (new Set(names).size !== names.length || names.some(port => !identifier.test(port) || fixedPorts.has(port))) {
        throw new Error('Use distinct route names with 1–64 letters, digits, hyphens or underscores. The names main, true and false are reserved.')
      }
      const routes = fields.map(({ name, comparison, path, literal }) => ({
        port: name.value, predicate: readPredicate(comparison.value, path.value, literal.value),
      }))
      validation.textContent = ''
      if (node.fallback_port === fallback.value && JSON.stringify(node.routes) === JSON.stringify(routes)) return
      const renamed = new Map(switchPorts(node).map((port, index) => [port, names[index]]))
      for (const edge of edges()) {
        if (edge.from === node.id && renamed.has(edge.from_route)) edge.from_route = renamed.get(edge.from_route)
      }
      node.routes = routes
      node.fallback_port = fallback.value
      updateGraph(node)
    } catch (error) {
      validation.textContent = error.message
      throw error
    }
  }

  function button(label, operation, disabled) {
    const control = document.createElement('button')
    control.textContent = label
    control.type = 'button'
    control.disabled = disabled
    control.onclick = action(operation)
    return control
  }

  function refresh(node, index) {
    updateGraph(node)
    render(node)
    fields[index].name.focus()
  }

  function move(node, from, to) {
    store(node)
    const [rule] = node.routes.splice(from, 1)
    node.routes.splice(to, 0, rule)
    refresh(node, to)
  }

  function render(node) {
    active = node
    fields = []
    section.hidden = !node
    container.replaceChildren()
    validation.textContent = ''
    if (!node) return
    fallback.value = node.fallback_port
    fallback.onchange = action(() => store(node))
    add.disabled = node.routes.length >= maxRules
    node.routes.forEach(({ port, predicate }, index) => {
      const group = document.createElement('fieldset')
      const title = document.createElement('legend')
      title.textContent = `Rule ${index + 1}`
      const name = textInput(port)
      name.maxLength = 64
      const path = textInput(JSON.stringify(predicate.path))
      const comparison = document.createElement('select')
      comparison.add(new Option('Exists', 'exists'))
      comparison.add(new Option('Equals', 'eq'))
      comparison.add(new Option('Greater than', 'gt'))
      comparison.add(new Option('Less than', 'lt'))
      comparison.value = predicate.op
      const literal = textInput(predicate.op === 'exists' ? '' : JSON.stringify(predicate.value))
      const literalLabel = labeled('Compare with (JSON)', literal)
      literalLabel.hidden = predicate.op === 'exists'
      for (const field of [name, path, literal]) field.onchange = action(() => store(node))
      comparison.onchange = action(() => {
        literalLabel.hidden = comparison.value === 'exists'
        literal.value = comparison.value === 'eq' ? 'true' : '0'
        store(node)
      })
      const controls = document.createElement('div')
      controls.className = 'switch-rule-actions'
      controls.append(
        button('Move earlier', () => move(node, index, index - 1), index === 0),
        button('Move later', () => move(node, index, index + 1), index === node.routes.length - 1),
        button('Remove rule', () => {
          store(node)
          const current = node.routes[index].port
          if (edges().some(edge => edge.from === node.id && edge.from_route === current)) {
            validation.textContent = 'Reconnect the destinations of this route before removing it.'
            return
          }
          node.routes.splice(index, 1)
          refresh(node, Math.min(index, node.routes.length - 1))
        }, node.routes.length === 1),
      )
      group.append(title, labeled('Route name', name), labeled('Field path (JSON list)', path),
                   labeled('Comparison', comparison), literalLabel, controls)
      container.append(group)
      fields.push({ name, path, comparison, literal })
    })
  }

  add.onclick = action(() => {
    const node = active
    if (!node || node.routes.length >= maxRules) return
    store(node)
    const used = new Set(switchPorts(node))
    let number = node.routes.length + 1
    while (used.has(`route-${number}`)) number++
    node.routes.push({ port: `route-${number}`, predicate: { op: 'exists', path: ['value'] } })
    refresh(node, node.routes.length - 1)
  })

  return { render, store }
}
