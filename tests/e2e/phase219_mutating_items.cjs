const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE219_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="worker"]').dblclick()
    await page.getByLabel('Execute Once', { exact: true }).uncheck()
    await page.locator('#http-max-mutating-items').fill('4')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const persisted = await saved
    assert.equal(persisted.status(), 201)
    const { workflow } = await persisted.json()
    const node = workflow.nodes.find(item => item.id === 'worker')
    assert.equal(node.http.max_mutating_items, 4)
    assert.equal(node.execute_once, undefined)
    await page.reload({ waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="worker"]').dblclick()
    assert.equal(await page.locator('#http-max-mutating-items').inputValue(), '4')
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
