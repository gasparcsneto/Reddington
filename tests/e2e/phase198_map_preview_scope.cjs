const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const held = []
    await page.route('**/api/expressions/preview', route => {
      const template = route.request().postDataJSON().template
      if (template.startsWith('Old ') || template.startsWith('Closing ')) {
        held.push(route)
        return
      }
      return route.continue()
    })
    await page.goto(process.env.REDDINGTON_MAP_PREVIEW_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Map preview scope review')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    const field = page.locator('#transform-template')
    const picker = page.locator('#expression-picker')
    const preview = page.locator('#expression-picker-preview')
    const map = field.locator('..').locator('.expression-map-btn')
    const token = '{{$node.produce.customer}}'
    const hint = 'Preview appears here.'
    async function type(value) {
      // The popover may cover the field, so dispatch the same input event as typing.
      await field.evaluate((element, text) => {
        element.value = text
        element.dispatchEvent(new Event('input', { bubbles: true }))
      }, value)
    }
    await type('Hello ' + token)
    await map.click()
    await picker.waitFor()
    await page.waitForFunction(() => document.getElementById('expression-picker-preview').textContent === 'Hello Alice')
    await type('Old ' + token)
    assert.equal(await preview.textContent(), hint)
    await page.waitForTimeout(450)
    assert.ok(held.length > 0, 'a preview request must be held')
    const old = held.splice(0)
    await type('Hello ' + token)
    assert.equal(await preview.textContent(), hint)
    await Promise.all(old.map(route => route.fulfill({ json: { rendered: 'STALE-SAMPLE' } })))
    // Do not require a timing-sensitive 250 ms assertion: neither the cleared hint
    // nor the new preview may be replaced by an old result.
    assert.notEqual(await preview.textContent(), 'STALE-SAMPLE')
    await page.waitForFunction(() => document.getElementById('expression-picker-preview').textContent === 'Hello Alice')

    await type('Closing ' + token)
    await page.waitForTimeout(450)
    assert.ok(held.length > 0)
    await page.click('#expression-picker-close')
    assert.equal(await preview.textContent(), hint)
    await Promise.all(held.splice(0).map(route => route.fulfill({ json: { rendered: 'CLOSED-SAMPLE' } })))
    await page.waitForTimeout(100)
    assert.equal(await preview.textContent(), hint)
    await type('Hello ' + token)
    await map.click()
    await page.waitForFunction(() => document.getElementById('expression-picker-preview').textContent === 'Hello Alice')
    // The inspector close path must also clear and close the separate picker.
    await page.evaluate(() => document.getElementById('node-editor-back').click())
    assert.equal(await picker.isVisible(), false)
    assert.equal(await preview.textContent(), hint)
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    assert.ok((await saved).ok())
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
