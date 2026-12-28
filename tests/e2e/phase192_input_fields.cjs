const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const requests = []
    page.on('request', request => {
      if (new URL(request.url()).pathname.endsWith('/upstream-fields')) requests.push(request.url())
    })
    await page.goto(process.env.REDDINGTON_INPUT_FIELDS_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Input fields review')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    const token = '{{$node.produce.customer}}'
    const customer = page.locator('#node-editor-input-fields [data-input-token]').filter({ hasText: token })
    const region = page.locator('#node-editor-input-fields [data-input-token]').filter({ hasText: '{{$node.produce.region}}' })
    await customer.waitFor()
    await region.waitFor()
    const before = requests.length
    const element = await customer.elementHandle()
    await page.waitForTimeout(1400) // one editor refresh interval, no new catalog request or replaced button
    assert.equal(requests.length, before)
    assert.equal(await element.evaluate(node => node.isConnected), true)
    await page.locator('#node-editor-input-search').fill('customer')
    await region.waitFor({ state: 'hidden' })
    const field = page.locator('#transform-template')
    await field.fill('Hello [name]')
    await field.evaluate(element => element.setSelectionRange(6, 12))
    await customer.click()
    assert.equal(await field.inputValue(), 'Hello ' + token)
    await page.click('#node-editor-back')
    await page.waitForSelector('#node-editor-modal[data-open="false"]', { state: 'attached' })
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    assert.ok((await saved).ok())
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
