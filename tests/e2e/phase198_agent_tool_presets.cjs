const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    const base = process.env.REDDINGTON_PHASE198_BASE
    const responseTo = path => page.waitForResponse(response =>
      new URL(response.url()).pathname === path && response.request().method() === 'POST')
    const openNode = async () => {
      await page.locator('.graph-node[data-node="worker"]').dblclick()
      await page.locator('#node-editor-modal[data-open="true"]').waitFor()
    }
    const saveNode = async () => {
      await page.locator('#node-editor-back').click()
      await page.locator('#node-editor-modal[data-open="true"]').waitFor({ state: 'hidden' })
      const saved = responseTo('/api/workflows')
      await page.getByRole('button', { name: 'Save revision' }).click()
      const response = await saved
      assert.equal(response.ok(), true)
      const revision = await response.json()
      assert.equal(revision.workflow.id, 'preset-flow')
      return revision.workflow.nodes.find(node => node.id === 'worker').agent
    }
    const preset = page.locator('#agent-node-tool-preset')
    const tools = page.locator('#agent-node-tools')

    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await openNode()
    assert.equal(await preset.inputValue(), 'inherit')
    await preset.selectOption('checklist')
    assert.equal(await tools.inputValue(), 'todo_list, todo_write')
    assert.deepEqual((await saveNode()).allowed_tools, ['todo_list', 'todo_write'])

    await openNode()
    assert.equal(await preset.inputValue(), 'checklist')
    await tools.fill('calculator, todo_list')
    assert.equal(await preset.inputValue(), 'custom')
    assert.deepEqual((await saveNode()).allowed_tools, ['calculator', 'todo_list'])

    await openNode()
    await preset.selectOption('none')
    assert.deepEqual((await saveNode()).allowed_tools, [])
    await page.reload({ waitUntil: 'networkidle' })
    await openNode()
    assert.equal(await preset.inputValue(), 'none')
    await page.locator("#agent-node-prompt").fill("Use the saved tool selection.")
    assert.deepEqual((await saveNode()).allowed_tools, [])

    await page.click('[data-studio-view="chat"]')
    await page.fill('#cloudroom-prompt', 'Run with the saved empty override.')
    await page.click('#cloudroom-send')
    await page.locator('#cloudroom-messages .cloudroom-message-assistant').last()
      .getByText('Fixture ran without tools.', { exact: true }).waitFor()

    await page.click('[data-studio-view="canvas"]')
    await openNode()
    assert.equal(await preset.inputValue(), 'none')
    await preset.selectOption('inherit')
    assert.equal(Object.hasOwn(await saveNode(), 'allowed_tools'), false)

    await page.locator('#header-overflow-toggle').click()
    await page.locator('#toggle-explorer').click()
    await page.locator('#explorer-tabs').getByRole('button', { name: 'Agents', exact: true }).click()
    await page.locator('#agent-create-panel > summary').click()
    await page.locator('#agent-create-id').fill('browser-preset')
    await page.locator('#agent-create-name').fill('Browser preset')
    await page.locator('#agent-create-harness').selectOption('openai_compatible')
    await page.locator('#agent-create-provider').selectOption('preset-fixture')
    const profilePreset = page.locator('#agent-create-tool-preset')
    assert.equal(await profilePreset.inputValue(), 'none')
    await profilePreset.selectOption('calculate')
    assert.equal(await page.locator('#agent-create-tools').inputValue(), 'calculator')
    const stored = responseTo('/api/agent-profiles')
    await page.locator('#agent-create button[type="submit"]').click()
    const profile = await stored
    assert.equal(profile.ok(), true)
    assert.deepEqual((await profile.json()).allowed_tools, ['calculator'])
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
