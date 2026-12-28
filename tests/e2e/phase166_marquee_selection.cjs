const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_MARQUEE_SELECTION_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Marquee linear selection')?.click()
    })
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="omega"]'))
    await page.evaluate(() => document.getElementById('fit-view').click())
    const node = id => page.locator('#nodes .graph-node[data-node="' + id + '"]')
    const ids = () => page.locator('#nodes .graph-node').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const original = ['start', 'entry', 'alpha', 'beta', 'omega']
    const copied = [...original, 'alpha-copy', 'beta-copy']
    const selected = () => page.locator('#nodes .graph-node[aria-pressed="true"]').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const positions = () => page.locator('#nodes .graph-node').evaluateAll(nodes =>
      Object.fromEntries(nodes.map(n => [n.dataset.node, [n.style.left, n.style.top]])))
    const status = text => page.waitForFunction(text => document.getElementById('status')?.textContent.includes(text), text)
    const viewport = page.locator('.canvas-viewport')
    const overlay = page.locator('.canvas-marquee')
    const before = await positions()
    assert.deepEqual(await ids(), original)

    // Compute actual rendered bounds after fit or zoom. Both drag endpoints
    // are on empty canvas, not on a node, port or the controls.
    const boxFor = async (first, last) => {
      const a = await node(first).boundingBox(), b = await node(last).boundingBox()
      const v = await viewport.boundingBox()
      assert.ok(a && b && v)
      const from = { x: Math.min(a.x + a.width / 2, b.x + b.width / 2) - 10,
        y: Math.min(a.y, b.y) - 10 }
      const to = { x: Math.max(a.x + a.width / 2, b.x + b.width / 2) + 10,
        y: Math.max(a.y + a.height, b.y + b.height) + 10 }
      for (const point of [from, to]) {
        assert.ok(point.x > v.x && point.x < v.x + v.width && point.y > v.y && point.y < v.y + v.height)
        assert.ok(await page.evaluate(({ x, y }) => {
          const el = document.elementFromPoint(x, y)
          return el?.matches('.canvas-viewport, #canvas, #wires, #nodes')
        }, point), 'drag endpoint is not blank canvas')
      }
      return [from, to]
    }
    const marqueeDrag = async (from, to, cancel = false) => {
      await page.keyboard.down('Shift')
      await page.mouse.move(from.x, from.y)
      await page.mouse.down()
      await page.mouse.move(to.x, to.y, { steps: 8 })
      assert.equal(await overlay.count(), 1)
      if (cancel) await page.keyboard.press('Escape')
      await page.mouse.up()
      await page.keyboard.up('Shift')
      assert.equal(await overlay.count(), 0)
    }

    // A different primary is replaced by the first selected node.
    await node('omega').click()
    let [from, to] = await boxFor('alpha', 'beta')
    await marqueeDrag(from, to)
    assert.deepEqual(await selected(), ['alpha', 'beta'])
    assert.equal(await node('alpha').getAttribute('data-primary-selected'), 'true')
    assert.deepEqual(await positions(), before)

    // Escape and a below-threshold rectangle preserve the old selection.
    const [otherFrom, otherTo] = await boxFor('start', 'entry')
    await marqueeDrag(otherFrom, otherTo, true)
    assert.deepEqual(await selected(), ['alpha', 'beta'])
    await marqueeDrag(from, { x: from.x + 2, y: from.y + 2 })
    assert.deepEqual(await selected(), ['alpha', 'beta'])

    // Without Shift a blank drag still pans the view, not the graph.
    const canvasTransform = () => page.locator('#canvas').evaluate(el => el.style.transform)
    const transformBefore = await canvasTransform()
    await page.mouse.move(from.x, from.y)
    await page.mouse.down()
    await page.mouse.move(from.x + 22, from.y + 18, { steps: 5 })
    await page.mouse.up()
    assert.notEqual(await canvasTransform(), transformBefore)
    assert.deepEqual(await positions(), before)
    await page.evaluate(() => document.getElementById('fit-view').click())
    await page.evaluate(() => document.getElementById('zoom-in').click())
    ;[from, to] = await boxFor('alpha', 'beta')
    await marqueeDrag(to, from)
    assert.deepEqual(await selected(), ['alpha', 'beta'])
    assert.deepEqual(await positions(), before)

    // Existing group actions can use the rectangle selection directly.
    await page.keyboard.press('Control+d')
    await status('Duplicated 2 nodes on a new branch')
    assert.deepEqual(await ids(), copied)

    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    const doc = response.request().postDataJSON().workflow
    assert.deepEqual(doc.nodes.map(n => n.id), copied)
    assert.ok(!Object.hasOwn(doc, 'selection'))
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
