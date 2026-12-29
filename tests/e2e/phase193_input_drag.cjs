const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_INPUT_DRAG_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Input drag review')?.click()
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
    assert.equal(await customer.getAttribute('draggable'), 'true')
    const shortcut = page.locator('#node-editor-input-fields button').filter({ hasText: 'Variables and context' })
    assert.notEqual(await shortcut.getAttribute('draggable'), 'true')
    const field = page.locator('#transform-template')
    await field.fill('Hello [name]')
    await field.evaluate(element => element.setSelectionRange(6, 12))
    await customer.dragTo(field)
    const expected = 'Hello ' + token
    await page.waitForFunction(text => document.getElementById('transform-template').value === text, expected)
    assert.equal(await field.inputValue(), expected)

    // A foreign custom payload cannot insert a reference.
    await field.evaluate(element => {
      const transfer = new DataTransfer()
      transfer.setData('application/x-reddington-input-token', '{{input.intruder}}')
      for (const type of ['dragover', 'drop']) {
        element.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer }))
      }
    })
    assert.equal(await field.inputValue(), expected)
    assert.equal(await field.getAttribute('data-expression-drop'), null)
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
