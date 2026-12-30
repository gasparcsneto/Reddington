const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_PHASE208_BASE + '/', { waitUntil: 'networkidle' })
    const explorerOpen = await page.locator('#workspace').evaluate(
      node => ['ai', 'data', 'credentials', 'system'].includes(node.dataset.panel))
    if (!explorerOpen) await page.locator('[data-rail-panel="system"]').click()
    await page.locator('#explorer-tabs button', { hasText: /^\s*Integrations\s*$/ }).click()
    const section = page.locator('.hub-section', { has: page.locator('summary', { hasText: /^Convert an n8n workflow/ }) })
    await section.locator('summary').click()
    await section.getByPlaceholder('Paste an exported n8n workflow JSON').fill(process.env.REDDINGTON_PHASE208_SOURCE)
    const imported = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/integrations/n8n/convert'
      && response.request().method() === 'POST' && response.ok())
    await section.getByRole('button', { name: 'Import as workflow' }).click()
    const workflow = (await (await imported).json()).workflow
    assert.equal(workflow.permission_mode, 'plan')
    assert.equal(workflow.item_mode, true)
    await page.getByRole('button', { name: 'Preview plan', exact: true }).waitFor()
    await page.locator('#header-overflow-toggle').click()
    assert.equal(await page.getByLabel('Track paired workflow items').isChecked(), true)
    await page.locator('#header-overflow-toggle').click()
    const previewed = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows/browser-first-item/plan'
      && response.request().method() === 'POST' && response.ok())
    await page.getByRole('button', { name: 'Preview plan', exact: true }).click()
    const plan = await (await previewed).json()
    assert.equal(plan.dry_run, true)
    assert.deepEqual(plan.nodes.map(node => node.id), ['start', 'mark', 'mark-2'])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
