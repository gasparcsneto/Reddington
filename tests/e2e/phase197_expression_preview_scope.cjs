const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    let holdOld, holdClosing, oldCalls = 0, closingCalls = 0
    const oldHeld = new Promise(resolve => { holdOld = resolve })
    const closingHeld = new Promise(resolve => { holdClosing = resolve })
    await page.route('**/api/expressions/preview', route => {
      const template = route.request().postDataJSON().template
      if (template.startsWith('Old ')) {
        oldCalls++
        if (oldCalls === 1) holdOld(route)
        else return route.fulfill({ json: { rendered: 'DUPLICATE-SAMPLE' } })
        return
      }
      if (template.startsWith('Closing ')) {
        closingCalls++
        if (closingCalls === 1) {
          holdClosing(route)
          return
        }
      }
      return route.continue()
    })
    await page.goto(process.env.REDDINGTON_PREVIEW_SCOPE_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Preview scope review')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    const field = page.locator('#transform-template')
    const preview = page.locator('#node-editor-expression-preview')
    const token = '{{$node.produce.customer}}'
    await field.fill('Old ' + token)
    const old = await oldHeld
    await page.waitForTimeout(1450)
    assert.equal(oldCalls, 1, 'identical in-flight preview must not be requested by the timer')
    await field.fill('Hello ' + token)
    await page.waitForFunction(() => document.getElementById('node-editor-expression-preview').textContent === 'Hello Alice')
    await old.fulfill({ json: { rendered: 'STALE-SAMPLE' } })
    await page.waitForTimeout(100)
    assert.equal(await preview.textContent(), 'Hello Alice')

    await field.fill('Closing ' + token)
    const closing = await closingHeld
    await page.click('#node-editor-back')
    const hint = 'Result preview appears when a parameter uses {{ ... }}.'
    assert.equal(await preview.textContent(), hint)
    await closing.fulfill({ json: { rendered: 'CLOSED-SAMPLE' } })
    await page.waitForTimeout(100)
    assert.equal(await preview.textContent(), hint)
    await node.dblclick()
    await field.fill('Hello ' + token)
    await page.waitForFunction(() => document.getElementById('node-editor-expression-preview').textContent === 'Hello Alice')
    await page.click('#node-editor-back')
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    assert.ok((await saved).ok())
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
