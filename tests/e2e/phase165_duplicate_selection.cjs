const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_DUPLICATE_SELECTION_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Duplicate linear selection')?.click()
    })
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="omega"]'))
    await page.evaluate(() => document.getElementById('fit-view').click())
    const node = id => page.locator('#nodes .graph-node[data-node="' + id + '"]')
    const ids = () => page.locator('#nodes .graph-node').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const original = ['start', 'entry', 'alpha', 'beta', 'omega']
    const copied = [...original, 'alpha-copy', 'beta-copy']
    const select = async (first, second) => {
      await node(first).click()
      await node(second).click({ modifiers: ['Shift'] })
      await node(second).focus()
    }
    const status = text => page.waitForFunction(text => document.getElementById('status')?.textContent.includes(text), text)
    assert.deepEqual(await ids(), original)

    // Invalid selections must not edit the graph.
    await select('start', 'alpha')
    await page.keyboard.press('Control+d')
    await status('supports only Set fields')
    assert.deepEqual(await ids(), original)
    await select('entry', 'beta')
    await page.keyboard.press('Control+d')
    await status('one connected linear chain')
    assert.deepEqual(await ids(), original)

    const browserClipboard = () => page.evaluate(() => localStorage.getItem('reddington.node-clipboard'))
    const oldClipboard = await browserClipboard()
    // Keep one group in the clipboard, then duplicate a different chain.
    await select('alpha', 'beta')
    await page.keyboard.press('Control+c')
    await status('Copied 2 linear nodes without pins')
    await select('beta', 'omega')
    await page.keyboard.press('Control+d')
    await status('Duplicated 2 nodes on a new branch')
    assert.deepEqual(await ids(), [...original, 'beta-copy', 'omega-copy'])
    assert.equal(await browserClipboard(), oldClipboard)
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="omega-copy"]'))
    assert.deepEqual(await ids(), original)

    // The group clipboard still contains alpha and beta, not beta and omega.
    await node('entry').click()
    await node('entry').focus()
    await page.keyboard.press('Control+v')
    await status('Pasted 2 nodes on a new branch')
    assert.deepEqual(await ids(), copied)
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="alpha-copy"]'))
    assert.deepEqual(await ids(), original)

    // Duplicate a chain directly from its original predecessor. IDs remain
    // unique if duplicated again, and one Undo removes only the latest group.
    await select('alpha', 'beta')
    await page.keyboard.press('Control+d')
    await status('Duplicated 2 nodes on a new branch')
    assert.deepEqual(await ids(), copied)
    await select('alpha', 'beta')
    await page.keyboard.press('Control+d')
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="beta-copy-2"]'))
    assert.deepEqual(await ids(), [...copied, 'alpha-copy-2', 'beta-copy-2'])
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="beta-copy-2"]'))
    assert.deepEqual(await ids(), copied)

    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    const doc = response.request().postDataJSON().workflow
    assert.deepEqual(doc.nodes.map(n => n.id), copied)
    assert.deepEqual(doc.edges.map(e => [e.from, e.to, e.from_port, e.to_port]), [
      ['start', 'entry', 'main', 'main'],
      ['entry', 'alpha', 'main', 'main'],
      ['alpha', 'beta', 'main', 'main'],
      ['beta', 'omega', 'main', 'main'],
      ['entry', 'alpha-copy', 'main', 'main'],
      ['alpha-copy', 'beta-copy', 'main', 'main'],
    ])
    const source = doc.nodes.find(n => n.id === 'alpha')
    const clone = doc.nodes.find(n => n.id === 'alpha-copy')
    assert.equal(source.pin_enabled, true)
    assert.deepEqual(source.pinned_output, { a: 99 })
    assert.equal(clone.kind, 'set')
    assert.deepEqual(clone.fields, { a: 1 })
    assert.ok(!clone.pin_enabled && !clone.pinned_output)
    assert.equal(doc.nodes.find(n => n.id === 'beta-copy').wait_ms, 1)
    const first = doc.nodes.find(n => n.id === 'alpha-copy').position
    const last = doc.nodes.find(n => n.id === 'beta-copy').position
    assert.equal(last.x - first.x, 200)
    assert.equal(last.y - first.y, 0)
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
