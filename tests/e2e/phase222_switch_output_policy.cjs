const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE222_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    const node = page.locator('.graph-node[data-node="edit"]')
    await node.dblclick()
    const routing = page.locator('#switch-item-routing')
    assert.match(await routing.evaluate(input => input.labels[0].textContent), /Item routing/)
    await routing.selectOption('discard_unmatched')
    await page.getByLabel('Always Output Data', { exact: true }).check()
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true, await response.text())
    const document = (await response.json()).workflow
    assert.equal(document.nodes.find(node => node.id === 'edit').switch.item_routing, 'discard_unmatched')
    await page.reload({ waitUntil: 'networkidle' })
    assert.equal(await node.locator('.port-rest').count(), 0)
    assert.equal(await node.locator('.port-fast').count(), 1)
    assert.equal(await node.locator('.port-error').count(), 1)
    await page.locator('.graph-node[data-node="out-error"]').dblclick()
    assert.equal(await page.locator('#source-port').inputValue(), 'error')
    await page.locator('#node-editor-back').click()
    await node.dblclick()
    assert.equal(await routing.inputValue(), 'discard_unmatched')
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
