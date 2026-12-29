const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const FILE = process.env.REDDINGTON_REPLY_FILE

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    page.on('dialog', dialog => dialog.accept())
    const open = async () => {
      await page.goto(process.env.REDDINGTON_REPLY_BASE + '/', { waitUntil: 'networkidle' })
      await page.evaluate(() => {
        [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'File reply review')?.click()
      })
      const node = page.locator('#nodes .graph-node[data-node="reply"]')
      await node.waitFor()
      await page.evaluate(() => document.getElementById('fit-view').click())
      await node.dblclick()
      await page.waitForSelector('#node-editor-modal[data-open="true"]')
    }
    // The node editor covers the header, so Save is clicked by script.
    const press = () => page.evaluate(() => document.getElementById('save').click())
    const save = async () => {
      const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
        new URL(response.url()).pathname === '/api/workflows')
      await press()
      const response = await saved
      assert.ok(response.ok(), 'save returned ' + response.status() + ' ' + await response.text())
      return response.request().postDataJSON().workflow.nodes.find(item => item.id === 'reply').transform
    }
    const kind = page.locator('#transform-content-type')
    const file = page.locator('#transform-file-id')
    const inline = page.locator('#transform-file-inline')
    const body = page.locator('#transform-template')
    const path = page.locator('#transform-value-path')
    const shown = async () => [await file.isVisible(), await inline.isVisible(), await body.isVisible(), await path.isVisible()]

    // A step that answers with text has its body fields and no file fields.
    await open()
    assert.deepEqual(await shown(), [false, false, true, true])
    assert.equal(await body.inputValue(), 'typed before')
    await path.fill('["order"]')

    // Sent as a file, it is the other way round, as soon as it is chosen.
    await kind.selectOption({ label: 'a file from the File Vault' })
    assert.deepEqual(await shown(), [true, true, false, false])

    // A placeholder is refused on the page, and nothing is sent.
    let posted = 0
    page.on('request', request => {
      if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/workflows') posted += 1
    })
    for (const wrong of ['', '{{input.file_id}}', 'file-{{input.n}}']) {
      await file.fill(wrong)
      await press()
      await page.waitForFunction(() => document.getElementById('status').textContent.includes('A placeholder is not taken'))
      await page.evaluate(() => { document.getElementById('status').textContent = '' })
    }
    assert.equal(posted, 0)

    // The file is the whole answer: what was typed for a body is not sent with it.
    await file.fill('  ' + FILE + ' ')
    assert.deepEqual(await save(), { operation: 'respond', content_type: 'file', file_id: FILE })
    await inline.check()
    assert.deepEqual(await save(), { operation: 'respond', content_type: 'file', file_id: FILE, file_inline: true })

    // Opened again, it reads as it was saved.
    await open()
    assert.equal(await kind.inputValue(), 'file')
    assert.deepEqual(await shown(), [true, true, false, false])
    assert.equal(await file.inputValue(), FILE)
    assert.equal(await inline.isChecked(), true)
    await page.locator('#transform-status-code').fill('201')
    assert.deepEqual(await save(), {
      operation: 'respond', content_type: 'file', status_code: 201, file_id: FILE, file_inline: true,
    })

    // Sent as text again, the file is not part of the step.
    await kind.selectOption('text')
    assert.deepEqual(await shown(), [false, false, true, true])
    await body.fill('no file')
    assert.deepEqual(await save(), {
      operation: 'respond', content_type: 'text', status_code: 201, template: 'no file',
    })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
