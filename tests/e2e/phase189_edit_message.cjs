const assert = require('node:assert/strict')
const { chromium } = require('playwright')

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
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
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
    await page.waitForFunction(() => document.getElementById('status').textContent.includes('Send or clear'))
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
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
