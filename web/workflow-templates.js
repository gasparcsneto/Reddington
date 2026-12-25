export function workflowTemplates({ request, scoped = path => path }) {
  async function list() {
    return request('/api/workflow-templates', undefined, 'GET')
  }

  async function instantiate(id) {
    return request(scoped(`/api/workflow-templates/${encodeURIComponent(id)}/instantiate`), {})
  }

  async function exportWorkflow(id, revision) {
    const query = revision ? `?revision=${revision}` : ''
    return request(`/api/workflows/${encodeURIComponent(id)}/export${query}`, undefined, 'GET')
  }

  async function importWorkflow(bundle, workflowId) {
    return request('/api/workflows/import', {
      bundle,
      ...(workflowId ? { workflow_id: workflowId } : {}),
    })
  }

  return { list, instantiate, exportWorkflow, importWorkflow }
}
