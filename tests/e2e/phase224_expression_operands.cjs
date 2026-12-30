const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const base = process.env.REDDINGTON_PHASE224_BASE
  const template = process.env.REDDINGTON_PHASE224_TEXT
  const name = process.env.REDDINGTON_EXPRESSION_HELP ?? 'replace'
  const expected = process.env.REDDINGTON_EXPRESSION_RESULT ?? '{{input.marker}}/{{input.marker}}'
  const helpText = process.env.REDDINGTON_EXPRESSION_HELP_TEXT ?? 'text input.path'
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="compose"]').dblclick()
    const field = page.locator('#transform-template')
    await field.fill(template)
    await page.locator('#transform-template + .expression-map-btn').click()
    const help = page.locator('#expression-picker [data-expression-function="' + name + '"]')
    await help.waitFor()
    assert.ok((await help.textContent()).includes(helpText))
    await page.waitForFunction(result =>
      document.querySelector('.expression-preview-rendered')?.textContent === result, expected)
    await page.locator('#expression-picker-close').click()
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const response = await saved
    assert.equal(response.ok(), true)
    const document = (await response.json()).workflow
    assert.equal(document.nodes.find(node => node.id === 'compose').transform.template, template)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
