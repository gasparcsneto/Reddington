const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const { base, first, second, secondHash } = JSON.parse(process.env.REDDINGTON_PACKAGE_REVIEW)

async function run() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('[data-rail-panel="system"]').click()
    await page.locator('#explorer-tabs').getByRole('button', { name: 'Integrations', exact: true }).click()
    const section = page.locator('details.hub-section').filter({ has: page.locator('summary', { hasText: /^Packages \(/ }) })
    await section.locator('summary').click()
    const input = section.locator('textarea')
    const inspect = section.getByRole('button', { name: 'Inspect package', exact: true })
    const preview = section.getByRole('button', { name: 'Preview import', exact: true })
    const importButton = section.getByRole('button', { name: 'Import', exact: true })
    await input.fill(first)
    await inspect.click()
    await preview.waitFor()
    await input.fill(second)
    assert.equal(await preview.count(), 0)
    assert.equal(await importButton.count(), 0)

    // Deliver the old inspection after the user replaced the package.
    let release, entered
    const reached = new Promise(resolve => { entered = resolve })
    const gate = new Promise(resolve => { release = resolve })
    const pattern = '**/api/packages/inspect**'
    await page.route(pattern, async route => {
      const response = await route.fetch()
      entered()
      await gate
      await route.fulfill({ response })
    })
    await input.fill(first)
    await inspect.click()
    await reached
    await input.fill(second)
    const oldResponse = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/packages/inspect')
    release()
    await (await oldResponse).finished()
    await page.unroute(pattern)
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    assert.equal(await preview.count(), 0)
    assert.equal(await importButton.count(), 0)

    await inspect.click()
    await preview.waitFor()
    const sent = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/packages/import')
    await preview.click()
    const response = await sent
    assert.ok(response.ok())
    const body = response.request().postDataJSON()
    assert.equal(body.package, second)
    assert.equal(body.expected_sha256, secondHash)
    assert.equal(body.dry_run, true)
  } finally {
    await browser.close()
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
