const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const { base, auth, run } = JSON.parse(process.env.REDDINGTON_PHASE240)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base)
    await page.getByLabel('Operator or profile ID').fill('operator')
    await page.getByLabel('Access token').fill(auth)
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()
    await page.locator('[data-studio-view="chat"]').click()
    await page.locator('#header-overflow-toggle').click()
    await page.locator('#triggers-history-open').click()
    const drawer = page.getByRole('complementary', { name: 'Triggers and run history' })
    await drawer.getByText('Saved filters and history actions', { exact: true }).click()
    await drawer.locator('#history-status').selectOption('succeeded')
    await drawer.getByLabel('Filter name', { exact: true }).fill('Finished examples')
    const saved = page.waitForResponse(reply => reply.request().method() === 'PUT' &&
      new URL(reply.url()).pathname.startsWith('/api/run-history/presets/'))
    await drawer.getByRole('button', { name: 'Save current filters', exact: true }).click()
    assert.equal((await saved).status(), 200)
    await drawer.locator('#history-status').selectOption('all')
    await drawer.getByRole('button', { name: 'Apply saved filter', exact: true }).click()
    assert.equal(await drawer.locator('#history-status').inputValue(), 'succeeded')

    const row = drawer.locator(`.history-run-card[data-run-id="${run}"]`)
    await row.getByRole('checkbox', { name: `Select run #${run} for removal`, exact: true }).check()
    await drawer.getByRole('button', { name: 'Review selected runs for removal', exact: true }).click()
    const progress = drawer.locator('#history-action-progress')
    await progress.filter({ hasText: '1 selected · 1 remaining' }).waitFor()
    page.once('dialog', dialog => dialog.accept())
    await drawer.getByRole('button', { name: 'Confirm action', exact: true }).click()
    await progress.filter({ hasText: '0 remaining · 1 completed' }).waitFor()
    await row.waitFor({ state: 'detached' })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
