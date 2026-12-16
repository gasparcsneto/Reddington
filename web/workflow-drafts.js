export function workflowDraftEditor({ request, read, context, capture, open, started, published, rebased }) {
  const el = id => document.getElementById(id)
  const path = id => `/api/workflows/${encodeURIComponent(id)}`
  let draft = null
  let pending = null

  function available({ doc, operator }) {
    return operator && doc && doc.schema_version !== 2
  }

  function render() {
    const view = context()
    const enabled = available(view)
    const busy = Boolean(pending || view.switching || view.executing)
    el('workflow-draft-panel').hidden = !enabled
    el('open-workflow-draft').hidden = !view.operator
    el('draft-open-button').disabled = busy
    el('draft-enter').hidden = Boolean(draft)
    el('draft-enter').disabled = busy
    el('draft-actions').hidden = !draft
    el('add-draft-trigger').hidden = !draft || view.doc.nodes.some(node => node.kind === 'manual')
    el('draft-review').disabled = busy || !draft?.saved || draft.conflict || Boolean(draft.review) ||
      draft.generation === draft.published
    el('draft-rebase').hidden = !draft?.conflict
    el('draft-rebase').disabled = busy
    el('draft-confirmation').hidden = !draft?.review
    el('draft-confirm').disabled = busy
    el('draft-dismiss').disabled = busy || Boolean(draft?.review?.uncertain)
    el('draft-confirm').textContent = draft?.review?.uncertain ? 'Retry publication' : 'Publish reviewed draft'
    if (!draft) return
    const revision = view.revision ? `Published revision ${view.revision}` : 'No published revision'
    el('revision-label').textContent = draft.generation
      ? `Draft generation ${draft.generation}${draft.saved ? '' : ' · edited'} · ${revision}`
      : `Unsaved draft · ${revision}`
    el('draft-id').textContent = `Workflow ID ${view.doc.id}`
    el('draft-base').textContent = draft.base ? `Draft base revision ${draft.base}` : 'Draft has no base revision'
    el('save').textContent = 'Save draft'
    el('save').disabled = busy || draft.conflict || Boolean(draft.review)
    el('run').textContent = 'Run published revision'
    el('run').disabled = busy || !view.revision
  }

  function reset() {
    pending?.abort()
    pending = null
    draft = null
    setStatus('')
    el('draft-open-status').textContent = ''
    el('draft-summary').textContent = ''
    el('save').textContent = 'Save revision'
    el('save').disabled = false
    el('run').textContent = 'Run workflow'
    el('run').disabled = false
    render()
  }

  function setStatus(text) {
    el('draft-status').textContent = text
  }

  function edited() {
    if (!draft) return
    draft.saved = false
    if (!draft.review?.sent) draft.review = null
    render()
  }

  async function optionalRead(url, signal) {
    try {
      return await read(url, signal)
    } catch (error) {
      if (error.cause?.error === 'not_found') return null
      throw error
    }
  }

  async function operate(operation, showError = setStatus) {
    const before = context()
    if (!before.operator || before.switching || before.executing || pending) return
    const controller = new AbortController()
    const { signal } = controller
    const active = () => {
      const current = context()
      return !signal.aborted && current.operator && !current.switching &&
        current.authority === before.authority && current.doc === before.doc
    }
    pending = controller
    render()
    try {
      await operation(before, signal, active)
    } catch (error) {
      if (active()) showError(error.message)
    } finally {
      if (pending === controller) pending = null
      render()
    }
  }

  function start(base, generation = null, saved = false, conflict = false) {
    draft = { base, generation, saved, conflict, review: null, published: null }
    el('draft-workflow-id').value = context().doc.id
    el('workflow-draft-panel').open = true
    started()
    render()
    el('save').focus()
  }

  el('draft-enter').onclick = () => operate(async ({ doc, revision }, signal, active) => {
    if (!available(context()) || draft) return
    const existing = await optionalRead(`${path(doc.id)}/draft`, signal)
    if (!active()) return
    if (existing) {
      el('draft-workflow-id').value = doc.id
      el('open-workflow-draft').open = true
      setStatus('A saved draft exists. Open it by workflow ID to replace the current editor view.')
      return
    }
    start(revision)
    setStatus('Draft editing enabled.')
  })

  el('draft-open-form').onsubmit = event => {
    event.preventDefault()
    el('draft-open-status').textContent = ''
    return operate(async (_, signal, active) => {
      const id = el('draft-workflow-id').value.trim()
      const saved = await read(`${path(id)}/draft`, signal)
      const latest = await optionalRead(path(id), signal)
      if (!active()) return
      const revision = latest?.revision ?? null
      if (latest?.workflow.schema_version === 2) throw new Error('Protected publications use the existing MCP workflow editor.')
      if (!open(saved.workflow, revision)) return
      start(saved.base_revision, saved.generation, true, saved.base_revision !== revision)
      setStatus(draft.conflict ? 'Review the current publication before rebasing the draft.' : 'Saved draft opened.')
    }, text => { el('draft-open-status').textContent = text })
  }

  function save() {
    return operate(async ({ doc }, signal, active) => {
      if (!draft || draft.review || draft.conflict) return
      capture()
      const body = { workflow: doc, expected_generation: draft.generation, base_revision: draft.base }
      const snapshot = JSON.stringify(doc)
      try {
        const saved = await request(`${path(doc.id)}/draft`, body, 'PUT', signal)
        if (!active()) return
        draft.generation = saved.generation
        draft.saved = snapshot === JSON.stringify(doc)
        setStatus(draft.saved ? 'Draft saved.' : 'Draft saved. New edits still need saving.')
      } catch (error) {
        if (!active()) return
        if (error.cause?.error !== 'conflict') throw error
        draft.conflict = true
        setStatus('The draft or its base changed. Review the current publication and rebase, or reopen the saved draft.')
      }
    })
  }

  el('draft-rebase').onclick = () => operate(async ({ doc }, signal, active) => {
    const saved = await optionalRead(`${path(doc.id)}/draft`, signal)
    const latest = await optionalRead(path(doc.id), signal)
    if (!active()) return
    if (latest?.workflow.schema_version === 2) throw new Error('Protected publications use the existing MCP workflow editor.')
    if ((saved?.generation ?? null) !== draft.generation) {
      setStatus('A different draft generation is saved. Open it by workflow ID before making changes.')
      return
    }
    draft.base = latest?.revision ?? null
    draft.conflict = false
    draft.saved = false
    rebased(draft.base)
    setStatus('Base updated. Save your draft to create a generation for this revision.')
  })

  el('draft-review').onclick = () => operate(() => {
    capture()
    if (!draft.saved || draft.review || draft.conflict) {
      setStatus('Save your edits before reviewing publication.')
      return
    }
    draft.review = { generation: draft.generation, expected_revision: draft.base }
    el('draft-summary').textContent = `Generation ${draft.generation} · ${el('draft-base').textContent}`
    render()
  }).then(() => {
    if (draft?.review) el('draft-confirm').focus()
  })

  el('draft-dismiss').onclick = () => {
    draft.review = null
    render()
    el('draft-review').focus()
  }

  el('draft-confirm').onclick = () => operate(async ({ doc }, signal, active) => {
    const review = draft.review
    if (!review) return
    if (!review.sent) {
      capture()
      if (draft.review !== review || !draft.saved) {
        setStatus('Save your edits before reviewing publication.')
        return
      }
    }
    review.sent = true
    const body = { generation: review.generation, expected_revision: review.expected_revision }
    try {
      const receipt = await request(`${path(doc.id)}/draft/publish`, body, 'POST', signal)
      if (!active()) return
      draft.review = null
      draft.published = review.generation
      draft.base = receipt.revision
      setStatus(`Published revision ${receipt.revision}.`)
      await published(receipt.revision, signal).catch(() => {
        if (active()) setStatus(`Published revision ${receipt.revision}. Workflow lists could not be refreshed.`)
      })
    } catch (error) {
      if (!active()) return
      if (error.cause?.error === 'conflict') {
        draft.review = null
        draft.conflict = true
        setStatus('Publication conflicted with newer changes. Rebase or reopen the saved draft before trying again.')
      } else if (['invalid', 'invalid_input', 'not_found', 'forbidden'].includes(error.cause?.error)) {
        draft.review = null
        throw error
      } else {
        review.uncertain = true
        setStatus('Publication confirmation is unavailable. Retry to recover the receipt for this generation.')
      }
    }
  })

  return { render, reset, edited, save, active: () => Boolean(draft) }
}
