const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function nativeForm(browser, studio, errors) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
  page.on('pageerror', error => errors.push(error.message))
  await page.goto(studio)
  await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()

  async function respond(host, value) {
    const card = page.locator(`#human-input-form-${host}`)
    const time = card.getByLabel('Departure *', { exact: true })
    await time.waitFor()
    assert.equal(await time.getAttribute('type'), 'time')
    assert.equal(await card.getByLabel('Arrival', { exact: true }).inputValue(), '09:00')
    await time.fill(value)
    const response = page.waitForResponse(reply => reply.request().method() === 'POST' &&
      /\/api\/human-tasks\/[^/]+\/respond$/.test(new URL(reply.url()).pathname))
    await card.getByRole('button', { name: 'Submit', exact: true }).click()
    const reply = await response
    assert.equal(reply.status(), 200)
    assert.equal(reply.request().postDataJSON().values.departure, value)
    await time.waitFor({ state: 'hidden' })
  }

  await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
  await page.locator('.graph-node[data-node="ask"]').dblclick()
  await respond('inspector', '08:25:10')
  await page.locator('#node-editor-back').press('Enter')
  await page.locator('[data-studio-view="chat"]').click()
  await page.locator('#chat-prompt').fill('Collect the next departure time.')
  await page.locator('#chat-run').click()
  await respond('chat', '10:45:05')
  await page.close()
}

async function main() {
  const { base, slug, studio } = JSON.parse(process.env.REDDINGTON_PHASE241)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  const errors = []
  try {
    const first = await browser.newPage()
    const second = await browser.newPage()
    const attempts = []
    for (const page of [first, second]) {
      page.on('pageerror', error => errors.push(error.message))
      await page.route(`**/api/run/${slug}`, async route => {
        attempts.push({ body: route.request().postDataJSON(), key: route.request().headers()['idempotency-key'] })
        const response = await route.fetch()
        // The server finished the first run but the browser lost the answer.
        if (attempts.length === 1) await route.abort('connectionreset')
        else await route.fulfill({ response })
      })
      await page.goto(`${base}/app/${slug}`)
      await page.getByText('Page 1 of 2', { exact: true }).waitFor()
    }
    const next = page => page.getByRole('button', { name: 'Next', exact: true })
    const visitor = page => page.getByLabel('Visitor', { exact: true })
    await next(first).click()
    assert.equal(await visitor(first).evaluate(input => input.validity.valueMissing), true)
    await visitor(first).fill('Ada')
    await visitor(second).fill('Grace')
    await next(first).click()
    await first.getByText('Page 2 of 2', { exact: true }).waitFor()
    await first.getByRole('button', { name: 'Previous', exact: true }).click()
    assert.equal(await visitor(first).inputValue(), 'Ada')
    assert.equal(await visitor(second).inputValue(), 'Grace')
    await next(first).click()
    await next(second).click()
    assert.equal(attempts.length, 0)
    const clock = first.getByLabel('Arrival time', { exact: true })
    assert.equal(await clock.getAttribute('type'), 'time')
    await clock.fill('09:15:30')
    await first.getByLabel('Party size', { exact: true }).fill('2')
    const submit = first.getByRole('button', { name: 'Run workflow', exact: true })
    await submit.click()
    await first.locator('#runner-status[data-error="true"]').waitFor()
    await submit.click()
    await first.locator('#runner-status[data-error="false"]').filter({ hasText: /Run \d+ · succeeded/ }).waitFor()
    assert.equal(attempts.length, 2)
    assert.match(attempts[0].key, /^[a-f0-9]{32}$/)
    assert.deepEqual(attempts[0].body, { prompt: 'Ada', hour: '09:15:30', party: 2, outdoors: false })
    assert.deepEqual(attempts[1], attempts[0])
    await submit.click()
    await first.locator('#runner-status[data-error="false"]').filter({ hasText: /Run \d+ · succeeded/ }).waitFor()
    assert.equal(attempts.length, 3)
    assert.deepEqual(attempts[2], attempts[0])
    await first.close()
    await second.close()
    await nativeForm(browser, studio, errors)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
