const byId = (id) => document.getElementById(id)

const DEFAULT_SCHEMA = {
  type: 'object',
  required: ['summary'],
  properties: { summary: { type: 'string' } },
}

export function outputSchemaStudio() {
  function fillInspector(node) {
    const section = byId('output-schema-fields')
    if (!section) return
    const active = node && ['llm', 'agent', 'router'].includes(node.kind)
    section.hidden = !active
    if (!active) return
    byId('output-schema-json').value = node.output_schema
      ? JSON.stringify(node.output_schema, null, 2)
      : ''
    byId('output-schema-repair').checked = Boolean(node.repair_on_invalid)
  }

  function readInspector(node) {
    if (!node || !['llm', 'agent', 'router'].includes(node.kind)) return
    const raw = byId('output-schema-json')?.value.trim() ?? ''
    if (raw) node.output_schema = JSON.parse(raw)
    else delete node.output_schema
    node.repair_on_invalid = Boolean(byId('output-schema-repair')?.checked)
    if (!node.repair_on_invalid) delete node.repair_on_invalid
  }

  function badge(output) {
    if (output?.schema_valid === true) return 'JSON ✓'
    if (output?.schema_valid === false) return 'JSON ✗'
    return null
  }

  function renderRun(run) {
    const panel = byId('output-schema-run')
    if (!panel) return
    const steps = (run?.steps ?? []).filter(step => step.output && 'schema_valid' in step.output)
    panel.hidden = steps.length === 0
    panel.replaceChildren()
    for (const step of steps) {
      const row = document.createElement('p')
      const mark = badge(step.output)
      row.textContent = `${step.node_id} · ${mark}${step.output.validation_errors?.length ? ` · ${step.output.validation_errors.join('; ')}` : ''}`
      panel.append(row)
    }
  }

  return { fillInspector, readInspector, badge, renderRun, defaultSchema: DEFAULT_SCHEMA }
}
