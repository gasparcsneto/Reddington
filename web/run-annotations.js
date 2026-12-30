function caption(annotation) {
  const rating = { up: 'Good', down: 'Bad' }[annotation?.vote]
  const bits = [rating, ...(annotation?.tags ?? [])].filter(Boolean)
  return bits.length ? `Annotation · ${bits.join(', ')}` : 'Annotate run'
}

export function savedTimeCaption(annotation) {
  const saved = annotation?.time_saved?.saved_ms
  return typeof saved === 'number' ? `Estimated savings of ${saved / 1000} s` : ''
}

export function runAnnotationButton(request, runId, initial, onSaved) {
  const button = document.createElement('button')
  button.className = 'run-annotation-action'
  button.type = 'button'
  button.textContent = caption(initial)
  button.onclick = () => {
    if (document.getElementById('run-annotation-dialog')) return
    const dialog = document.getElementById('run-annotation-template').content.firstElementChild.cloneNode(true)
    const form = dialog.querySelector('form')
    const fieldset = form.querySelector('fieldset')
    const save = form.querySelector('[type="submit"]')
    const cancel = form.querySelector('[type="button"]')
    const status = form.querySelector('[role="status"]')
    const path = `/api/runs/${encodeURIComponent(runId)}/annotation`
    const { vote, tags, note, metadata, baseline } = form.elements
    let original
    let saving = false

    dialog.querySelector('h2').textContent = `Run #${runId} annotation`
    dialog.addEventListener('close', () => dialog.remove(), { once: true })
    dialog.addEventListener('cancel', event => {
      if (saving) event.preventDefault()
    })
    cancel.onclick = () => dialog.close()
    form.onsubmit = async event => {
      event.preventDefault()
      if (!original || saving) return
      const change = {}
      if (vote.value !== original.vote) change.vote = vote.value
      if (tags.value !== original.tags.join(', ')) {
        // A blank field clears the tags; an empty part of a comma-separated list is invalid.
        change.tags = tags.value.trim() ? tags.value.split(',').map(tag => tag.trim()) : []
      }
      if (note.value !== original.note) change.note = note.value
      const startingMetadata = original.metadata ?? {}
      const startingText = Object.keys(startingMetadata).length ? JSON.stringify(startingMetadata, null, 2) : ''
      if (metadata.value.trim() !== startingText) {
        try {
          const value = metadata.value.trim() ? JSON.parse(metadata.value) : {}
          if (!value || typeof value !== 'object' || Array.isArray(value) ||
              Object.values(value).some(item => typeof item !== 'string')) {
            throw new Error()
          }
          change.metadata = value
        } catch {
          status.textContent = 'Enter a JSON object with text values for metadata.'
          return
        }
      }
      const baselineMs = baseline.value ? Math.round(baseline.valueAsNumber * 1000) : 0
      if (baselineMs !== (original.time_saved?.manual_baseline_ms ?? 0)) change.manual_baseline_ms = baselineMs
      if (!Object.keys(change).length) {
        dialog.close()
        return
      }
      saving = true
      fieldset.disabled = save.disabled = cancel.disabled = true
      status.textContent = 'Saving…'
      let result
      try {
        result = await request(path, change, 'PATCH')
      } catch (error) {
        status.textContent = error.message
        return
      } finally {
        saving = false
        fieldset.disabled = save.disabled = cancel.disabled = false
      }
      button.textContent = caption(result)
      dialog.close()
      onSaved?.(result)
    }
    document.body.append(dialog)
    dialog.showModal()
    status.textContent = 'Loading…'
    request(path, undefined, 'GET').then(value => {
      if (!dialog.open) return
      original = value
      vote.value = value.vote
      tags.value = value.tags.join(', ')
      note.value = value.note
      metadata.value = Object.keys(value.metadata ?? {}).length ? JSON.stringify(value.metadata, null, 2) : ''
      baseline.value = value.time_saved ? String(value.time_saved.manual_baseline_ms / 1000) : ''
      form.querySelector('[data-time-saved]').textContent = savedTimeCaption(value)
      fieldset.disabled = save.disabled = false
      status.textContent = ''
    }).catch(error => {
      if (dialog.open) status.textContent = error.message
    })
  }
  return button
}
