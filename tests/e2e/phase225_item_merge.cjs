const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE225_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="merge"]').dblclick()
    await page.locator('#transform-operation').selectOption('merge_lists')
    await page.locator('#transform-array-path').fill('["left"]')
    await page.locator('#transform-other-path').fill('["right"]')
    await page.locator('#transform-mode').selectOption('combine')
    await page.locator('#transform-keys').fill('["key"]')
    await page.locator('#transform-output').fill('merged')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true, await response.text())
    const { workflow } = await response.json()
    assert.equal(workflow.item_mode, true)
    const transform = workflow.nodes.find(node => node.id === 'merge').transform
    assert.equal(transform.operation, 'merge_lists')
    assert.deepEqual(transform.array_path, ['left'])
    assert.deepEqual(transform.other_path, ['right'])
    assert.deepEqual(transform.keys, ['key'])
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
