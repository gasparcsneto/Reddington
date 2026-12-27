const byId = (id) => document.getElementById(id)

function download(filename, text, type) {
  const blob = new Blob([text], { type })
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = filename
  link.click()
  URL.revokeObjectURL(url)
}

export function tablesManager({ request, scoped, message }) {
  const state = { tables: [], selected: null, rows: [], query: '' }

  async function refresh() {
    const payload = await request(scoped('/api/tables'), undefined, 'GET')
    state.tables = payload.tables ?? []
    if (state.selected && !state.tables.some(table => table.id === state.selected)) {
      state.selected = state.tables[0]?.id ?? null
    }
    if (!state.selected && state.tables[0]) state.selected = state.tables[0].id
    if (state.selected) await loadRows()
    else state.rows = []
    return payload
  }

  async function loadRows() {
    if (!state.selected) {
      state.rows = []
      return
    }
    const params = new URLSearchParams()
    if (state.query) params.set('q', state.query)
    params.set('limit', '200')
    const payload = await request(scoped(`/api/tables/${encodeURIComponent(state.selected)}/rows?${params}`), undefined, 'GET')
    state.rows = payload.rows ?? []
  }

  function selectedTable() {
    return state.tables.find(table => table.id === state.selected) ?? null
  }

  function columnsFor(table, rows) {
    const names = []
    for (const column of table?.columns ?? []) {
      if (!names.includes(column.name)) names.push(column.name)
    }
    for (const row of rows) {
      for (const key of Object.keys(row.row ?? {})) {
        if (!names.includes(key)) names.push(key)
      }
    }
    return names
  }

  function cellText(value) {
    if (value == null) return ''
    return typeof value === 'string' ? value : JSON.stringify(value)
  }

  // The form is drawn in the Explorer and in the drawer at once: each reads its own fields.
  // Reading them by id took the first form's, so the other one answered "Enter a table name."
  async function createTable(form) {
    const field = name => (form?.querySelector(`[data-field="${name}"]`) ?? byId(`tables-create-${name}`))?.value.trim()
    const name = field('name')
    const description = field('description') ?? ''
    const columnsText = field('columns') || 'title, url, summary'
    if (!name) throw new Error('Enter a table name.')
    const columns = columnsText.split(',').map(item => item.trim()).filter(Boolean).map(column => ({ name: column, type: 'string' }))
    await request(scoped('/api/tables'), { name, description, columns })
    message(`Created table ${name}.`)
    await refresh()
    renderAll()
  }

  async function addRow() {
    const table = selectedTable()
    if (!table) throw new Error('Select a table first.')
    const raw = byId('tables-add-row')?.value.trim() || '{}'
    let row
    try {
      row = JSON.parse(raw)
    } catch {
      throw new Error('New row must be valid JSON.')
    }
    await request(`/api/tables/${encodeURIComponent(table.id)}/rows`, { row })
    message('Row inserted.')
    await refresh()
    renderAll()
  }

  async function exportRows(format) {
    const table = selectedTable()
    if (!table) throw new Error('Select a table first.')
    const params = new URLSearchParams()
    if (state.query) params.set('q', state.query)
    params.set('limit', '500')
    params.set('format', format)
    const path = scoped(`/api/tables/${encodeURIComponent(table.id)}/rows?${params}`)
    if (format === 'csv') {
      // `request` carries the session when sign-in is on; the CSV is returned as text.
      download(`${table.name}.csv`, await request(path, undefined, 'GET', undefined, text => text), 'text/csv;charset=utf-8')
      message('CSV export ready.')
      return
    }
    const payload = await request(path, undefined, 'GET')
    download(`${table.name}.json`, JSON.stringify(payload.rows ?? [], null, 2), 'application/json')
    message('JSON export ready.')
  }

  function renderCreateForm(host) {
    const create = document.createElement('form')
    create.className = 'tables-create'
    create.innerHTML = `
      <label>Table name <input id="tables-create-name" data-field="name" maxlength="64" placeholder="research_crm"></label>
      <label>Description <input id="tables-create-description" data-field="description" maxlength="240" placeholder="Research CRM"></label>
      <label>Columns <input id="tables-create-columns" data-field="columns" placeholder="title, url, summary"></label>
      <button type="submit">Create table</button>
    `
    create.addEventListener('submit', (event) => {
      event.preventDefault()
      createTable(create).catch(error => message(error.message, true))
    })
    host.append(create)
  }

  function renderTableList(host, { compact = false } = {}) {
    const list = document.createElement('div')
    list.className = 'tables-list'
    if (!state.tables.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No workspace tables yet. Create one or run a data_table node.'
      list.append(empty)
    }
    for (const table of state.tables) {
      const card = document.createElement('button')
      card.type = 'button'
      card.className = 'explorer-item tables-item'
      card.dataset.kind = 'data_table'
      card.dataset.tableId = table.id
      card.setAttribute('aria-pressed', String(state.selected === table.id))
      const title = document.createElement('strong')
      title.textContent = table.name
      const meta = document.createElement('span')
      meta.textContent = `${table.row_count ?? 0} rows · ${(table.columns ?? []).map(column => column.name).join(', ') || 'no columns'}`
      card.append(title, meta)
      card.addEventListener('click', async () => {
        state.selected = table.id
        await loadRows()
        renderAll()
        if (!compact) return
        open().catch(error => message(error.message, true))
      })
      list.append(card)
    }
    host.append(list)
  }

  function renderRowCards(host) {
    const table = selectedTable()
    if (!table) return
    const cards = document.createElement('div')
    cards.className = 'tables-row-cards'
    cards.id = 'tables-explorer-rows'
    if (!state.rows.length) {
      const empty = document.createElement('p')
      empty.className = 'explorer-empty'
      empty.textContent = 'No rows in this table yet.'
      cards.append(empty)
    }
    for (const row of state.rows) {
      const card = document.createElement('article')
      card.className = 'tables-row-card explorer-item'
      card.dataset.kind = 'data_table'
      const title = document.createElement('strong')
      title.textContent = row.row?.title || row.row?.url || row.id
      const meta = document.createElement('span')
      meta.textContent = Object.entries(row.row ?? {}).map(([key, value]) => `${key}: ${cellText(value)}`).join(' · ')
      card.append(title, meta)
      cards.append(card)
    }
    host.append(cards)
  }

  function renderGrid(host) {
    const table = selectedTable()
    if (!table) return
    const toolbar = document.createElement('div')
    toolbar.className = 'tables-toolbar'
    const search = document.createElement('input')
    search.id = 'tables-search'
    search.type = 'search'
    search.placeholder = 'Search rows'
    search.value = state.query
    search.addEventListener('change', async () => {
      state.query = search.value.trim()
      await loadRows()
      renderAll()
    })
    const csv = document.createElement('button')
    csv.type = 'button'
    csv.id = 'tables-export-csv'
    csv.textContent = 'Export CSV'
    csv.addEventListener('click', () => exportRows('csv').catch(error => message(error.message, true)))
    const json = document.createElement('button')
    json.type = 'button'
    json.id = 'tables-export-json'
    json.textContent = 'Export JSON'
    json.addEventListener('click', () => exportRows('json').catch(error => message(error.message, true)))
    const remove = document.createElement('button')
    remove.type = 'button'
    remove.textContent = 'Delete table'
    remove.addEventListener('click', async () => {
      await request(`/api/tables/${encodeURIComponent(table.id)}`, undefined, 'DELETE')
      state.selected = null
      message(`Deleted table ${table.name}.`)
      await refresh()
      renderAll()
    })
    toolbar.append(search, csv, json, remove)
    host.append(toolbar)

    const scroller = document.createElement('div')
    scroller.className = 'tables-grid-wrap'
    const grid = document.createElement('table')
    grid.className = 'tables-grid'
    grid.id = 'tables-grid'
    const columns = columnsFor(table, state.rows)
    const head = document.createElement('thead')
    const headRow = document.createElement('tr')
    const idHead = document.createElement('th')
    idHead.textContent = 'id'
    headRow.append(idHead)
    for (const column of columns) {
      const cell = document.createElement('th')
      cell.textContent = column
      headRow.append(cell)
    }
    const actions = document.createElement('th')
    actions.textContent = ''
    headRow.append(actions)
    head.append(headRow)
    grid.append(head)
    const body = document.createElement('tbody')
    for (const row of state.rows) {
      const tr = document.createElement('tr')
      const idCell = document.createElement('td')
      idCell.textContent = row.id
      tr.append(idCell)
      for (const column of columns) {
        const cell = document.createElement('td')
        cell.textContent = cellText(row.row?.[column] ?? '')
        tr.append(cell)
      }
      const cell = document.createElement('td')
      const del = document.createElement('button')
      del.type = 'button'
      del.textContent = 'Delete'
      del.addEventListener('click', async () => {
        await request(`/api/tables/${encodeURIComponent(table.id)}/rows/${encodeURIComponent(row.id)}`, undefined, 'DELETE')
        message('Row deleted.')
        await refresh()
        renderAll()
      })
      cell.append(del)
      tr.append(cell)
      body.append(tr)
    }
    grid.append(body)
    scroller.append(grid)
    host.append(scroller)

    const add = document.createElement('form')
    add.className = 'tables-add-row'
    add.innerHTML = `
      <label>Add row JSON
        <textarea id="tables-add-row" rows="3" spellcheck="false">{ "title": "Acme Robotics", "url": "https://example.com/acme" }</textarea>
      </label>
      <button type="submit">Add row</button>
    `
    add.addEventListener('submit', (event) => {
      event.preventDefault()
      addRow().catch(error => message(error.message, true))
    })
    host.append(add)
  }

  function renderExplorer(host) {
    if (!host) return
    host.replaceChildren()
    const wrap = document.createElement('div')
    wrap.className = 'tables-manager tables-manager-compact'
    wrap.id = 'tables-manager'
    renderCreateForm(wrap)
    renderTableList(wrap, { compact: true })
    const table = selectedTable()
    if (table) {
      const openGrid = document.createElement('button')
      openGrid.type = 'button'
      openGrid.id = 'tables-open-grid'
      openGrid.textContent = 'Open Tables Grid'
      openGrid.addEventListener('click', () => open().catch(error => message(error.message, true)))
      wrap.append(openGrid)
      const csv = document.createElement('button')
      csv.type = 'button'
      csv.id = 'tables-export-csv-explorer'
      csv.textContent = 'Export CSV'
      csv.addEventListener('click', () => exportRows('csv').catch(error => message(error.message, true)))
      wrap.append(csv)
      renderRowCards(wrap)
    }
    host.append(wrap)
  }

  function renderDrawer() {
    const host = byId('tables-manager-body')
    const summary = byId('tables-drawer-summary')
    if (summary) {
      const table = selectedTable()
      summary.textContent = table
        ? `${table.name} · ${table.row_count ?? state.rows.length} rows`
        : 'Create a workspace table or run a data_table node.'
    }
    if (!host) return
    host.replaceChildren()
    renderCreateForm(host)
    renderTableList(host)
    renderGrid(host)
  }

  function renderAll() {
    const explorer = byId('explorer-list')
    if (explorer && explorer.querySelector('.tables-manager')) renderExplorer(explorer)
    if (!byId('tables-manager-drawer')?.hidden) renderDrawer()
  }

  async function open() {
    const drawer = byId('tables-manager-drawer')
    if (drawer) drawer.hidden = false
    await refresh()
    renderDrawer()
    // The Explorer is redrawn only when it is showing the tables: opening the drawer used to
    // replace whichever Explorer tab was open with the table list.
    const explorer = byId('explorer-list')
    if (explorer?.querySelector('.tables-manager')) renderExplorer(explorer)
  }

  function close() {
    const drawer = byId('tables-manager-drawer')
    if (drawer) drawer.hidden = true
  }

  function bind() {
    byId('tables-manager-open')?.addEventListener('click', () => open().catch(error => message(error.message, true)))
    byId('tables-manager-close')?.addEventListener('click', close)
  }

  bind()

  return { refresh, renderExplorer, open, close }
}
