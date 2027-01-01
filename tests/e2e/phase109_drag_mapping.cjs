const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    page.on('dialog', dialog => dialog.accept())
    await page.goto(process.env.REDDINGTON_MAPPING_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Mapping review')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    const field = page.locator('#transform-template')
    await field.fill('Hello [name]')
    await field.evaluate(element => element.setSelectionRange(6, 12))
    await page.locator('#transform-template + .expression-map-btn').click()
    const token = '{{$node.produce.customer}}'
    const mapped = page.locator('#expression-picker .expression-picker-item').filter({ hasText: token })
    await mapped.waitFor()
    assert.equal(await mapped.getAttribute('draggable'), 'true')
    assert.equal(await mapped.count(), 1)
    const functions = page.locator('#expression-picker [data-expression-function]')
    assert.ok(await functions.count() > 0)
    assert.notEqual(await functions.first().getAttribute('draggable'), 'true')
    const jmespath = page.locator('#expression-picker [data-expression-function="jmespath"]')
    await jmespath.waitFor()
    assert.match(await jmespath.textContent(), /jmespath:.*name/)
    await mapped.dragTo(field)
    const expected = 'Hello ' + token
    await page.waitForFunction(text => document.getElementById('transform-template').value === text, expected)
    assert.equal(await field.inputValue(), expected)
    await page.waitForFunction(() => document.querySelector('.expression-preview-rendered')?.textContent === 'Hello Alice')

    // External custom MIME data without a drag started by the picker is ignored.
    await field.evaluate(element => {
      const transfer = new DataTransfer()
      transfer.setData('application/x-reddington-expression-token', '{{input.intruder}}')
      for (const type of ['dragover', 'drop']) {
        element.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer }))
      }
    })
    assert.equal(await field.inputValue(), expected)
    // The keyboard/click alternative still inserts the same token.
    await field.fill('Hello ')
    await field.evaluate(element => element.setSelectionRange(6, 6))
    await mapped.click()
    assert.equal(await field.inputValue(), expected)
    await page.click('#expression-picker-close')
    await page.click('#node-editor-back')
    await page.waitForSelector('#node-editor-modal[data-open="false"]', { state: 'attached' })
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    const doc = response.request().postDataJSON().workflow
    assert.equal(doc.nodes.find(item => item.id === 'compose').transform.template, expected)
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
