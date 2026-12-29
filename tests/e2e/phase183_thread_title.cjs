const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_TITLE)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    let asked = 0
    page.on('request', request => { if (request.url().endsWith('/title/suggest')) asked += 1 })
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const row = page.locator(`.cloudroom-thread[data-session="${config.thread}"]`)
    await row.waitFor()
    // Beside Rename, on the thread's line; opening the chat asks for nothing.
    const labels = await row.locator('.cloudroom-thread-actions button').allTextContents()
    assert.deepEqual(labels, ['Rename', 'Suggest name', 'Pin', 'Persona', 'Delete'])
    assert.equal(asked, 0)
    // Not offered where the thread's model is not a local one.
    const cloud = page.locator(`.cloudroom-thread[data-session="${config.cloud}"] .cloudroom-thread-actions button`)
    assert.deepEqual(await cloud.allTextContents(), ['Rename', 'Pin', 'Persona', 'Delete'])
    await row.getByRole('button', { name: 'Suggest name' }).click()
    await page.waitForFunction(([id, title]) =>
      document.querySelector(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-title`)?.textContent === title,
    [config.thread, config.title])
    assert.equal(asked, 1)
    // A thread nothing was said in keeps its name, and the page says why.
    const empty = page.locator(`.cloudroom-thread[data-session="${config.empty}"]`)
    await empty.getByRole('button', { name: 'Suggest name' }).click()
    await page.waitForFunction(() => document.getElementById('status').textContent.includes('no message to take a title from'))
    const button = empty.getByRole('button', { name: 'Suggest name' })
    assert.equal(await button.isEnabled(), true)
    assert.equal(await empty.locator('.cloudroom-thread-title').textContent(), 'Untitled thread')
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
