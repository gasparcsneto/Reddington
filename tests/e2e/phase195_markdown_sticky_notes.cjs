const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_PHASE195)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    const canvas = page.locator('#annotations [data-annotation="note-1"]')
    const dialog = page.getByRole('dialog', { name: 'Workflow sticky notes' })
    const note = dialog.locator('[data-annotation="note-1"]')
    const openFromChat = async () => {
      await page.click('[data-studio-view="chat"]')
      await page.keyboard.press('Control+k')
      await page.locator('#command-palette input').fill('Open Workflow Sticky Notes')
      await page.getByText('Open Workflow Sticky Notes', { exact: true }).click()
      await dialog.waitFor()
    }
    const verifyMarkdown = async source => {
      const preview = source.locator('.canvas-sticky-preview')
      await preview.getByRole('heading', { name: 'Shipping' }).waitFor()
      assert.deepEqual(await preview.locator('strong, code, em').allTextContents(), ['Ready', 'checks', 'review'])
      assert.deepEqual(await preview.getByRole('listitem').allTextContents(), ['One', 'Two'])
      assert.ok((await preview.textContent()).includes('<em>shown as text</em>'))
      assert.equal(await source.getByRole('button', { name: 'Set sticky note color rose' }).getAttribute('aria-pressed'), 'true')
    }

    assert.equal(await canvas.getByLabel('Sticky note body').inputValue(), '**Still plain**')
    await openFromChat()
    await note.getByLabel('Sticky note format').selectOption('markdown')
    await note.getByLabel('Sticky note body').fill(config.body)
    await note.getByRole('button', { name: 'Preview', exact: true }).click()
    await note.getByRole('button', { name: 'Set sticky note color rose' }).click()
    await verifyMarkdown(note)
    await dialog.getByRole('button', { name: 'Close', exact: true }).click()
    await page.click('[data-studio-view="canvas"]')
    await verifyMarkdown(canvas)

    const stored = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const revision = await (await stored).json()
    const saved = revision.workflow.annotations[0]
    assert.equal(revision.workflow.id, config.workflow)
    assert.deepEqual([saved.format, saved.color, saved.body], ['markdown', 'rose', config.body])
    await page.reload({ waitUntil: 'networkidle' })
    await verifyMarkdown(canvas)
    await openFromChat()
    await verifyMarkdown(note)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
