function lastOutput(run, nodeId) {
  const step = run?.steps?.find(item => item.node_id === nodeId)
  return step?.output ?? null
}

function containsSecret(value) {
  const encoded = JSON.stringify(value ?? '')
  return /(^|[^A-Za-z0-9])sk-/.test(encoded) || encoded.includes('Bearer ') || /api_key=/i.test(encoded) || /authorization:/i.test(encoded)
}

export function nodePinning({ getSelected, getRun, markDirty, draw, message }) {
  const panel = document.getElementById('pin-fields')
  const enabled = document.getElementById('pin-enabled')
  const payload = document.getElementById('pin-payload')
  const status = document.getElementById('pin-status')

  function setStatus(text, error = false) {
    if (!status) return
    status.textContent = text
    status.dataset.error = String(error)
  }

  function fillInspector(node) {
    if (!panel) return
    panel.hidden = !node
    if (!node) return
    if (enabled) enabled.checked = Boolean(node.pin_enabled)
    if (payload) payload.value = node.pinned_output !== undefined ? JSON.stringify(node.pinned_output, null, 2) : ''
    setStatus(node.pin_enabled ? 'Pinned output will short-circuit live execution.' : 'Pin a mock payload to skip slow or paid calls.')
  }

  function storeInspector() {
    const node = getSelected()
    if (!node || !payload) return
    const text = payload.value.trim()
    if (!text) {
      if (node.pinned_output !== undefined || node.pin_enabled) {
        delete node.pinned_output
        node.pin_enabled = false
        markDirty()
      }
      return
    }
    let parsed
    try {
      parsed = JSON.parse(text)
    } catch {
      throw new Error('Pinned output must be valid JSON.')
    }
    if (containsSecret(parsed)) throw new Error('Pinned output cannot include raw secret material.')
    const nextEnabled = Boolean(enabled?.checked)
    if (JSON.stringify(node.pinned_output) !== JSON.stringify(parsed) || Boolean(node.pin_enabled) !== nextEnabled) {
      node.pinned_output = parsed
      node.pin_enabled = nextEnabled
      markDirty()
    }
  }

  function pinLastOutput() {
    const node = getSelected()
    if (!node) throw new Error('Select a node before pinning output.')
    const output = lastOutput(getRun(), node.id)
    if (output == null) throw new Error('Run the workflow first so this node has an output to pin.')
    if (containsSecret(output)) throw new Error('The last output contains secret material and cannot be pinned.')
    node.pinned_output = output
    node.pin_enabled = true
    markDirty()
    fillInspector(node)
    draw()
    message(`Pinned last output for ${node.id}.`)
  }

  function unpinSelected() {
    const node = getSelected()
    if (!node) throw new Error('Select a node before unpinning.')
    node.pin_enabled = false
    delete node.pinned_output
    markDirty()
    fillInspector(node)
    draw()
    message(`Unpinned ${node.id}.`)
  }

  function unpinAll(nodes) {
    let count = 0
    for (const node of nodes ?? []) {
      if (node.pin_enabled || node.pinned_output !== undefined) {
        node.pin_enabled = false
        delete node.pinned_output
        count += 1
      }
    }
    if (count) markDirty()
    fillInspector(getSelected())
    draw()
    message(count ? `Unpinned ${count} node${count === 1 ? '' : 's'}.` : 'No pinned nodes to clear.')
  }

  document.getElementById('pin-last-output')?.addEventListener('click', () => {
    try { pinLastOutput() } catch (error) { setStatus(error.message, true) }
  })
  document.getElementById('pin-unpin')?.addEventListener('click', () => {
    try { unpinSelected() } catch (error) { setStatus(error.message, true) }
  })
  enabled?.addEventListener('change', () => {
    try { storeInspector(); draw() } catch (error) { setStatus(error.message, true) }
  })

  return { fillInspector, storeInspector, pinLastOutput, unpinSelected, unpinAll }
}
