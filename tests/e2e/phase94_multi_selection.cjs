const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    page.on('dialog', dialog => dialog.accept())
    await page.goto(process.env.REDDINGTON_SELECTION_BASE + '/', { waitUntil: 'networkidle' })
    const pick = name => page.evaluate(wanted => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === wanted)?.click()
    }, name)
    await pick('Review flow')
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="alpha"]'))
    await page.evaluate(() => document.getElementById('fit-view').click())
    const node = id => page.locator('#nodes .graph-node[data-node="' + id + '"]')
    const selection = () => page.locator('#nodes .graph-node[aria-pressed="true"]').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const positions = () => page.locator('#nodes .graph-node').evaluateAll(nodes =>
      Object.fromEntries(nodes.map(n => [n.dataset.node, [parseInt(n.style.left), parseInt(n.style.top)]])))
    const before = await positions()
    await node('alpha').click()
    await node('beta').click({ modifiers: ['Shift'] })
    assert.deepEqual(await selection(), ['alpha', 'beta'])
    assert.equal(await node('beta').getAttribute('data-primary-selected'), 'true')

    const box = await node('alpha').boundingBox()
    assert.ok(box)
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
    await page.mouse.down()
    await page.mouse.move(box.x + box.width / 2 + 46, box.y + box.height / 2 + 35, { steps: 8 })
    await page.mouse.up()
    const after = await positions()
    assert.deepEqual(await selection(), ['alpha', 'beta'])
    assert.deepEqual(after.start, before.start)
    assert.notDeepEqual(after.alpha, before.alpha)
    const delta = (a, b) => a.map((v, i) => v - b[i])
    assert.deepEqual(delta(after.alpha, before.alpha), delta(after.beta, before.beta))

    await page.keyboard.press('Control+z')
    assert.deepEqual(await positions(), before)
    await page.keyboard.press('Control+Shift+z')
    assert.deepEqual(await positions(), after)
    assert.deepEqual(await selection(), ['alpha', 'beta'])
    await page.keyboard.press('Escape')
    assert.equal((await selection()).length, 1)
    await node('alpha').click()
    await node('beta').click({ modifiers: ['Control'] })
    assert.deepEqual(await selection(), ['alpha', 'beta'])
    await node('alpha').click({ modifiers: ['Shift'] })
    assert.deepEqual(await selection(), ['beta'])
    await node('beta').focus()
    await page.keyboard.press('Control+a')
    assert.deepEqual(await selection(), ['start', 'alpha', 'beta'])
    await page.keyboard.press('Escape')
    assert.deepEqual(await selection(), ['beta'])

    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    const savedDoc = response.request().postDataJSON().workflow
    assert.deepEqual(Object.fromEntries(savedDoc.nodes.map(n => [n.id, [n.position.x, n.position.y]])), after)
    assert.deepEqual(savedDoc.edges.map(e => [e.from, e.to]), [['start', 'alpha'], ['alpha', 'beta']])
    assert.ok(!Object.hasOwn(savedDoc, 'selection'))
    await page.waitForLoadState('networkidle')
    await pick('Review memory')
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="remember"]'))
    assert.deepEqual(await selection(), ['start'])
    console.log('Phase 94: selection, group drag, shared delta, undo/redo, save and reset passed')
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
