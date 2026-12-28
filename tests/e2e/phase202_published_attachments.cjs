const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch({ headless: true })
  try {
    const page = await browser.newPage()
    const base = process.env.P202_BASE
    const posts = []
    page.on('request', request => {
      if (request.method() === 'POST') posts.push(new URL(request.url()).pathname)
    })
    await page.goto(base + '/app/p202-open')
    await page.locator('#runner-chat').waitFor()
    assert(await page.locator('#runner-attach').isDisabled())
    await page.goto(base + '/app/p202-chat')
    await page.locator('#runner-chat').waitFor()
    assert(!(await page.locator('#runner-attach').isDisabled()))
    const picker = page.locator('#runner-file-input')
    const file = { name: 'browser.txt', mimeType: 'text/plain', buffer: Buffer.from('browser attachment') }
    await picker.setInputFiles(file)
    await page.locator('.file-chip').waitFor()
    assert.equal(posts.length, 0, 'selecting a file does not upload it')
    await page.locator('.file-chip button').click()
    assert.equal(await page.locator('.file-chip').count(), 0)
    await picker.setInputFiles(file)
    await page.locator('.file-chip').waitFor()
    await page.locator('#runner-token').fill(process.env.P202_APP_TOKEN)
    await page.locator('#runner-prompt').fill('Read this')
    await page.locator('#runner-chat-form button[type=submit]').click()
    await page.waitForFunction(() => document.getElementById('runner-status').textContent.includes('succeeded'))
    assert.equal(await page.locator('.file-chip').count(), 0)
    assert.deepEqual(posts, ['/api/run/p202-chat/with-files'])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
