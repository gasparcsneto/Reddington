const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const schedule = process.env.REDDINGTON_TEST_SCHEDULE ?? 'every monday at 9am'
    const zone = process.env.REDDINGTON_TEST_SCHEDULE_ZONE ?? 'America/New_York'
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(process.env.REDDINGTON_PHASE230_BASE + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="start"]').dblclick()
    await page.locator('#trigger-schedule').fill(schedule)
    await page.locator('#trigger-timezone').fill(zone)
    await page.locator('#node-editor-back').click()
    const save = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const stored = await save
    assert.equal(stored.ok(), true)
    const graph = (await stored.json()).workflow
    const ref = graph.nodes.find(node => node.id === 'start')
    assert.equal(ref.trigger.schedule, `TZ=${zone} ${schedule}`)
    await page.reload({ waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="start"]').dblclick()
    assert.equal(await page.locator('#trigger-schedule').inputValue(), schedule)
    assert.equal(await page.locator('#trigger-timezone').inputValue(), zone)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
