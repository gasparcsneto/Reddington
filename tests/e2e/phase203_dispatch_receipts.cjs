const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const config = JSON.parse(process.env.REDDINGTON_PHASE203)

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.waitForFunction(() => document.body.dataset.role === 'owner')

    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const reply = page.locator(`#cloudroom-messages [data-message="${config.message}"]`)
    await reply.getByText('Effect receipts', { exact: true }).click()
    await reply.getByText(config.chat_receipt, { exact: true }).waitFor()
    await reply.getByText(/HTTP · POST · Reply received/).waitFor()

    await page.keyboard.press('Control+k')
    await page.locator('#command-palette input').fill('Open Triggers')
    await page.getByText('Open Triggers & Run History', { exact: true }).click()
    const run = page.locator(`#triggers-history-panel [data-run-id="${config.first}"]`)
    await run.getByRole('button', { name: 'Replay in Canvas' }).click()
    await page.locator('#replay-next').click()
    const snapshot = page.locator('#replay-snapshot')
    await snapshot.getByText('Effect receipts', { exact: true }).click()
    const response = await page.request.get(`${config.base}/api/runs/${config.first}/dispatch-receipts?workspace_id=default`)
    assert.equal(response.headers()['cache-control'], 'no-store')
    const receipt = await response.json()
    await snapshot.getByText(receipt.receipts[0].operation_id, { exact: true }).waitFor()
    await page.locator('#workspace-switcher').selectOption('elsewhere')
    await snapshot.getByText(receipt.receipts[0].operation_id, { exact: true }).waitFor({ state: 'detached' })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
