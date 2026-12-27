const byId = (id) => document.getElementById(id)

export function workspaceBundle({ request, live, message }) {
  const dialog = byId('workspace-bundle-dialog')
  const state = { preview: null, bundle: null }

  function workspaceId() {
    return live?.currentWorkspace?.()?.id ?? byId('workspace-switcher')?.value ?? 'default'
  }

  async function exportBundle() {
    const id = workspaceId()
    const bundle = await request(`/api/workspaces/${id}/bundle`, undefined, 'GET')
    const blob = new Blob([JSON.stringify(bundle, null, 2)], { type: 'application/json' })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = `${id}.reddington.json`
    link.click()
    URL.revokeObjectURL(url)
    message(`Exported workspace bundle for ${id}.`)
    return bundle
  }

  function openImport() {
    if (!dialog) return
    state.preview = null
    state.bundle = null
    byId('bundle-import-json').value = ''
    byId('bundle-import-preview').textContent = 'Upload a .reddington.json file or paste a bundle to preview counts.'
    byId('bundle-import-status').textContent = ''
    if (!dialog.open) dialog.showModal()
  }

  function parseBundle(raw) {
    const bundle = JSON.parse(raw)
    if (bundle?.bundle_version !== 1) throw new Error('Bundle version must be 1.')
    return bundle
  }

  function renderPreview(summary) {
    const preview = byId('bundle-import-preview')
    if (!preview) return
    preview.textContent = JSON.stringify(summary, null, 2)
  }

  async function previewImport() {
    const raw = byId('bundle-import-json').value.trim()
    if (!raw) throw new Error('Paste or upload a workspace bundle first.')
    const bundle = parseBundle(raw)
    state.bundle = bundle
    const summary = await request(`/api/workspaces/${workspaceId()}/bundle/import`, {
      bundle,
      mode: byId('bundle-import-mode').value,
      dry_run: true,
    })
    state.preview = summary
    renderPreview(summary)
    byId('bundle-import-status').textContent = 'Dry-run preview ready. Review counts, then import.'
    return summary
  }

  async function runImport() {
    const raw = byId('bundle-import-json').value.trim()
    if (!raw) throw new Error('Paste or upload a workspace bundle first.')
    state.bundle = parseBundle(raw)
    const summary = await request(`/api/workspaces/${workspaceId()}/bundle/import`, {
      bundle: state.bundle,
      mode: byId('bundle-import-mode').value,
      dry_run: false,
    })
    renderPreview(summary)
    byId('bundle-import-status').textContent = 'Workspace bundle imported.'
    message('Imported workspace bundle.')
    return summary
  }

  byId('export-bundle')?.addEventListener('click', () => {
    exportBundle().catch(error => message(error.message, true))
  })
  byId('import-bundle')?.addEventListener('click', openImport)
  byId('bundle-import-file')?.addEventListener('change', async (event) => {
    const file = event.target.files?.[0]
    if (!file) return
    byId('bundle-import-json').value = await file.text()
  })
  byId('bundle-preview')?.addEventListener('click', () => {
    previewImport().catch(error => {
      byId('bundle-import-status').textContent = error.message
    })
  })
  byId('bundle-import-run')?.addEventListener('click', () => {
    runImport().catch(error => {
      byId('bundle-import-status').textContent = error.message
    })
  })
  byId('bundle-import-close')?.addEventListener('click', () => dialog?.close())

  return { exportBundle, openImport, previewImport, runImport }
}
