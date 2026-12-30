const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE207_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="edit"]').dblclick()
    await page.getByLabel('Execute Once', { exact: true }).check()
    await page.getByLabel('Always Output Data', { exact: true }).check()
    const deactivate = process.env.REDDINGTON_ITEM_SETTINGS_DEACTIVATE === '1'
    if (deactivate) await page.locator('#node-deactivated').check()
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const workflow = (await (await saved).json()).workflow
    const node = workflow.nodes.find(candidate => candidate.id === 'edit')
    assert.equal(node.execute_once, true)
    assert.equal(node.always_output_data, true)
    if (deactivate) assert.equal(node.disabled, true)
    await page.reload({ waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="edit"]').dblclick()
    assert.equal(await page.getByLabel('Execute Once', { exact: true }).isChecked(), true)
    assert.equal(await page.getByLabel('Always Output Data', { exact: true }).isChecked(), true)
    if (deactivate) assert.equal(await page.locator('#node-deactivated').isChecked(), true)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
