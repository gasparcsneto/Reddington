const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_DELETE_SELECTION_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Delete linear selection')?.click()
    })
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="omega"]'))
    await page.evaluate(() => document.getElementById('fit-view').click())
    const node = id => page.locator('#nodes .graph-node[data-node="' + id + '"]')
    const ids = () => page.locator('#nodes .graph-node').evaluateAll(nodes => nodes.map(n => n.dataset.node))
    const original = ['start', 'alpha', 'beta', 'omega']
    assert.deepEqual(await ids(), original)

    // A group containing the root is not deleted.
    await node('start').click()
    await node('alpha').click({ modifiers: ['Shift'] })
    await node('alpha').focus()
    await page.keyboard.press('Delete')
    assert.deepEqual(await ids(), original)
    await page.keyboard.press('Escape')

    let shouldAccept = false
    let confirmations = 0
    page.on('dialog', async dialog => {
      confirmations++
      if (dialog.type() !== 'confirm') throw new Error('Unexpected dialog')
      if (shouldAccept) await dialog.accept()
      else await dialog.dismiss()
    })
    const selectChain = async () => {
      await node('alpha').click()
      await node('beta').click({ modifiers: ['Shift'] })
      await node('beta').focus()
    }
    await selectChain()
    await page.keyboard.press('Delete')
    assert.deepEqual(await ids(), original)
    shouldAccept = true
    await page.keyboard.press('Delete')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="alpha"]'))
    assert.deepEqual(await ids(), ['start', 'omega'])
    await page.keyboard.press('Control+z')
    await page.waitForFunction(() => document.querySelector('#nodes [data-node="alpha"]'))
    assert.deepEqual(await ids(), original)
    await selectChain()
    await page.keyboard.press('Delete')
    await page.waitForFunction(() => !document.querySelector('#nodes [data-node="beta"]'))
    assert.equal(confirmations, 3)
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    const doc = response.request().postDataJSON().workflow
    assert.deepEqual(doc.nodes.map(n => n.id), ['start', 'omega'])
    assert.deepEqual(doc.edges.map(e => [e.from, e.to, e.from_port, e.to_port]), [['start', 'omega', 'main', 'main']])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
