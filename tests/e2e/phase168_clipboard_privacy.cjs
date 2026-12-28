const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_CLIPBOARD_PRIVACY_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Clipboard privacy')?.click()
    })
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="omega"]'))
    await page.evaluate(() => document.getElementById('fit-view').click())
    const node = id => page.locator('#nodes .graph-node[data-node="' + id + '"]')
    const ids = () => page.locator('#nodes .graph-node').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const original = ['start', 'entry', 'alpha', 'beta', 'omega']
    const copied = [...original, 'alpha-copy', 'step-6']
    const status = text => page.waitForFunction(text => document.getElementById('status')?.textContent.includes(text), text)
    const readClipboard = () => page.evaluate(() => JSON.parse(localStorage.getItem('reddington.node-clipboard') ?? 'null'))
    const writeClipboard = value => page.evaluate(value => localStorage.setItem('reddington.node-clipboard', JSON.stringify(value)), value)
    const fixture = 'sk-' + 'a7B2'.repeat(6)
    const choose = async id => {
      await node(id).click()
      await node(id).focus()
    }
    assert.deepEqual(await ids(), original)

    // New single-node copies contain configuration, not the observed pin.
    await choose('alpha')
    await page.keyboard.press('Control+c')
    await status('Copied alpha')
    const clean = await readClipboard()
    assert.equal(clean.node.kind, 'set')
    assert.deepEqual(clean.node.fields, { a: 1 })
    assert.ok(!Object.hasOwn(clean.node, 'pinned_output') && !Object.hasOwn(clean.node, 'pin_enabled'))
    await page.keyboard.press('Control+d')
    await status('Duplicated alpha as alpha-copy')
    assert.deepEqual(await ids(), [...original, 'alpha-copy'])
    assert.deepEqual(await readClipboard(), clean)
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="alpha-copy"]'))
    await choose('alpha')
    await page.keyboard.press('Control+d')
    await status('Duplicated alpha as alpha-copy')

    // An old browser entry containing observed data is scrubbed when read.
    await writeClipboard({ ...clean, node: { ...clean.node, pin_enabled: true, pinned_output: { observed: fixture } } })
    await choose('entry')
    await page.keyboard.press('Control+v')
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="step-6"]'))
    assert.deepEqual(await ids(), copied)
    assert.deepEqual(await readClipboard(), clean)

    // A credential-shaped configuration key is refused and the old entry is
    // discarded before a node is added; the error must not echo the fixture.
    await writeClipboard({ ...clean, node: { ...clean.node, fields: { nested: { [fixture]: 'value' } } } })
    await choose('entry')
    await page.keyboard.press('Control+v')
    await status('credential-shaped provider key')
    assert.deepEqual(await ids(), copied)
    assert.equal(await readClipboard(), null)
    assert.ok(!(await page.locator('#status').innerText()).includes(fixture.slice(3)))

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
      ['entry', 'step-6', 'main', 'main'],
    ])
    const source = doc.nodes.find(n => n.id === 'alpha')
    assert.equal(source.pin_enabled, true)
    assert.deepEqual(source.pinned_output, { a: 99 })
    for (const id of ['alpha-copy', 'step-6']) {
      const clone = doc.nodes.find(n => n.id === id)
      assert.equal(clone.kind, 'set')
      assert.deepEqual(clone.fields, { a: 1 })
      assert.ok(!clone.pin_enabled && !clone.pinned_output)
    }
    assert.ok(!JSON.stringify(doc).includes(fixture.slice(3)))
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
