const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  let releaseTrigger
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const held = new Promise(resolve => { releaseTrigger = resolve })
    let triggerRequested
    const requested = new Promise(resolve => { triggerRequested = resolve })
    let requests = 0
    await page.route('**/upstream-sample?*', async route => {
      requests += 1
      if (!new URL(route.request().url()).searchParams.has('source_node')) {
        triggerRequested()
        await held
      }
      await route.continue()
    })
    await page.goto(process.env.REDDINGTON_SAMPLE_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Structured sample')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    const host = page.locator('#node-editor-input-fields')
    await host.locator('[data-input-token]').filter({ hasText: '{{$node.produce.customer}}' }).waitFor()
    assert.equal(requests, 0, 'sample was fetched without opening its tab')
    await page.locator('[data-input-tab="sample"]').click()
    await requested
    await page.locator('#node-editor-sample-source').selectOption('produce')
    const pre = host.locator('[data-input-sample="true"]')
    await pre.waitFor()
    const shown = JSON.parse(await pre.textContent())
    assert.equal(shown.customer, 'Alice')
    assert.deepEqual(shown.typed, { count: 3, missing: null, ok: true })
    assert.equal(shown.password, '***')
    assert.equal(shown.items.length, 16)
    assert.ok(!(await host.innerText()).includes('bluebird'))
    assert.ok(!(await host.innerText()).includes(process.env.REDDINGTON_SAMPLE_OPAQUE))
    assert.match(await host.innerText(), /Sample truncated/)
    const response = page.waitForResponse(r => new URL(r.url()).pathname.endsWith('/upstream-sample') &&
      !new URL(r.url()).searchParams.has('source_node'))
    releaseTrigger()
    await response
    await page.waitForLoadState('networkidle')
    assert.equal(JSON.parse(await pre.textContent()).customer, 'Alice', 'stale trigger response replaced source')
    await page.locator('[data-input-tab="json"]').click()
    assert.equal(await pre.count(), 0)
    await host.locator('pre.input-catalog-json').waitFor()
  } finally {
    releaseTrigger?.()
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
