const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(process.env.REDDINGTON_PHASE233_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => document.getElementById('fit-view').click())
    await page.locator('.graph-node[data-node="merge"]').dblclick()
    await page.locator('#transform-operation').selectOption('merge_sql')
    await page.locator('#transform-array-path').fill('["left"]')
    await page.locator('#transform-other-path').fill('["right"]')
    await page.locator('#transform-sql').fill(process.env.REDDINGTON_PHASE233_QUERY)
    await page.locator('#transform-output').fill('merged')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.ok(response.ok())
    const workflow = (await response.json()).workflow
    assert.equal(workflow.nodes.find(node => node.id === 'merge').transform.template, process.env.REDDINGTON_PHASE233_QUERY)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
