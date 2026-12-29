const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_PHASE192)

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })

    const drawer = page.locator('#triggers-history-panel')
    const edit = page.getByRole('dialog', { name: /annotation/ })
    const row = run => drawer.locator(`[data-run-id="${run}"]`)
    const annotate = async (source, id) => {
      await source.locator('.run-annotation-action').click()
      await edit.getByRole('heading', { name: `Run #${id} annotation` }).waitFor()
      const save = edit.getByRole('button', { name: 'Save annotation' })
      await page.waitForFunction(() => !document.querySelector('#run-annotation-dialog fieldset').disabled)
      return save
    }
    const get = async run => (await page.request.get(`${config.base}/api/runs/${run}/annotation`)).json()
    const closed = () => edit.waitFor({ state: 'hidden' })
    const openHistory = async () => {
      await page.keyboard.press('Control+k')
      await page.locator('#command-palette input').fill('Open Triggers')
      await page.getByText('Open Triggers & Run History', { exact: true }).click()
      await drawer.waitFor()
    }

    await openHistory()
    const saveHistory = await annotate(row(config.first), config.first)
    await edit.getByLabel('Rating').selectOption('up')
    await edit.getByLabel('Tags').fill('all, Checked')
    await edit.getByLabel('Note').fill('From history')
    await saveHistory.click()
    await closed()
    assert.deepEqual(await get(config.first), { vote: 'up', tags: ['all', 'Checked'], note: 'From history' })

    await drawer.getByLabel('Tag', { exact: true }).fill('all')
    await drawer.getByLabel('Tag', { exact: true }).press('Tab')
    await row(config.second).waitFor({ state: 'hidden' })
    await row(config.first).waitFor()
    await drawer.getByLabel('Rating').selectOption('down')
    await row(config.first).waitFor({ state: 'hidden' })
    await drawer.getByRole('button', { name: 'Clear', exact: true }).click()
    await row(config.first).waitFor()
    await row(config.second).waitFor()
    await drawer.getByRole('button', { name: 'Close', exact: true }).click()

    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const reply = page.locator(`#cloudroom-messages [data-message="${config.assistant}"]`)
    const saveChat = await annotate(reply, config.second)
    await edit.getByLabel('Rating').selectOption('down')
    await edit.getByLabel('Note').fill('From chat')
    await saveChat.click()
    await closed()
    assert.deepEqual(await get(config.second), { vote: 'down', tags: [], note: 'From chat' })
    assert.equal((await get(config.first)).note, 'From history')

    await openHistory()
    const editFromHistory = await annotate(row(config.second), config.second)
    assert.equal(await edit.getByLabel('Note').inputValue(), 'From chat')
    await edit.getByLabel('Note').fill('')
    await editFromHistory.click()
    await closed()
    assert.deepEqual(await get(config.second), { vote: 'down', tags: [], note: '' })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
