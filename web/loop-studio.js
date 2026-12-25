const byId = (id) => document.getElementById(id)

const DEFAULT_TEMPLATE = '{"id":"{{item.id}}","summary":"{{item.text}}","index":{{index}}}'
const DEFAULT_SCRIPT = `payload = dict(input)
raw = payload.get("item", payload)
try:
    item = dict(raw)
except (TypeError, ValueError):
    item = {"id": raw}
result = {
    "id": item.get("id"),
    "index": payload.get("index", 0),
    "label": "classified",
}
`

export function loopStudio({ providers, picker }) {
  function defaultBinding() {
    return {
      items_path: 'items',
      item_var: 'item',
      mode: 'sequential',
      max_iterations: 25,
      action_kind: 'template',
      continue_on_error: true,
      template: DEFAULT_TEMPLATE,
      fallback_items: [{ id: 'demo', text: 'standalone item' }],
    }
  }

  function badges(node) {
    const binding = node.loop ?? defaultBinding()
    const mode = (binding.mode ?? 'sequential') === 'parallel' ? 'PAR' : 'SEQ'
    const cap = binding.max_iterations ?? 25
    const action = (binding.action_kind ?? 'template').toUpperCase()
    return [`FOR-EACH · ${mode} · MAX ${cap}`, action]
  }

  function fillInspector(node) {
    const section = byId('loop-fields')
    if (!section) return
    const active = node?.kind === 'loop'
    section.hidden = !active
    if (!active) return
    const binding = node.loop ?? defaultBinding()
    byId('loop-items-path').value = binding.items_path ?? 'items'
    byId('loop-item-var').value = binding.item_var ?? 'item'
    byId('loop-mode').value = binding.mode ?? 'sequential'
    byId('loop-max-iterations').value = binding.max_iterations ?? 25
    byId('loop-action-kind').value = binding.action_kind ?? 'template'
    byId('loop-continue-on-error').checked = binding.continue_on_error !== false
    byId('loop-template').value = binding.template ?? DEFAULT_TEMPLATE
    byId('loop-code-script').value = binding.code?.script ?? DEFAULT_SCRIPT
    byId('loop-prompt').value = binding.prompt ?? 'Classify {{item}}'
    byId('loop-fallback-items').value = JSON.stringify(binding.fallback_items ?? [], null, 2)
    fillProviders(binding.provider_id ?? binding.router?.provider_chain?.[0] ?? '')
    syncActionFields()
  }

  function readInspector() {
    const action = byId('loop-action-kind')?.value ?? 'template'
    const next = {
      items_path: byId('loop-items-path')?.value.trim() ?? 'items',
      item_var: byId('loop-item-var')?.value.trim() || 'item',
      mode: byId('loop-mode')?.value ?? 'sequential',
      max_iterations: Number(byId('loop-max-iterations')?.value || 25),
      action_kind: action,
      continue_on_error: Boolean(byId('loop-continue-on-error')?.checked),
    }
    const fallback = byId('loop-fallback-items')?.value.trim()
    if (fallback) next.fallback_items = JSON.parse(fallback)
    if (action === 'template') next.template = byId('loop-template')?.value ?? DEFAULT_TEMPLATE
    if (action === 'code') {
      next.code = {
        language: 'python',
        timeout_ms: 2000,
        script: byId('loop-code-script')?.value ?? DEFAULT_SCRIPT,
      }
    }
    if (action === 'llm') {
      next.provider_id = byId('loop-provider')?.value || 'llama-local'
      next.prompt = byId('loop-prompt')?.value || 'Classify {{item}}'
    }
    if (action === 'router') {
      const provider = byId('loop-provider')?.value || 'llama-local'
      next.router = {
        strategy: 'fallback_chain',
        provider_chain: [provider],
        fallback_on_refusal: true,
        prompt: byId('loop-prompt')?.value || 'Classify {{item}}',
      }
    }
    return next
  }

  function fillProviders(selected) {
    const select = byId('loop-provider')
    if (!select) return
    const list = providers?.providers?.() ?? providers?.list?.() ?? []
    select.replaceChildren()
    for (const provider of list) {
      const option = document.createElement('option')
      option.value = provider.id
      const klass = provider.classification ?? 'standard'
      option.textContent = `${provider.name ?? provider.id} · ${klass}`
      option.dataset.classification = klass
      select.append(option)
    }
    if (![...select.options].some(option => option.value === 'llama-local')) {
      const option = document.createElement('option')
      option.value = 'llama-local'
      option.textContent = 'llama-local · standard'
      select.append(option)
    }
    if (selected) select.value = selected
    picker?.decorateSelect?.(select)
  }

  function syncActionFields() {
    const action = byId('loop-action-kind')?.value ?? 'template'
    byId('loop-template-control').hidden = action !== 'template'
    byId('loop-code-control').hidden = action !== 'code'
    byId('loop-provider-control').hidden = action !== 'llm' && action !== 'router'
    byId('loop-prompt-control').hidden = action !== 'llm' && action !== 'router'
  }

  function renderRun(run) {
    const panel = byId('loop-results-inspector')
    if (!panel) return
    const step = run?.steps?.find(item => item.output?.kind === 'loop' || Array.isArray(item.output?.results))
    panel.hidden = !step
    if (!step) return
    const output = step.output ?? {}
    panel.replaceChildren()
    const summary = document.createElement('p')
    summary.textContent = `Processed ${output.processed ?? 0} / ${output.items_total ?? 0} · succeeded ${output.succeeded ?? 0} · failed ${output.failed ?? 0}${output.truncated ? ' · truncated' : ''}`
    panel.append(summary)
    for (const item of output.results ?? []) {
      const row = document.createElement('pre')
      row.textContent = `#${item.index} · ${item.status} · ${item.duration_ms ?? 0} ms\n${JSON.stringify(item.output ?? item.error, null, 2)}`
      panel.append(row)
    }
  }

  byId('loop-action-kind')?.addEventListener('change', syncActionFields)

  return { defaultBinding, badges, fillInspector, readInspector, renderRun, syncActionFields }
}
