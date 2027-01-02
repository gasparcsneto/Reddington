const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const base = process.env.REDDINGTON_PHASE206_BASE

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('#header-overflow-toggle').click()
    await page.getByLabel('Track paired workflow items').check()
    await page.locator('#header-overflow-toggle').click()
    await page.locator('.graph-node[data-node="join"]').dblclick()
    await page.getByLabel('Item merge').selectOption('position')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(r => new URL(r.url()).pathname === '/api/workflows' && r.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const workflow = (await (await saved).json()).workflow
    assert.equal(workflow.item_mode, true)
    assert.equal(workflow.nodes.find(node => node.id === 'join').item_merge_by_index, true)

    const response = await page.request.post(`${base}/api/runs`, {
      data: { workflow_id: 'item-lineage', input: { items: [{ n: 7 }, { n: 9 }] } },
    })
    assert.equal(response.status(), 202)
    const { run_id: run } = await response.json()
    await page.waitForFunction(async id => (await (await fetch(`/api/runs/${id}`)).json()).state === 'succeeded', run)
    await page.keyboard.press('Control+k')
    await page.locator('#command-palette input').fill('Open Triggers')
    await page.getByText('Open Triggers & Run History', { exact: true }).click()
    await page.locator(`#triggers-history-panel [data-run-id="${run}"]`).getByRole('button', { name: 'Inspect timeline' }).click()
    const snapshot = page.locator('#replay-snapshot')
    const heading = snapshot.locator('strong').first()
    for (let attempt = 0; attempt < 4 && !(await heading.innerText()).startsWith('join · '); attempt++) {
      await page.locator('#replay-next').click()
    }
    assert.match(await heading.innerText(), /^join · join/)
    await snapshot.getByText('Item lineage · 2', { exact: true }).click()
    await snapshot.getByRole('button', { name: 'right · main[0]', exact: true }).click()
    assert.match(await heading.innerText(), /^right · set/)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
