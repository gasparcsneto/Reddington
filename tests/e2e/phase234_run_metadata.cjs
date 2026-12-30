const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const config = JSON.parse(process.env.REDDINGTON_PHASE234)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    const drawer = page.locator('#triggers-history-panel')
    const row = id => drawer.locator(`[data-run-id="${id}"]`)
    const dialog = page.getByRole('dialog', { name: /annotation/ })
    const save = () => dialog.getByRole('button', { name: 'Save annotation' })
    const annotate = async (source, id) => {
      await source.locator('.run-annotation-action').click()
      await dialog.getByRole('heading', { name: `Run #${id} annotation` }).waitFor()
      await page.waitForFunction(() => !document.querySelector('#run-annotation-dialog fieldset').disabled)
    }
    const get = async id => (await page.request.get(`${config.base}/api/runs/${id}/annotation`)).json()
    await page.keyboard.press('Control+k')
    await page.locator('#command-palette input').fill('Open Triggers')
    await page.getByText('Open Triggers & Run History', { exact: true }).click()
    await annotate(row(config.first), config.first)
    await dialog.getByLabel('Metadata (JSON)').fill('{"ticket":"A-17"}')
    await dialog.getByLabel('Estimated manual duration (seconds)').fill('20')
    await save().click()
    await dialog.waitFor({ state: 'hidden' })
    const first = await get(config.first)
    assert.deepEqual(first.metadata, { ticket: 'A-17' })
    assert.equal(first.time_saved.manual_baseline_ms, 20_000)
    await drawer.getByLabel('Metadata key').fill('ticket')
    await drawer.getByLabel('Metadata key').press('Tab')
    await row(config.second).waitFor({ state: 'hidden' })
    await row(config.first).getByText(/Estimated savings/).waitFor()
    await drawer.getByRole('button', { name: 'Close', exact: true }).click()

    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const reply = page.locator(`#cloudroom-messages [data-message="${config.assistant}"]`)
    await annotate(reply, config.second)
    await dialog.getByLabel('Metadata (JSON)').fill('{"source":"chat"}')
    await save().click()
    await dialog.waitFor({ state: 'hidden' })
    assert.deepEqual((await get(config.second)).metadata, { source: 'chat' })
    assert.deepEqual((await get(config.first)).metadata, { ticket: 'A-17' })

    await page.locator('[data-studio-view="canvas"]').click()
    await page.locator('#header-overflow-toggle').click()
    await page.locator('#run-report-baseline').fill('30')
    await page.locator('#run-report-paths').fill('{"checked":["done","checked"]}')
    await page.locator('#header-overflow-toggle').click()
    const saved = page.waitForResponse(response => new URL(response.url()).pathname === '/api/workflows' &&
      response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true)
    assert.deepEqual((await response.json()).workflow.run_reporting, {
      manual_baseline_ms: 30_000, metadata_paths: { checked: ['done', 'checked'] },
    })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
