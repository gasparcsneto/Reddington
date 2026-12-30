const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE229_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="pause"]').dblclick()
    const version = page.getByLabel('Node version')
    const mode = page.locator('#wait-mode')
    assert.equal(await version.inputValue(), '1')
    assert.equal(await mode.locator('option[value="signal"]').evaluate(option => option.disabled), true)
    await version.selectOption('2')
    await mode.selectOption('signal')
    assert.equal(await page.locator('#wait-duration').isDisabled(), true)
    await version.selectOption('1')
    assert.equal(await version.inputValue(), '2')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true)
    const document = (await response.json()).workflow
    const wait = document.nodes.find(node => node.id === 'pause')
    assert.equal(wait.node_version, 2)
    assert.equal(wait.wait_for_signal, true)
    assert.equal(wait.wait_ms, undefined)
    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    await page.locator('#run-wait-deadlines li').filter({ hasText: 'Awaiting resume' }).waitFor()
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
