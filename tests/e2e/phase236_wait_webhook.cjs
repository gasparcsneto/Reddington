const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const config = JSON.parse(process.env.REDDINGTON_PHASE236)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base)
    await page.getByLabel('Operator or profile ID').fill('operator')
    await page.getByLabel('Access token').fill(config.auth)
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()

    async function resume(source, receipt) {
      await source.getByRole('button', { name: 'Wait webhook', exact: true }).click()
      const dialog = page.getByRole('dialog', { name: /wait webhook/ })
      if (receipt) {
        await dialog.getByLabel('Callback response').selectOption('202')
        await dialog.getByLabel('Response JSON').fill(JSON.stringify(receipt))
      }
      const response = page.waitForResponse(reply => reply.url().endsWith('/webhook-grant') && reply.request().method() === 'PUT')
      await dialog.getByRole('button', { name: 'Create one-time webhook' }).click()
      const granted = await response
      assert.equal(granted.status(), 201)
      assert.deepEqual(Object.keys(await granted.json()), ['expires_ms'])
      await dialog.getByLabel('Authorization header').waitFor()
      const credential = await dialog.getByLabel('Authorization header').inputValue()
      assert.equal(/^Bearer [A-Za-z0-9_-]{43}$/.test(credential), true)
      const address = await dialog.getByLabel('POST address').inputValue()
      const delivered = await page.request.post(address, { headers: {
        Authorization: credential, 'Content-Type': 'application/json',
      }, data: { result: 'browser' } })
      assert.equal(delivered.status(), receipt ? 202 : 204)
      if (receipt) assert.deepEqual(await delivered.json(), receipt)
      await dialog.getByRole('button', { name: 'Close', exact: true }).click()
      await page.locator('#wait-webhook-dialog').waitFor({ state: 'detached' })
      assert.equal(await page.getByLabel('Authorization header').count(), 0)
    }

    await page.locator('.graph-node[data-node="pause"]').waitFor()
    await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()
    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    await resume(page.locator('#run-wait-deadlines li').filter({ hasText: 'Awaiting resume' }))
    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    await resume(page.locator(`#cloudroom-messages [data-message="${config.assistant}"]`), { acknowledged: 'chat' })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
