const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_PHASE209_BASE + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="join"]').dblclick()
    await page.locator('#node-editor-modal[data-open="true"]').waitFor({ timeout: 8000 })
    await page.locator('#join-legacy-output').selectOption('first')
    await page.locator('#node-editor-back').click()
    const published = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows'
      && response.request().method() === 'POST' && response.ok())
    await page.getByRole('button', { name: 'Save revision' }).click()
    const workflow = (await (await published).json()).workflow
    assert.equal(workflow.schema_version, 32)
    assert.equal(workflow.nodes.find(node => node.id === 'join').join_first_produced, true)
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
