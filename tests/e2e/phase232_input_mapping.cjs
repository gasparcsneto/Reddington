const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const name = '{{$node.sample.customer.name}}'
const sku = '{{$node.sample.items.0.sku}}'
const type = 'application/x-reddington-expression-token'

async function main() {
  const base = process.env.REDDINGTON_PHASE232_BASE
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => document.getElementById('fit-view').click())
    await page.locator('.graph-node[data-node="compose"]').dblclick()
    const pane = page.locator('#node-editor-input-fields')
    const field = page.locator('#transform-template')
    const search = page.locator('#node-editor-input-search')
    const findToken = token => pane.locator(`[data-input-token="${token}"]`)
    await findToken(name).waitFor()
    assert.equal(await pane.getByRole('button', { name: '$node.sample.private.password', exact: true }).count(), 0)
    assert.doesNotMatch(await pane.textContent(), /opaque example/)
    await search.fill('customer.name')
    assert.equal(await findToken(sku).count(), 0)

    const foreign = await page.evaluateHandle(([type, name]) => {
      const data = new DataTransfer()
      data.setData(type, name)
      return data
    }, [type, name])
    await field.dispatchEvent('drop', { dataTransfer: foreign })
    assert.equal(await field.inputValue(), 'Initial')
    await foreign.dispose()

    const abandoned = await page.evaluateHandle(() => new DataTransfer())
    await findToken(name).dispatchEvent('dragstart', { dataTransfer: abandoned })
    await page.locator('[data-input-tab="json"]').click()
    const samples = JSON.parse(await pane.locator('pre').textContent())
    assert.deepEqual(samples, { '$node.sample.customer.name': 'Ada' })
    await field.dispatchEvent('drop', { dataTransfer: abandoned })
    assert.equal(await field.inputValue(), 'Initial')
    await abandoned.dispose()

    await page.locator('[data-input-tab="schema"]').click()
    await field.fill('')
    await field.focus()
    await search.fill('customer.name')
    await findToken(name).click()
    assert.equal(await field.inputValue(), name)
    await field.fill('')
    await findToken(name).dragTo(field)
    assert.equal(await field.inputValue(), name)
    await field.fill(name + ' / ')
    await search.fill('items.0.sku')
    await page.locator('[data-input-tab="table"]').click()
    assert.equal(await pane.locator('tbody tr td:last-child').textContent(), 'cedar')
    await findToken(sku).dragTo(field)
    assert.equal(await field.inputValue(), name + ' / ' + sku)
    await page.waitForFunction(() =>
      document.getElementById('node-editor-expression-preview')?.textContent === 'Ada / cedar')

    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true)
    const workflow = (await response.json()).workflow
    assert.equal(workflow.nodes.find(node => node.id === 'compose').transform.template, name + ' / ' + sku)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
