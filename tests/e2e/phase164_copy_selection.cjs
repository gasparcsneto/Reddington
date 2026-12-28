const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_COPY_SELECTION_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Copy linear selection')?.click()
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

    // A root is not a static node, and disconnected ordinary nodes are not a chain.
    await select('start', 'alpha')
    await page.keyboard.press('Control+c')
    await status('supports only Set fields')
    assert.deepEqual(await ids(), original)
    await select('entry', 'beta')
    await page.keyboard.press('Control+c')
    await status('one connected linear chain')
    assert.deepEqual(await ids(), original)

    // Copy a Set/Wait pair, then paste onto entry, leaving the existing branch intact.
    await select('alpha', 'beta')
    await page.keyboard.press('Control+c')
    await status('Copied 2 linear nodes without pins')
    const paste = async () => {
      await node('entry').click()
      await node('entry').focus()
      await page.keyboard.press('Control+v')
      await page.waitForFunction(() => document.querySelector('#nodes [data-node="beta-copy"]'))
      assert.deepEqual(await ids(), copied)
    }
    await paste()
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="beta-copy"]'))
    assert.deepEqual(await ids(), original)
    await paste()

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
