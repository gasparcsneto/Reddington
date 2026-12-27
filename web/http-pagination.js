// Pagination of an HTTP node: the step asks for page after page and hands on
// the items of all of them. The fields shown depend on how the API names its
// next page; with "Off" the node sends one request, as before.
const byId = (id) => document.getElementById(id)

// Which fields a mode uses.
const MODES = {
  page_number: { param: true, counted: true },
  offset: { param: true, counted: true },
  cursor: { param: true, next: true },
  next_url: { next: true },
  link_header: {},
}

const text = (id) => byId(id)?.value.trim() ?? ''

function whole(id, label, min, max) {
  const raw = text(id)
  if (!raw) return undefined
  const value = Number(raw)
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`Pagination: ${label} must be a whole number from ${min} to ${max}.`)
  }
  return value
}

// Shows the fields of the chosen mode and hides the others.
export function showPaginationFields() {
  const uses = MODES[byId('http-page-mode')?.value]
  for (const label of document.querySelectorAll('#http-pagination [data-page-field]')) {
    const field = label.dataset.pageField
    label.hidden = !uses || (field !== 'any' && !uses[field])
  }
}

export function fillPagination(pagination) {
  const block = byId('http-pagination')
  if (!block) return
  const set = (id, value) => { byId(id).value = value ?? '' }
  byId('http-page-mode').value = MODES[pagination?.mode] ? pagination.mode : ''
  set('http-page-param', pagination?.param)
  set('http-page-start', pagination?.start)
  set('http-page-step', pagination?.step)
  set('http-page-next', pagination?.next_path)
  set('http-page-items', pagination?.items_path)
  set('http-page-max', pagination?.max_pages ?? 10)
  set('http-page-interval', pagination?.interval_ms || '')
  block.open = Boolean(pagination)
  showPaginationFields()
}

// The node's pagination as the fields have it, or undefined when it is off.
// Throws on a field the server would refuse, naming it.
export function readPagination() {
  const mode = byId('http-page-mode')?.value
  const uses = MODES[mode]
  if (!uses) return undefined
  const pagination = { mode }
  if (uses.param) {
    pagination.param = text('http-page-param')
    if (!pagination.param) throw new Error('Pagination: enter the query parameter that says which page.')
  }
  if (uses.counted) {
    const start = whole('http-page-start', 'First value', 0, 1000000)
    const step = whole('http-page-step', 'Added per request', 1, 10000)
    if (start !== undefined) pagination.start = start
    if (step !== undefined) pagination.step = step
    if (mode === 'offset' && step === undefined) {
      throw new Error('Pagination: an offset needs "Added per request": the number of items in a page.')
    }
  }
  if (uses.next) {
    pagination.next_path = text('http-page-next')
    if (!pagination.next_path) throw new Error('Pagination: enter where the response names what comes next, such as meta.next.')
  }
  const items = text('http-page-items')
  if (items) pagination.items_path = items
  pagination.max_pages = whole('http-page-max', 'Max pages', 1, 50) ?? 10
  const interval = whole('http-page-interval', 'Pause between requests', 0, 5000)
  if (interval) pagination.interval_ms = interval
  return pagination
}

// One line for a run's trace: how the pages of a paged step ended.
export function describePages(output) {
  if (!Number.isFinite(output?.pages)) return null
  const why = {
    end: 'the API had no more',
    max_pages: 'the page ceiling was reached; there may be more',
    size: 'the items no longer fit a step\'s output; there are more',
    status: `a page answered ${output.status}`,
  }[output.page_stop] ?? output.page_stop
  const count = Array.isArray(output.items) ? output.items.length : 0
  return `${output.pages} page${output.pages === 1 ? '' : 's'}, ${count} item${count === 1 ? '' : 's'}: ${why}.`
}
