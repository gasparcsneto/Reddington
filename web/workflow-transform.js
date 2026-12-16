const paired = new Set(['default', 'add', 'concat', 'equal'])
const messages = {
  expression_missing: 'An expression input is missing.',
  expression_type: 'An expression received a value of the wrong type.',
  expression_range: 'An integer or sum exceeds the exact numeric range.',
  expression_budget: 'This transformation exceeds the evaluation limit.',
  payload_too_large: 'The transformation exceeds the JSON size limit.',
}

export function workflowTransformEditor({ apiFetch, parse, parseObject, markDirty }) {
  const byId = (id) => document.getElementById(id)
  const panel = byId('transform-fields')
  const assignments = byId('transform-assignments')
  const builder = byId('transform-builder')
  const field = byId('transform-field')
  const operation = byId('transform-operation')
  const preview = byId('transform-preview')
  const result = byId('transform-preview-output')
  const status = byId('transform-preview-status')
  const sample = byId('input')
  let pending

  function clearPreview() {
    pending?.abort()
    pending = undefined
    preview.disabled = false
    result.textContent = ''
    result.hidden = true
    status.textContent = ''
  }

  function checkedAssignments() {
    const source = assignments.value
    const payload = parseObject(source, 'Transform assignments')
    const levels = []
    let previous
    // The JSON parser validates the structure. Check keys before saving its normalized object.
    for (const [token] of source.matchAll(/"(?:[^"\\]|\\[\s\S])*"|[{}\[\]:]/g)) {
      if (token === '{') levels.push(new Set())
      else if (token === '[') levels.push(null)
      else if (token === '}' || token === ']') levels.pop()
      else if (token === ':') {
        const keys = levels.at(-1)
        const key = JSON.parse(previous)
        if (keys.has(key)) throw new Error('Use unique JSON keys for transform assignments.')
        keys.add(key)
      }
      previous = token
    }
    return payload
  }

  function operand(type, text) {
    if (type === 'literal') {
      try {
        return { op: 'literal', value: parse(text) }
      } catch {
        throw new Error('Enter a value in JSON.')
      }
    }
    let path
    try {
      path = JSON.parse(text)
    } catch {
      throw new Error('Enter a JSON list of field keys or array indices.')
    }
    const bytes = new TextEncoder()
    if (!Array.isArray(path) || path.length < 1 || path.length > 16 ||
      path.some(segment => !(typeof segment === 'string' && bytes.encode(segment).length <= 64 ||
        Number.isInteger(segment) && segment >= 0 && segment <= 65_535))) {
      throw new Error('Enter 1–16 JSON field keys or array indices.')
    }
    return { op: 'input', path: path.map(segment => typeof segment === 'string' ? { key: segment } : { index: segment }) }
  }

  function operandRow(id, fixed, shown) {
    byId(`transform-${id}-operand`).hidden = !shown
    byId(`transform-${id}-type-field`).hidden = Boolean(fixed)
    const type = byId(`transform-${id}-type`)
    const value = byId(`transform-${id}-value`)
    if (fixed) type.value = fixed
    value.placeholder = type.value === 'literal' ? '0' : '["items", 0, "price"]'
    byId(`transform-${id}-value-name`).textContent = type.value === 'literal'
      ? (id === 'right' ? 'Second JSON value' : 'JSON value')
      : (id === 'right' ? 'Second input path' : 'Input path')
  }

  function builderControls() {
    const pair = paired.has(operation.value)
    operandRow('left', pair ? undefined : operation.value, true)
    operandRow('right', undefined, pair)
  }

  operation.onchange = builderControls
  byId('transform-left-type').onchange = builderControls
  byId('transform-right-type').onchange = builderControls

  byId('transform-insert').onclick = () => {
    clearPreview()
    try {
      const key = field.value.trim()
      if (!key || new TextEncoder().encode(key).length > 64) throw new Error('Enter a field name of 1–64 UTF-8 bytes.')
      const values = checkedAssignments()
      if (Object.hasOwn(values, key)) throw new Error('That output field already has an assignment.')
      if (Object.keys(values).length >= 32) throw new Error('A transform can have up to 32 assignments.')
      const left = operand(byId('transform-left-type').value, byId('transform-left-value').value)
      let expression = left
      if (paired.has(operation.value)) {
        const right = operand(byId('transform-right-type').value, byId('transform-right-value').value)
        expression = operation.value === 'default'
          ? { op: 'default', value: left, fallback: right }
          : { op: operation.value, left, right }
      }
      assignments.value = JSON.stringify({ ...values, [key]: expression }, null, 2)
      markDirty()
      status.textContent = `Assignment added for ${key}.`
      assignments.focus()
    } catch (error) {
      status.textContent = error.message
    }
  }

  preview.onclick = async () => {
    if (pending || preview.hidden) return
    clearPreview()
    const controller = new AbortController()
    pending = controller
    preview.disabled = true
    try {
      checkedAssignments()
      parseObject(sample.value, 'Run input')
      const response = await apiFetch('/api/workflow-expressions/preview', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, signal: controller.signal,
        body: `{"assignments":${assignments.value},"input":${sample.value}}`,
      })
      const payload = parse(await response.text())
      if (controller.signal.aborted) return
      if (!response.ok) throw new Error(messages[payload?.error] ?? payload?.message ?? 'Transform preview failed.')
      result.textContent = JSON.stringify(payload.output, null, 2)
      result.hidden = false
      status.textContent = 'Preview evaluated with the current run input.'
    } catch (error) {
      if (!controller.signal.aborted) status.textContent = error.message
    } finally {
      if (pending === controller) {
        pending = undefined
        preview.disabled = false
        preview.focus()
      }
    }
  }

  assignments.oninput = () => { clearPreview(); markDirty() }
  sample.addEventListener('input', clearPreview)

  return {
    render(node, canPreview) {
      clearPreview()
      panel.hidden = !node
      assignments.value = node ? JSON.stringify(node.assignments, null, 2) : ''
      preview.hidden = !canPreview
      builder.open = false
      field.value = ''
      operation.value = 'input'
      byId('transform-left-value').value = ''
      byId('transform-right-value').value = ''
      byId('transform-right-type').value = 'literal'
      builderControls()
    },
    store(node) {
      if (node?.kind !== 'transform') return
      const value = checkedAssignments()
      if (JSON.stringify(value) !== JSON.stringify(node.assignments)) {
        node.assignments = value
        markDirty()
      }
    },
  }
}
