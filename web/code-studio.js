const byId = (id) => document.getElementById(id)

const DEFAULT_SCRIPT = `payload = dict(input)
result = {
    "prompt": payload.get("prompt", ""),
    "keys": sorted(payload.keys()),
}
`

export function codeStudio({ request, scoped, message }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      language: 'python',
      timeout_ms: 2000,
      script: DEFAULT_SCRIPT,
    }
  }

  function badges(node) {
    const script = node.code?.script ?? ''
    const preview = script.split('\n').map(line => line.trim()).find(Boolean) ?? 'python'
    return ['PYTHON', preview.slice(0, 28)]
  }

  function fillInspector(node) {
    const section = byId('code-fields')
    if (!section) return
    const active = node?.kind === 'code'
    section.hidden = !active
    if (!active) return
    const binding = node.code ?? defaultBinding()
    byId('code-timeout').value = binding.timeout_ms ?? 2000
    byId('code-script').value = binding.script ?? DEFAULT_SCRIPT
    byId('code-static-data').checked = binding.static_data === true
    if (!byId('code-sample-input').value.trim()) {
      byId('code-sample-input').value = '{\n  "prompt": "hello studio"\n}'
    }
  }

  function readInspector() {
    const timeout = Number(byId('code-timeout')?.value || 2000)
    return {
      language: 'python',
      timeout_ms: Number.isFinite(timeout) ? timeout : 2000,
      script: byId('code-script')?.value ?? DEFAULT_SCRIPT,
      ...(byId('code-static-data')?.checked ? { static_data: true } : {}),
    }
  }

  async function testSnippet() {
    if (state.testing) return
    const script = byId('code-script')?.value ?? ''
    let input
    try {
      input = JSON.parse(byId('code-sample-input')?.value || '{}')
    } catch {
      throw new Error('Sample input must be valid JSON.')
    }
    if (!input || typeof input !== 'object' || Array.isArray(input)) {
      throw new Error('Sample input must be a JSON object.')
    }
    const timeout = Number(byId('code-timeout')?.value || 2000)
    state.testing = true
    const preview = byId('code-test-result')
    preview.textContent = 'Running sandboxed snippet…'
    try {
      const result = await request(scoped('/api/nodes/code/test'), {
        script,
        input,
        timeout_ms: timeout,
        static_data: byId('code-static-data')?.checked === true,
      })
      preview.textContent = JSON.stringify(result, null, 2)
      if (result.ok) message(`Snippet finished in ${result.duration_ms} ms.`)
      else message(result.error || 'Snippet failed.', true)
      return result
    } finally {
      state.testing = false
    }
  }

  return { defaultBinding, badges, fillInspector, readInspector, testSnippet }
}
