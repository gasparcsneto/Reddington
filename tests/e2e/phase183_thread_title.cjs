const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_TITLE)

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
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

    await row.locator('.cloudroom-thread-title').click()
    const purpose = page.locator('#cloudroom-thread-purpose')
    await purpose.waitFor()
    assert.equal(await purpose.textContent(), 'How do I prune an apple tree?')
    const setPurpose = async text => {
      await page.locator('#header-overflow-toggle').click()
      page.once('dialog', dialog => dialog.accept(text))
      const patched = page.waitForResponse(response =>
        new URL(response.url()).pathname === `/api/chat/sessions/${config.thread}`
          && response.request().method() === 'PATCH')
      await page.getByRole('button', { name: 'Edit thread purpose' }).click()
      assert.equal((await patched).status(), 200)
    }
    const literal = 'Prune <apple trees> in winter.'
    await setPurpose(literal)
    await page.waitForFunction(text => document.querySelector('#cloudroom-thread-purpose')?.textContent === text, literal)
    assert.equal(await purpose.locator('apple').count(), 0)
    await page.reload({ waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    await row.locator('.cloudroom-thread-title').click()
    await page.waitForFunction(text => document.querySelector('#cloudroom-thread-purpose')?.textContent === text, literal)
    await setPurpose('')
    await purpose.waitFor({ state: 'hidden' })
    assert.equal(asked, 1)

    await page.locator('#header-overflow-toggle').click()
    const downloading = page.waitForEvent('download')
    await page.getByRole('button', { name: 'Export thread JSONL' }).click()
    const download = await downloading
    assert.equal(download.suggestedFilename(), `thread-${config.thread}.jsonl`)
    const chunks = []
    for await (const chunk of await download.createReadStream()) chunks.push(chunk)
    const lines = Buffer.concat(chunks).toString('utf8').trimEnd().split('\n')
    assert.equal(lines.length, 1)
    const record = JSON.parse(lines[0])
    assert.equal(record.id, config.thread)
    assert.equal(record.title, config.title)
    assert.equal(record.messages[0].content, 'How do I prune an apple tree?')

    // A thread nothing was said in keeps its name, and the page says why.
    const empty = page.locator(`.cloudroom-thread[data-session="${config.empty}"]`)
    await empty.getByRole('button', { name: 'Suggest name' }).click()
    await page.waitForFunction(() => document.getElementById('status').textContent.includes('no message to take a title from'))
    const button = empty.getByRole('button', { name: 'Suggest name' })
    assert.equal(await button.isEnabled(), true)
    assert.equal(await empty.locator('.cloudroom-thread-title').textContent(), 'Untitled thread')

    await page.locator(`.cloudroom-thread[data-session="${config.shared}"] .cloudroom-thread-title`).click()
    await page.locator('#header-overflow-toggle').click()
    await page.getByRole('button', { name: 'Share thread for search' }).click()
    const sharing = page.getByRole('dialog', { name: /Shared search/ })
    await sharing.getByLabel('Workflow and revision').selectOption(config.reader)
    await sharing.getByRole('button', { name: 'Allow search' }).click()
    const revoke = sharing.getByRole('button', { name: `Revoke search for ${config.reader} · revision 1` })
    await revoke.waitFor()
    await revoke.click()
    await sharing.getByText('No workflow revisions have access.').waitFor()
    assert.equal(await revoke.count(), 0)
    await sharing.getByRole('button', { name: 'Close' }).click()
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
