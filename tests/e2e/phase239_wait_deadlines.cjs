const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const { base, auth } = JSON.parse(process.env.REDDINGTON_PHASE239)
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

    async function save() {
      await page.locator('#node-editor-back').press('Enter')
      const result = page.waitForResponse(reply => reply.request().method() === 'POST' &&
        new URL(reply.url()).pathname === '/api/workflows')
      await page.getByRole('button', { name: 'Save revision', exact: true }).click()
      const response = await result
      assert.equal(response.status(), 201)
      return (await response.json()).workflow.nodes.find(node => node.id === 'pause')
    }

    const wait = page.locator('.graph-node[data-node="pause"]')
    await wait.dblclick()
    await page.locator('#wait-mode').selectOption('date')
    const utc = new Date(Date.now() + 180000)
    utc.setUTCSeconds(0, 0)
    await page.getByLabel('Wait until (UTC)', { exact: true }).fill(utc.toISOString().slice(0, 16))
    const absolute = await save()
    assert.equal(absolute.wait_until_ms, utc.getTime())
    assert.equal(absolute.wait_ms, undefined)

    await wait.dblclick()
    await page.getByLabel('Node version').selectOption('3')
    await page.locator('#wait-mode').selectOption('signal')
    await page.locator('#wait-signal-limit').selectOption('duration')
    await page.getByLabel('Wait duration (milliseconds)', { exact: true }).fill('60000')
    const bounded = await save()
    assert.equal(bounded.wait_for_signal, true)
    assert.equal(bounded.wait_ms, 60000)
    assert.equal(bounded.wait_until_ms, undefined)
    assert.equal(bounded.node_version, 3)

    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    const pending = page.locator('#run-wait-deadlines li').filter({ hasText: 'Awaiting resume until' })
    await pending.getByRole('button', { name: 'Wait webhook', exact: true }).click()
    const dialog = page.getByRole('dialog', { name: /wait webhook/ })
    const response = page.waitForResponse(reply => reply.url().endsWith('/webhook-grant') && reply.request().method() === 'PUT')
    await dialog.getByRole('button', { name: 'Create one-time webhook' }).click()
    assert.equal((await response).status(), 201)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
