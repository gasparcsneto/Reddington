const byId = (id) => document.getElementById(id)

const DEFAULT_SAMPLE = 'Contact ana.silva@example.com, CPF 529.982.247-25, card 4111111111111111, token AKIAIOSFODNN7EXAMPLE.'

export function guardrailStudio({ request, scoped, message }) {
  const state = { testing: false }

  function defaultBinding() {
    return {
      redact_pii: true,
      blocked_patterns: [],
      required_patterns: [],
      max_length: 4000,
      action: 'redact',
    }
  }

  function badges(node) {
    const binding = node.guardrail ?? defaultBinding()
    const action = String(binding.action ?? 'redact').toUpperCase()
    const chips = [`GUARDRAIL · ${action}`]
    if (binding.redact_pii !== false) chips.push('PII')
    if ((binding.blocked_patterns ?? []).length) chips.push(`BLOCK ${(binding.blocked_patterns ?? []).length}`)
    return chips
  }

  function fillInspector(node) {
    const section = byId('guardrail-fields')
    if (!section) return
    const active = node?.kind === 'guardrail'
    section.hidden = !active
    if (!active) return
    const binding = node.guardrail ?? defaultBinding()
    byId('guardrail-redact-pii').checked = binding.redact_pii !== false
    byId('guardrail-blocked').value = (binding.blocked_patterns ?? []).join('\n')
    byId('guardrail-required').value = (binding.required_patterns ?? []).join('\n')
    byId('guardrail-max-length').value = binding.max_length ?? ''
    byId('guardrail-action').value = binding.action ?? 'redact'
    if (!byId('guardrail-sample').value.trim()) {
      byId('guardrail-sample').value = DEFAULT_SAMPLE
    }
  }

  function lines(id) {
    return (byId(id)?.value ?? '')
      .split('\n')
      .map(item => item.trim())
      .filter(Boolean)
  }

  function readInspector() {
    const maxLength = byId('guardrail-max-length')?.value.trim()
    const next = {
      redact_pii: Boolean(byId('guardrail-redact-pii')?.checked),
      blocked_patterns: lines('guardrail-blocked'),
      required_patterns: lines('guardrail-required'),
      action: byId('guardrail-action')?.value ?? 'redact',
    }
    if (maxLength) next.max_length = Number(maxLength)
    return next
  }

  async function testPolicy() {
    if (state.testing) return
    const binding = readInspector()
    const text = byId('guardrail-sample')?.value ?? ''
    state.testing = true
    const preview = byId('guardrail-test-result')
    preview.textContent = 'Running policy dry-run…'
    try {
      const result = await request(scoped('/api/nodes/guardrail/test'), {
        text,
        input: { prompt: text, text },
        ...binding,
      })
      preview.textContent = JSON.stringify(result, null, 2)
      if (result.ok) message(`Policy ${result.action} finished in ${result.duration_ms} ms.`)
      else message(result.error || 'Policy blocked the sample.', true)
      return result
    } finally {
      state.testing = false
    }
  }

  return { defaultBinding, badges, fillInspector, readInspector, testPolicy }
}
