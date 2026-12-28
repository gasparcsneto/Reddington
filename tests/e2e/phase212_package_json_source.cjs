const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const { base, valid, invalid } = JSON.parse(process.env.REDDINGTON_PACKAGE_JSON_SOURCE)

async function run() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('[data-rail-panel="system"]').click()
    await page.locator('#explorer-tabs').getByRole('button', { name: 'Integrations', exact: true }).click()
    const section = page.locator('details.hub-section').filter({ has: page.locator('summary', { hasText: /^Packages \(/ }) })
    await section.locator('summary').click()
    const send = async (button, path, source, status) => {
      const input = section.locator('textarea')
      if (await input.inputValue() !== source) await input.fill(source)
      const result = page.waitForResponse(item => item.request().method() === 'POST' &&
        new URL(item.url()).pathname === path)
      await section.getByRole('button', { name: button, exact: true }).click()
      const response = await result
      assert.equal(response.status(), status)
      assert.equal(response.request().postDataJSON().package, source)
      return response.json()
    }
    assert.match((await send('Inspect package', '/api/packages/inspect', invalid, 400)).message,
      /duplicate JSON object key/)
    const validReport = await send('Inspect package', '/api/packages/inspect', valid, 200)
    assert.equal(validReport.package.id, 'p212-kit')
    await section.getByRole('button', { name: 'Preview import', exact: true }).waitFor()
    await send('Preview import', '/api/packages/import', valid, 200)
  } finally {
    await browser.close()
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
