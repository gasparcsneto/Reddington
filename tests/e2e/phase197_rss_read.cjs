const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(process.env.REDDINGTON_PHASE197_BASE + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="reader"]').dblclick()
    await page.locator('#node-editor-modal[data-open="true"]').waitFor()
    assert.equal(await page.locator('#web-extract-mode').inputValue(), 'feed')
    assert.equal(await page.locator('#web-extract-selector').isDisabled(), true)
    await page.getByRole('button', { name: 'Test Extract', exact: true }).click()
    await page.locator('#web-extract-preview-card').getByText('2 feed entries').waitFor()
    assert.match(await page.locator('#web-extract-test-result').textContent(), /feed_entries/)

    await page.locator('#node-editor-back').click()
    await page.locator('#node-editor-modal[data-open="true"]').waitFor({ state: 'hidden' })
    await page.click('[data-studio-view="chat"]')
    await page.fill('#cloudroom-prompt', 'Read the open workflow feed.')
    await page.click('#cloudroom-send')
    const assistant = page.locator('#cloudroom-messages .cloudroom-message-assistant').last()
    await assistant.getByText(/Release evidence/).waitFor()
    await assistant.getByRole('button', { name: 'Annotate run' }).waitFor()
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
