export function workflowDraftEditor({ request, read, restore, context, capture, open, started, published, rebased }) {
  const el = id => document.getElementById(id)
  const path = id => `/api/workflows/${encodeURIComponent(id)}`
  let draft = null
  let comparison = null
  let comparisonRequest = null
  const comparisonRevision = el('draft-compare-revision')
  const comparisonStatus = el('draft-comparison-status')
  const comparisonResults = el('draft-comparison-results')
  let restoration = null
  const restoreRevision = el('draft-restore-revision')
  const restoreStatus = el('draft-restore-status')
  let pending = null
  let catalogAuthority = null
  let catalogCursor = null
  const catalogIds = new Set()
  const catalog = el('draft-catalog-results')

  function available({ doc, operator }) {
    return operator && doc && doc.schema_version !== 2
  }

  function readyToRestore(view) {
    return available(view) && view.revision && (draft ? draft.saved && !draft.review : !view.dirty)
  }

  function render() {
    const view = context()
    const enabled = available(view)
    const busy = Boolean(pending || view.switching || view.executing)
    if (!enabled && comparison) clearComparison()
    el('workflow-draft-panel').hidden = !enabled
    if (!enabled) {
      restoration = null
      restoreStatus.textContent = ''
    }
    if (restoration && !restoration.sent && !readyToRestore(view)) restoration = null
    const restoreReady = readyToRestore(view) && !busy && !restoration
    el('draft-restore-form').hidden = !enabled || !view.revision
    restoreRevision.disabled = !restoreReady
    el('draft-restore-review').disabled = !restoreReady
    el('draft-restore-confirmation').hidden = !restoration
    el('draft-restore-confirm').disabled = busy
    el('draft-restore-confirm').textContent = restoration?.uncertain ? 'Retry restoration' : 'Restore as draft'
    el('draft-restore-cancel').disabled = busy || Boolean(restoration?.uncertain)

    const canCompare = enabled && draft?.saved && view.revision
    comparisonRevision.disabled = !canCompare || (busy && comparisonRequest !== pending?.signal)
    el('draft-compare').disabled = busy || !canCompare
    el('draft-comparison-help').textContent = !draft ? '' : !draft.saved
      ? 'Unsaved edits are outside the comparison. Save your draft to compare.'
      : !view.revision ? 'Publish a revision before comparing.' : ''
    el('draft-comparison-more').hidden = !comparison?.cursor
    el('draft-comparison-more').disabled = busy || !draft?.saved
    el('open-workflow-draft').hidden = !view.operator
    if (!view.operator || catalogAuthority !== view.authority) {
      catalogAuthority = view.operator ? view.authority : null
      catalogCursor = null
      catalogIds.clear()
      catalog.replaceChildren()
      el('draft-catalog-status').textContent = ''
    }
    el('draft-catalog-refresh').disabled = busy
    el('draft-catalog-more').hidden = !catalogCursor
    el('draft-catalog-more').disabled = busy
    for (const button of catalog.querySelectorAll('button')) {
      button.disabled = busy
      button.setAttribute('aria-current', String(Boolean(draft && button.dataset.workflowId === view.doc?.id)))
    }
    el('draft-open-button').disabled = busy
    el('draft-enter').hidden = Boolean(draft)
    el('draft-enter').disabled = busy
    el('draft-actions').hidden = !draft
    el('add-draft-trigger').hidden = !draft || view.doc.nodes.some(node => node.kind === 'manual')
    el('draft-review').disabled = busy || Boolean(restoration) || !draft?.saved || draft.conflict || Boolean(draft.review) ||
      draft.generation === draft.published
    el('draft-rebase').hidden = !draft?.conflict
    el('draft-rebase').disabled = busy || Boolean(restoration)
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
    el('save').disabled = busy || Boolean(restoration) || draft.conflict || Boolean(draft.review)
    el('run').textContent = 'Run published revision'
    el('run').disabled = busy || !view.revision
  }

  function reset() {
    pending?.abort()
    pending = null
    comparisonRequest = null
    draft = null
    restoration = null
    restoreRevision.value = ''
    restoreStatus.textContent = ''
    clearComparison()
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
    if (!draft) {
      render()
      return
    }
    draft.saved = false
    clearComparison()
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
    const revision = context().revision
    comparisonRevision.value = String(revision?.rawJSON ?? revision ?? '')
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

  function openSaved(id) {
    el('draft-open-status').textContent = ''
    return operate(async (_, signal, active) => {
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

  el('draft-open-form').onsubmit = event => {
    event.preventDefault()
    return openSaved(el('draft-workflow-id').value.trim())
  }

  function loadCatalog(after) {
    return operate(async (_, signal, active) => {
      const query = after ? `?after=${encodeURIComponent(after)}` : ''
      const page = await read(`/api/workflow-drafts${query}`, signal)
      if (!active()) return
      if (!after) {
        catalog.replaceChildren()
        catalogIds.clear()
      }
      for (const entry of page.items) {
        if (catalogIds.has(entry.workflow_id)) continue
        catalogIds.add(entry.workflow_id)
        const item = document.createElement('li')
        const button = document.createElement('button')
        button.type = 'button'
        button.dataset.workflowId = entry.workflow_id
        button.textContent = entry.name || entry.workflow_id
        button.onclick = () => openSaved(entry.workflow_id)
        const metadata = document.createElement('small')
        const details = [entry.workflow_id, `Generation ${entry.generation}`]
        details.push(entry.base_revision ? `Base revision ${entry.base_revision}` : 'No base revision')
        details.push(entry.published_revision ? `Published revision ${entry.published_revision}` : 'Unpublished')
        if (entry.generation_publication) details.push(`Generation published as revision ${entry.generation_publication}`)
        metadata.textContent = details.join(' · ')
        item.append(button, metadata)
        catalog.append(item)
      }
      catalogCursor = page.next_after
      el('draft-catalog-status').textContent = catalogIds.size ? `${catalogIds.size} drafts shown.` : 'No saved drafts.'
    }, text => { el('draft-catalog-status').textContent = text })
  }

  el('open-workflow-draft').ontoggle = event => {
    if (event.currentTarget.open && !catalogIds.size) loadCatalog(null)
  }
  el('draft-catalog-refresh').onclick = () => loadCatalog(null)
  el('draft-catalog-more').onclick = () => {
    if (catalogCursor) return loadCatalog(catalogCursor)
  }

  function save() {
    return operate(async ({ doc }, signal, active) => {
      if (!draft || restoration || draft.review || draft.conflict) return
      capture()
      const body = { workflow: doc, expected_generation: draft.generation, base_revision: draft.base }
      const snapshot = JSON.stringify(doc)
      try {
        const saved = await request(`${path(doc.id)}/draft`, body, 'PUT', signal)
        if (!active()) return
        clearComparison()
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
    clearComparison()
    draft.base = latest?.revision ?? null
    draft.conflict = false
    draft.saved = false
    rebased(draft.base)
    setStatus('Base updated. Save your draft to create a generation for this revision.')
  })

  function clearComparison(status = '') {
    comparison = null
    el('draft-comparison-pair').textContent = ''
    comparisonResults.replaceChildren()
    comparisonStatus.textContent = status
  }

  function changeLabel(change) {
    switch (change.kind) {
      case 'workflow_field':
        return `Workflow field changed · ${change.field}`
      case 'node_added':
        return `Node added · ${change.node}`
      case 'node_removed':
        return `Node removed · ${change.node}`
      case 'node_changed':
        return `Node changed · ${change.node} · ${change.fields.join(', ')}`
      case 'edge_changed': {
        const { from, to, output_kind, output, input } = change.edge
        return `Connection changed · ${from} ${output_kind} ${output} → ${to} port ${input} · ${change.before_count} → ${change.after_count}`
      }
      default:
        throw new Error('Unsupported workflow change.')
    }
  }

  async function readComparison(doc, selection, signal, active) {
    const source = `${path(doc.id)}/draft/${selection.generation}/comparison/${selection.revision}`
    const query = selection.cursor ? `?after=${selection.cursor}` : ''
    comparisonRequest = signal
    comparisonStatus.textContent = 'Loading changes…'
    render()
    try {
      const page = await read(source + query, signal)
      if (!active() || comparison !== selection) return
      if (page.workflow_id !== doc.id || String(page.generation?.rawJSON ?? page.generation) !== selection.generation ||
          String(page.revision?.rawJSON ?? page.revision) !== selection.revision) {
        throw new Error('The returned comparison does not match the selected revision and generation.')
      }
      const after = selection.cursor ?? 0
      if (!Array.isArray(page.items) || page.items.length > 50 ||
          (page.next_after !== null && (!Number.isSafeInteger(page.next_after) ||
            page.next_after <= after || page.next_after !== after + page.items.length))) {
        throw new Error('The comparison returned an invalid page.')
      }
      const items = page.items.map(change => {
        const item = document.createElement('li')
        item.textContent = changeLabel(change)
        return item
      })
      comparisonResults.append(...items)
      selection.cursor = page.next_after
      const shown = comparisonResults.childElementCount
      comparisonStatus.textContent = shown
        ? `${shown} changes shown.${selection.cursor ? ' More changes are available.' : ''}`
        : 'No changes.'
    } catch (error) {
      if (!active() || comparison !== selection) return
      clearComparison(error.cause?.error === 'conflict'
        ? 'The saved draft generation changed. Reopen the saved draft and compare again.'
        : error.message)
    } finally {
      if (comparisonRequest === signal) comparisonRequest = null
    }
  }

  comparisonRevision.oninput = () => {
    clearComparison()
    render()
  }

  el('draft-compare-form').onsubmit = event => {
    event.preventDefault()
    return operate(async ({ doc, revision: published }, signal, active) => {
      if (!published) return
      capture()
      if (!draft?.saved) {
        clearComparison('Save your draft before comparing revisions.')
        return
      }
      const revision = comparisonRevision.value
      const generation = String(draft.generation?.rawJSON ?? draft.generation)
      clearComparison()
      comparison = { generation, revision, cursor: null }
      el('draft-comparison-pair').textContent = `Draft generation ${generation} · Published revision ${revision}`
      await readComparison(doc, comparison, signal, active)
    }, clearComparison)
  }

  el('draft-comparison-more').onclick = () => operate(async ({ doc }, signal, active) => {
    if (draft?.saved && comparison?.cursor) await readComparison(doc, comparison, signal, active)
  })

  el('draft-restore-form').onsubmit = event => {
    event.preventDefault()
    return operate(({ doc, revision }) => {
      const selected = restoreRevision.value
      if (!/^[1-9][0-9]{0,18}$/.test(selected) || BigInt(selected) > 9223372036854775807n) {
        restoreStatus.textContent = 'Enter a valid published revision number.'
        return
      }
      const safe = Number.isSafeInteger(Number(selected))
      if (!safe && typeof JSON.rawJSON !== 'function') {
        restoreStatus.textContent = 'This browser cannot send the selected revision exactly.'
        return
      }
      capture()
      if (!readyToRestore(context())) {
        restoreStatus.textContent = 'Save local edits before restoring a revision.'
        return
      }
      const body = {
        source_revision: safe ? Number(selected) : JSON.rawJSON(selected),
        expected_revision: revision,
        expected_generation: draft?.generation ?? null,
        request_key: crypto.randomUUID(),
      }
      restoration = { body, sent: false }
      restoreStatus.textContent = ''
      const draftLabel = draft ? `Replace draft generation ${revisionText(draft.generation)}.` : 'Create a new draft.'
      el('draft-restore-summary').textContent =
        `Copy revision ${selected} of ${doc.id}. ${draftLabel} Revision ${revisionText(revision)} stays published.`
    }).then(() => {
      if (restoration && !restoration.sent) el('draft-restore-confirm').focus()
    })
  }

  el('draft-restore-cancel').onclick = () => {
    restoration = null
    render()
    restoreRevision.focus()
  }

  const revisionText = value => String(value?.rawJSON ?? value)
  const sameRevision = (first, second) => revisionText(first) === revisionText(second)

  el('draft-restore-confirm').onclick = () => operate(async ({ doc }, signal, active) => {
    const review = restoration
    if (!review) return
    capture()
    if (restoration !== review || (!review.sent && !readyToRestore(context()))) return
    review.sent = true
    restoreStatus.textContent = 'Confirming restoration…'
    const { body } = review
    const endpoint = `${path(doc.id)}/draft`
    try {
      const receipt = await restore(`${endpoint}/restore`, body, signal)
      if (!active()) return
      const priorGeneration = BigInt(body.expected_generation?.rawJSON ?? body.expected_generation ?? 0)
      if (!sameRevision(receipt?.generation, priorGeneration + 1n) ||
          !sameRevision(receipt?.source_revision, body.source_revision) ||
          !sameRevision(receipt?.base_revision, body.expected_revision)) {
        throw new Error('The restoration receipt did not match this confirmation.')
      }
      const [saved, latest] = await Promise.all([read(endpoint, signal), read(path(doc.id), signal)])
      if (!active()) return
      capture()
      const mayOpen = readyToRestore(context()) && saved.workflow?.id === doc.id &&
        latest.workflow?.id === doc.id && latest.workflow.schema_version !== 2 &&
        sameRevision(saved.generation, receipt.generation) && sameRevision(saved.base_revision, receipt.base_revision) &&
        sameRevision(latest.revision, receipt.base_revision)
      restoration = null
      if (mayOpen && open(saved.workflow, latest.revision)) {
        start(saved.base_revision, saved.generation, true)
        setStatus(`Restored revision ${revisionText(body.source_revision)} into draft generation ${revisionText(saved.generation)}.`)
      } else {
        restoreStatus.textContent = `Restored draft generation ${revisionText(receipt.generation)}. The current editor was kept. Open the saved draft to review its latest generation.`
      }
    } catch (error) {
      if (!active()) return
      switch (error.cause?.error) {
        case 'conflict':
          restoration = null
          restoreStatus.textContent = 'The draft or published revision changed. Reopen the workflow or saved draft before restoring.'
          break
        case 'invalid':
        case 'invalid_input':
        case 'not_found':
        case 'forbidden':
          restoration = null
          restoreStatus.textContent = error.message
          break
        default:
          review.uncertain = true
          restoreStatus.textContent = 'Restoration confirmation is unavailable. Retry to recover the same receipt.'
      }
    }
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
