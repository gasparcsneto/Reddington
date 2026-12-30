const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const base = process.env.REDDINGTON_PHASE204_BASE

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    const responseTo = (path, method) => page.waitForResponse(response =>
      new URL(response.url()).pathname === path && response.request().method() === method)
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="worker"]').dblclick()
    const nodePreset = page.locator('#agent-node-tool-preset')
    const nodeTools = page.locator('#agent-node-tools')
    const manager = page.locator('[data-toolset-manager="agent-node-tool-preset"]')
    await nodePreset.selectOption('calculate')
    await manager.getByText('Manage named toolsets', { exact: true }).click()
    await manager.getByLabel('Toolset name').fill('Workspace review')
    const saved = responseTo('/api/agent-toolsets', 'POST')
    await manager.getByRole('button', { name: 'Save as toolset' }).click()
    const response = await saved
    assert.equal(response.status(), 201, await response.text())
    const toolset = await response.json()
    const value = `saved:${toolset.id}`
    await page.waitForFunction(value => document.getElementById('agent-node-tool-preset').value === value, value)
    assert.equal(await nodeTools.inputValue(), 'calculator')
    await page.locator('#node-editor-back').click()
    const revision = responseTo('/api/workflows', 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const stored = await (await revision).json()
    assert.deepEqual(stored.workflow.nodes.find(node => node.id === 'worker').agent.allowed_tools, ['calculator'])

    const change = await page.request.put(`${base}/api/agent-toolsets/${toolset.id}`, {
      data: { name: 'Workspace review', tools: ['todo_list'], expected_revision: toolset.revision },
    })
    assert.equal(change.status(), 200)
    await page.locator('#header-overflow-toggle').click()
    await page.locator('#toggle-explorer').click()
    await page.locator('#explorer-tabs').getByRole('button', { name: 'Agents', exact: true }).click()
    await page.locator('#agent-create-panel > summary').click()
    const profilePreset = page.locator('#agent-create-tool-preset')
    await profilePreset.focus()
    await profilePreset.locator(`option[value="${value}"]`).waitFor({ state: 'attached' })
    await profilePreset.selectOption(value)
    assert.equal(await page.locator('#agent-create-tools').inputValue(), 'todo_list')
    await page.locator('#agent-create-id').fill('workspace-review-profile')
    await page.locator('#agent-create-name').fill('Workspace review profile')
    await page.locator('#agent-create-harness').selectOption('openai_compatible')
    await page.locator('#agent-create-provider').selectOption('preset-fixture')
    const profile = responseTo('/api/agent-profiles', 'POST')
    await page.locator('#agent-create button[type="submit"]').click()
    assert.deepEqual((await (await profile).json()).allowed_tools, ['todo_list'])
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
