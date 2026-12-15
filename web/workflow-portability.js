const maxBundleBytes = 2 * 1024 * 1024

export function workflowPortability(apiFetch, openWorkflow, refreshCatalog) {
  const byId = (id) => document.getElementById(id)
  const panel = byId('workflow-portability')
  const exportForm = byId('bundle-export-form')
  const latestRevision = byId('bundle-revision')
  const download = byId('bundle-download')
  const upload = byId('bundle-file')
  const namespace = byId('bundle-namespace')
  const preview = byId('bundle-preview')
  const confirm = byId('bundle-confirm')
  const cancel = byId('bundle-cancel')
  const open = byId('bundle-open')
  const review = byId('bundle-review')
  const mapping = byId('bundle-mappings')
  const exportStatus = byId('bundle-export-status')
  const importStatus = byId('bundle-import-status')
  let selected
  let reviewed
  let receipt
  let pending

  function status(element, text) {
    element.textContent = text
  }

  function busy() {
    const disabled = Boolean(pending)
    latestRevision.disabled = disabled
    download.disabled = disabled
    upload.disabled = disabled
    namespace.disabled = disabled
    preview.disabled = disabled
    confirm.disabled = disabled
    cancel.disabled = disabled
    open.disabled = disabled
  }

  function clearReview() {
    reviewed = undefined
    review.hidden = true
    mapping.replaceChildren()
    byId('bundle-sha').textContent = ''
    byId('bundle-root').textContent = ''
  }

  function clearImport() {
    clearReview()
    receipt = undefined
    open.hidden = true
    status(importStatus, '')
  }

  function publication(document, revision) {
    const id = document?.id
    const available = Boolean(revision) && document?.schema_version !== 2
    selected = available ? { id, revision } : undefined
    exportForm.hidden = !available
    latestRevision.value = available ? String(revision) : ''
    latestRevision.max = available ? String(revision) : ''
    byId('bundle-export-id').textContent = selected?.id ?? ''
    byId('bundle-export-empty').hidden = available
    status(exportStatus, '')
  }

  async function checked(path, options) {
    const response = await apiFetch(path, options)
    if (!response.ok) {
      const error = await response.json().catch(() => null)
      throw new Error(error?.message ?? `Request failed (${response.status}).`, { cause: response.status })
    }
    return response
  }

  function action(statusElement, operation) {
    return async (event) => {
      event.preventDefault()
      if (pending) return
      const controller = new AbortController()
      pending = controller
      busy()
      status(statusElement, '')
      let focus = event.submitter ?? event.currentTarget
      try {
        focus = await operation(controller.signal) ?? focus
      } catch (error) {
        if (!controller.signal.aborted) {
          status(statusElement, error.message)
          if (focus === confirm && review.hidden) focus = preview
        }
      } finally {
        if (pending === controller) {
          pending = undefined
          busy()
          focus?.focus()
        }
      }
    }
  }

  exportForm.onsubmit = action(exportStatus, async (signal) => {
    const from = selected
    const revision = latestRevision.valueAsNumber
    if (!from || !Number.isSafeInteger(revision) || revision < 1 || revision > from.revision) return
    const response = await checked(`/api/workflows/${encodeURIComponent(from.id)}/revisions/${revision}/bundle`, { signal })
    const bundle = await response.blob()
    if (signal.aborted) return
    const url = URL.createObjectURL(bundle)
    const link = document.createElement('a')
    link.href = url
    link.download = `${from.id}-r${revision}.reddington.json`
    link.click()
    setTimeout(() => URL.revokeObjectURL(url), 1000)
    return download
  })

  upload.onchange = clearImport
  namespace.oninput = clearImport

  function formatReference(reference) {
    return `${reference.id} r${reference.revision}`
  }

  function showPlan(plan) {
    byId('bundle-sha').textContent = plan.sha256
    byId('bundle-root').textContent = plan.root_id
    for (const { source, target } of plan.publications) {
      const row = document.createElement('li')
      row.textContent = `${formatReference(source)} → ${formatReference(target)}`
      mapping.append(row)
    }
    review.hidden = false
  }

  function send(namespace, operation, file, signal, confirmation) {
    const headers = { 'Content-Type': 'application/json' }
    if (confirmation) headers['If-Match'] = `"${confirmation}"`
    return checked(`/api/workflow-bundles/${encodeURIComponent(namespace)}/${operation}`, {
      method: 'POST', headers, body: file, signal,
    })
  }

  byId('bundle-import-form').onsubmit = action(importStatus, async (signal) => {
    clearImport()
    const file = upload.files[0]
    if (!file?.size || file.size > maxBundleBytes) throw new Error('Choose a workflow bundle of up to 2 MiB.')
    const destination = namespace.value
    const plan = await (await send(destination, 'preview', file, signal)).json()
    if (signal.aborted) return
    reviewed = { file, destination, confirmation: plan.confirmation }
    showPlan(plan)
    return byId('bundle-review-heading')
  })

  cancel.onclick = () => {
    clearImport()
    preview.focus()
  }

  confirm.onclick = action(importStatus, async (signal) => {
    if (!reviewed) return
    const { file, destination, confirmation } = reviewed
    let result
    try {
      result = await (await send(destination, 'import', file, signal, confirmation)).json()
    } catch (error) {
      if (error.cause === 409) clearReview()
      throw error
    }
    if (signal.aborted) return
    clearReview()
    receipt = result.plan.root_id
    const label = result.reused
      ? `Already imported into ${result.plan.namespace}.`
      : `Imported ${result.plan.publications.length} publications into ${result.plan.namespace}.`
    status(importStatus, label)
    open.hidden = false
    try {
      await refreshCatalog()
    } catch {
      if (!signal.aborted) status(importStatus, `${label} The workflow list could not be refreshed.`)
    }
    return open
  })

  open.onclick = action(importStatus, async () => {
    if (receipt) await openWorkflow(receipt)
  })

  return {
    attach() { panel.hidden = false },
    publication,
    reset() {
      pending?.abort()
      pending = undefined
      busy()
      panel.open = false
      panel.hidden = true
      byId('bundle-import-form').reset()
      clearImport()
      status(exportStatus, '')
    },
  }
}
