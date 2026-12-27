const byId = (id) => document.getElementById(id)

export function dataTableStudio({ request, scoped, message }) {
  const state = { testing: false, tables: [] }

  function defaultBinding() {
    return {
      table_name: 'research_crm',
      operation: 'upsert',
      key_field: 'url',
      record_template: {
        title: '{{input.title}}',
        url: '{{input.url}}',
        summary: '{{input.reply}}',
      },
      filter_field: '',
      filter_value: '',
      limit: 50,
      auto_create: true,
    }
  }

  function badges(node) {
    const binding = node.data_table ?? defaultBinding()
    const operation = (binding.operation ?? 'insert').toUpperCase()
    return [`TABLE • ${operation}`]
  }

  function fillTableList() {
    const list = byId('data-table-name-list')
    if (!list) return
    list.replaceChildren()
    for (const table of state.tables) {
      const option = document.createElement('option')
      option.value = table.name
      option.label = `${table.name} · ${table.row_count ?? 0} rows`
      list.append(option)
    }
  }

  async function refreshTables() {
    try {
      const payload = await request(scoped('/api/tables'), undefined, 'GET')
      state.tables = payload.tables ?? []
      fillTableList()
    } catch {
      state.tables = []
    }
    return state.tables
  }

  function fillInspector(node) {
    const section = byId('data-table-fields')
    if (!section) return
    const active = node?.kind === 'data_table'
    section.hidden = !active
    if (!active) return
    const binding = node.data_table ?? defaultBinding()
    byId('data-table-name').value = binding.table_name ?? ''
    byId('data-table-operation').value = binding.operation ?? 'insert'
    byId('data-table-key-field').value = binding.key_field ?? ''
    byId('data-table-record').value = JSON.stringify(binding.record_template ?? defaultBinding().record_template, null, 2)
    byId('data-table-filter-field').value = binding.filter_field ?? ''
    byId('data-table-filter-value').value = binding.filter_value ?? ''
    byId('data-table-limit').value = binding.limit ?? 50
    byId('data-table-auto-create').checked = binding.auto_create !== false
    refreshTables()
  }

  function readInspector() {
    let record = defaultBinding().record_template
    try {
      record = JSON.parse(byId('data-table-record')?.value || '{}')
    } catch {
      throw new Error('Record template must be valid JSON.')
    }
    const key = byId('data-table-key-field')?.value.trim() ?? ''
    const filterField = byId('data-table-filter-field')?.value.trim() ?? ''
    const filterValue = byId('data-table-filter-value')?.value ?? ''
    return {
      table_name: byId('data-table-name')?.value.trim() ?? '',
      operation: byId('data-table-operation')?.value ?? 'insert',
      key_field: key || undefined,
      record_template: record,
      filter_field: filterField || undefined,
      filter_value: filterValue || undefined,
      limit: Number(byId('data-table-limit')?.value ?? 50),
      auto_create: Boolean(byId('data-table-auto-create')?.checked),
    }
  }

  function renderPreview(result) {
    const card = byId('data-table-preview-card')
    const json = byId('data-table-test-result')
    if (json) json.textContent = JSON.stringify(result, null, 2)
    if (!card) return
    card.hidden = false
    card.replaceChildren()
    const heading = document.createElement('strong')
    heading.textContent = result.ok
      ? `PREVIEW · ${result.table_name || 'table'} · ${result.operation || 'action'}`
      : 'Table action failed'
    const meta = document.createElement('p')
    meta.textContent = result.ok
      ? `${result.count ?? 0} row(s)`
      : (result.error || 'Data table action failed')
    const snippet = document.createElement('pre')
    snippet.textContent = JSON.stringify(result.rows ?? result.row ?? {}, null, 2)
    card.append(heading, meta, snippet)
  }

  async function testAction() {
    if (state.testing) return
    const binding = readInspector()
    state.testing = true
    const preview = byId('data-table-test-result')
    if (preview) preview.textContent = 'Previewing table action…'
    try {
      const result = await request(scoped('/api/nodes/data_table/test'), {
        ...binding,
        apply: false,
        input: { title: 'Acme Robotics', url: 'https://example.com/acme', reply: 'standard lead' },
      })
      renderPreview(result)
      if (result.ok) message('Data table preview ready. No changes saved.')
      else message(result.error || 'Data table action failed.', true)
      await refreshTables()
      return result
    } finally {
      state.testing = false
    }
  }

  return { defaultBinding, badges, fillInspector, readInspector, testAction, refreshTables }
}
