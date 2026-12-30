const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE226_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="pause"]').dblclick()
    await page.locator('#wait-mode').selectOption('signal')
    assert.equal(await page.locator('#wait-duration').isDisabled(), true)
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true)
    const document = (await response.json()).workflow
    const node = document.nodes.find(candidate => candidate.id === 'pause')
    assert.equal(node.wait_for_signal, true)
    assert.equal(node.wait_ms, undefined)
    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    const waiting = page.locator('#run-wait-deadlines li').filter({ hasText: 'Awaiting resume' })
    await waiting.waitFor()
    const resumed = page.waitForResponse(result =>
      /\/api\/runs\/\d+\/waits\/pause\/resume$/.test(new URL(result.url()).pathname)
      && result.request().method() === 'POST')
    await waiting.getByRole('button', { name: 'Resume now' }).click()
    assert.equal((await resumed).ok(), true)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
