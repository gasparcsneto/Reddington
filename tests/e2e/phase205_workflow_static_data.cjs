const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_PHASE205_BASE, { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="first"]').dblclick()
    const control = page.getByLabel('Persist static data for live schedule and webhook runs')
    await control.check()
    const snippet = page.waitForResponse(r => new URL(r.url()).pathname === '/api/nodes/code/test')
    await page.getByRole('button', { name: 'Test Snippet' }).click()
    assert.deepEqual((await (await snippet).json()).result, { shared: 1, local: 1 })
    await page.locator('#node-editor-back').click()
    const revision = page.waitForResponse(r => new URL(r.url()).pathname === '/api/workflows' && r.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const saved = await (await revision).json()
    assert.equal(saved.workflow.nodes.find(node => node.id === 'first').code.static_data, true)
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
