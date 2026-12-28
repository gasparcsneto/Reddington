const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(process.env.REDDINGTON_CATALOG_KEY_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Catalog key privacy')?.click()
    })
    const node = page.locator('#nodes .graph-node[data-node="compose"]')
    await node.waitFor()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await node.dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    const host = page.locator('#node-editor-input-fields')
    const token = '{{$node.produce.customer}}'
    await host.locator('[data-input-token]').filter({ hasText: token }).waitFor()
    const hidden = [process.env.REDDINGTON_CATALOG_KEY, 'top-private', 'nested-private', 'array-private']
    const check = async () => {
      const content = await host.evaluate(element => element.outerHTML)
      for (const word of hidden) assert.ok(!content.includes(word), 'catalog disclosed fixture')
    }
    await check()
    await page.locator('[data-input-tab="table"]').click()
    const table = host.locator('table.input-catalog-table')
    await table.waitFor()
    assert.match(await table.locator('tr').filter({ hasText: token }).innerText(), /Alice/)
    await check()
    await page.locator('[data-input-tab="json"]').click()
    const pre = host.locator('pre.input-catalog-json')
    await pre.waitFor()
    assert.ok(JSON.parse(await pre.textContent()).some(item => item.reference === token && item.preview === 'Alice'))
    await check()
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
