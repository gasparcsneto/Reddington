const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_RUNS)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    const shows = text => page.waitForFunction(expected =>
      document.getElementById('analytics-run-count').textContent === expected, text)
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => document.getElementById('analytics-open').click())
    const refused = config.refused ? ` · ${config.refused} refused` : ''
    await shows(`Runs this month ${config.started}${refused}`)
    const field = page.getByLabel('Runs per month')
    await field.waitFor()
    assert.equal(await field.inputValue(), '0')
    // More than were started: nothing is stopped yet.
    await field.fill(String(config.started + 1))
    await page.click('#analytics-budget-save')
    await shows(`Runs this month ${config.started} of ${config.started + 1}${refused}`)
    // As many as were started: the page says what happens now.
    await field.fill(String(config.started))
    await page.click('#analytics-budget-save')
    await shows(`Runs this month ${config.started} of ${config.started}${refused} · new runs fail until the limit is raised or the month ends`)
    assert.equal(await page.locator('#analytics-run-count').getAttribute('data-status'), 'exceeded')
    assert.equal(await field.inputValue(), String(config.started))
    if (config.shot) await page.locator('#analytics-costs').screenshot({ path: config.shot })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
