const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_UNDO)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const open = async id => {
      await page.locator(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-title`).click()
    }
    const messages = page.locator('#cloudroom-messages .cloudroom-message[data-message] > p')
    const shows = texts => page.waitForFunction(expected =>
      JSON.stringify([...document.querySelectorAll('#cloudroom-messages .cloudroom-message[data-message] > p')].map(item => item.textContent)) === expected,
    JSON.stringify(texts))
    const button = name => page.locator('#cloudroom-messages').getByRole('button', { name, exact: true })

    // A harness remembers what it was told: nothing to press there.
    await open(config.harness)
    await shows(['Told p186', 'Yes.'])
    assert.equal(await button('Undo').count() + await button('Ask again').count(), 0)

    // Once in the thread, on the last message of the person.
    await open(config.thread)
    await shows(['First p186', 'One.', 'Second p186', 'Two.'])
    for (const name of ['Undo', 'Ask again']) {
      assert.equal(await button(name).count(), 1)
      assert.equal(await button(name).locator('xpath=ancestor::article/p').textContent(), 'Second p186')
    }
    const streamUrl = url => url.pathname === `/api/chat/sessions/${config.thread}/messages/stream`
    let releaseStream
    const gate = new Promise(resolve => { releaseStream = resolve })
    await page.route(streamUrl, async route => {
      await gate
      await route.continue()
    }, { times: 1 })
    const streamRequested = page.waitForRequest(request => streamUrl(new URL(request.url())))
    try {
      await button('Ask again').click()
      await streamRequested
      await shows(['First p186', 'One.'])
      for (const label of ['Undo', 'Edit', 'Ask again']) {
        assert.equal(await button(label).count(), 0, `${label} is unavailable during a reply`)
      }
    } finally {
      releaseStream()
    }
    await shows(['First p186', 'One.', 'Second p186', 'Another answer.'])
    const lastUser = button('Undo').locator('xpath=ancestor::article')
    assert.equal(await lastUser.locator('p').first().textContent(), 'Second p186')
    const lastMessageId = await lastUser.getAttribute('data-message')

    // What is being written is not written over.
    await page.fill('#cloudroom-prompt', 'Half a thought')
    await button('Undo').click()
    await page.waitForFunction(() => document.getElementById('status').textContent.includes('Send or clear'))
    assert.equal(await page.inputValue('#cloudroom-prompt'), 'Half a thought')
    assert.equal(await messages.count(), 4)
    await page.fill('#cloudroom-prompt', '')
    const takenBack = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === `/api/chat/sessions/${config.thread}/undo`)
    await button('Undo').click()
    const receipt = await takenBack
    assert.equal(receipt.request().postDataJSON().message_id, lastMessageId)
    assert.equal(receipt.status(), 200)
    await shows(['First p186', 'One.'])
    assert.equal(await page.inputValue('#cloudroom-prompt'), 'Second p186')
    await page.fill('#cloudroom-prompt', 'Second p186, changed')
    await page.click('#cloudroom-send')
    await shows(['First p186', 'One.', 'Second p186, changed', 'Another answer.'])

    // A fork is opened as it is made.
    await page.locator('#cloudroom-messages article').nth(1).getByRole('button', { name: 'Fork from here' }).click()
    await shows(['First p186', 'One.'])
    assert.match(await page.locator('.cloudroom-thread[data-active="true"] .cloudroom-thread-title, #cloudroom-thread-title').first().textContent(), /\(fork\)/)
    if (config.shot) await page.screenshot({ path: config.shot })
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
