const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_PHASE195)

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    const canvas = page.locator('#annotations [data-annotation="note-1"]')
    const dialog = page.getByRole('dialog', { name: 'Workflow sticky notes' })
    const note = dialog.locator('[data-annotation="note-1"]')
    const saveRevision = async () => {
      const stored = page.waitForResponse(response =>
        new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
      await page.getByRole('button', { name: 'Save revision' }).click()
      return (await stored).json()
    }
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

    const revision = await saveRevision()
    const saved = revision.workflow.annotations[0]
    assert.equal(revision.workflow.id, config.workflow)
    assert.deepEqual([saved.format, saved.color, saved.body], ['markdown', 'rose', config.body])
    await page.reload({ waitUntil: 'networkidle' })
    await verifyMarkdown(canvas)
    await openFromChat()
    await verifyMarkdown(note)

    await dialog.getByRole('button', { name: 'Close', exact: true }).click()
    await page.click('[data-studio-view="canvas"]')
    const node = id => page.locator(`#nodes .graph-node[data-node="${id}"]`)
    const paths = page.locator('#wires path')
    const group = page.locator('#groups [data-group="group-1"]')
    const disclosure = group.locator('.canvas-group-disclosure')
    const description = group.getByLabel('Canvas group description')
    const descriptionText = 'Pack and review <shipping> together.'
    await node('pack').click()
    await page.locator('#canvas-add-group').click()
    await group.waitFor()
    const expandedHeight = await group.evaluate(el => el.style.height)
    await description.fill(descriptionText)
    await description.press('Tab')

    const verifyCollapsed = async () => {
      await disclosure.waitFor()
      assert.equal(await disclosure.getAttribute('aria-expanded'), 'false')
      assert.equal(await description.inputValue(), descriptionText)
      assert.equal(await node('pack').count(), 0)
      assert.equal(await node('review').count(), 0)
      assert.equal(await node('start').count(), 1)
      assert.equal(await node('done').count(), 1)
      assert.equal(await paths.count(), 2)
      assert.equal(await page.locator('#edge-inserts .edge-insert-btn').count(), 0)
      const incoming = await page.locator('#wires path[data-to-group="group-1"]').getAttribute('d')
      const outgoing = await page.locator('#wires path[data-from-group="group-1"]').getAttribute('d')
      return [incoming, outgoing]
    }
    await disclosure.press('Space')
    assert.equal(await disclosure.evaluate(el => document.activeElement === el), true)
    const boundaryPaths = await verifyCollapsed()
    const header = group.locator('.canvas-group-header')
    const frame = await header.boundingBox()
    const originalX = await group.evaluate(el => parseFloat(el.style.left))
    await page.mouse.move(frame.x + 4, frame.y + 8)
    await page.mouse.down()
    await page.mouse.move(frame.x + 34, frame.y + 22, { steps: 4 })
    await page.mouse.up()
    assert.ok(await group.evaluate(el => parseFloat(el.style.left)) > originalX)
    assert.notDeepEqual(await verifyCollapsed(), boundaryPaths)
    await page.keyboard.press('Control+z')
    assert.deepEqual(await verifyCollapsed(), boundaryPaths)

    await disclosure.press('Enter')
    assert.equal(await disclosure.getAttribute('aria-expanded'), 'true')
    assert.equal(await group.evaluate(el => el.style.height), expandedHeight)
    await node('pack').waitFor()
    await node('review').waitFor()
    assert.equal(await paths.count(), 3)
    assert.equal(await page.locator('#edge-inserts .edge-insert-btn').count(), 3)
    await page.keyboard.press('Control+z')
    assert.deepEqual(await verifyCollapsed(), boundaryPaths)

    const groupedRevision = await saveRevision()
    assert.deepEqual(groupedRevision.workflow.edges, revision.workflow.edges)
    assert.deepEqual(Object.fromEntries(groupedRevision.workflow.nodes.map(item => [item.id, item.position])), config.positions)
    assert.equal(groupedRevision.workflow.groups[0].description, descriptionText)
    assert.equal(groupedRevision.workflow.groups[0].collapsed, true)
    await page.reload({ waitUntil: 'networkidle' })
    assert.deepEqual(await verifyCollapsed(), boundaryPaths)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
