const assert = require('node:assert/strict')
const { chromium } = require('playwright')
const { keepInterception, watchStatuses, waitForStatus } = require('./delayed-chat.cjs')

const config = JSON.parse(process.env.REDDINGTON_EDIT)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    const asked = []
    let answer = false
    page.on('dialog', dialog => { asked.push(dialog.message()); return answer ? dialog.accept() : dialog.dismiss() })
    await keepInterception(page)
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await watchStatuses(page)
    await page.click('[data-studio-view="chat"]')
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const shows = texts => page.waitForFunction(expected =>
      JSON.stringify([...document.querySelectorAll('#cloudroom-messages .cloudroom-message > p')].map(item => item.textContent)) === expected,
    JSON.stringify(texts))
    const all = ['First p189', 'One.', 'Second p189', 'Two.', 'Third p189', 'Three.']
    await shows(all)
    // On the earlier messages of the person; the last one keeps its own two buttons.
    const labels = await page.locator('#cloudroom-messages .cloudroom-message').evaluateAll(items =>
      items.map(item => [...item.querySelectorAll('.cloudroom-fork')].map(button => button.textContent).join()))
    assert.deepEqual(labels, ['Fork from here,Edit', 'Fork from here', 'Fork from here,Edit', 'Fork from here',
      'Fork from here,Undo,Ask again', 'Fork from here'])
    const edit = page.locator(`[data-message="${config.second}"]`).getByRole('button', { name: 'Edit', exact: true })

    // With something in the box, nothing is asked and nothing goes.
    await page.fill('#cloudroom-prompt', 'Half a thought')
    await edit.click()
    await waitForStatus(page, 'Send or clear')
    assert.deepEqual(asked, [])
    await page.fill('#cloudroom-prompt', '')
    // Refused by the person: all is as it was, and the button can be pressed again.
    await edit.click()
    await page.waitForTimeout(200)
    assert.equal(asked.length, 1)
    assert.match(asked[0], /The 3 messages after it are deleted/)
    assert.equal(await edit.isEnabled(), true)
    await shows(all)
    assert.equal(await page.inputValue('#cloudroom-prompt'), '')
    answer = true
    await edit.click()
    await shows(['First p189', 'One.'])
    assert.equal(await page.inputValue('#cloudroom-prompt'), 'Second p189')
    await page.fill('#cloudroom-prompt', 'Second p189, changed')
    await page.click('#cloudroom-send')
    await shows(['First p189', 'One.', 'Second p189, changed', 'Another answer.'])

    // Another thread is opened before the server's answer: the text stays with its own.
    let arrived
    let release
    const answered = new Promise(resolve => { arrived = resolve })
    const released = new Promise(resolve => { release = resolve })
    await page.route(url => url.pathname.endsWith('/undo'), async route => {
      const response = await route.fetch()
      arrived()
      await released
      await route.fulfill({ response })
    }, { times: 1 })
    await page.locator('#cloudroom-messages').getByRole('button', { name: 'Edit', exact: true }).click()
    await answered
    const open = id => page.locator(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-title`).click()
    await open(config.other)
    await shows(['Other p189', 'Yes.'])
    release()
    await waitForStatus(page, 'kept in its thread')
    assert.equal(await page.inputValue('#cloudroom-prompt'), '')
    await open(config.thread)
    await shows([])
    assert.equal(await page.locator('.cloudroom-kept > p').textContent(), 'First p189')
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
