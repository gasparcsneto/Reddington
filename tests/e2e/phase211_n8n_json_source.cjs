const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const { base, valid, invalid } = JSON.parse(process.env.REDDINGTON_N8N_JSON_SOURCE)

async function run() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('[data-rail-panel="system"]').click()
    await page.locator('#explorer-tabs').getByRole('button', { name: 'Integrations', exact: true }).click()
    const section = page.locator('details.hub-section').filter({ has: page.locator('summary', { hasText: 'Convert an n8n workflow' }) })
    await section.locator('summary').click()
    const convert = async (source, status) => {
      await section.locator('textarea').fill(source)
      const response = page.waitForResponse(item => item.request().method() === 'POST' &&
        new URL(item.url()).pathname === '/api/integrations/n8n/convert')
      await section.getByRole('button', { name: 'Preview conversion', exact: true }).click()
      const result = await response
      assert.equal(result.status(), status)
      assert.equal(result.request().postDataJSON().workflow, source)
      return result.json()
    }
    const refused = await convert(invalid, 400)
    assert.match(refused.message, /duplicate JSON object key/)
    assert.ok(!refused.message.includes('private-label'))
    const accepted = await convert(valid, 200)
    assert.equal(accepted.report.valid, true)
    await section.locator('[data-n8n-summary]').waitFor()
    assert.match(await section.locator('[data-n8n-summary]').innerText(), /2 of 2/)
  } finally {
    await browser.close()
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
