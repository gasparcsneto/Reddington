// Undo and Ask again while answers are held back or lost, and the person goes
// elsewhere meanwhile. Every wait is for something the test itself lets go.
const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_UNDO_DELAYED)

function latch() {
  let open
  const wait = new Promise(resolve => { open = resolve })
  return { wait, open }
}

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const box = '#cloudroom-prompt'
    const get = async path => (await page.request.get(config.base + path)).json()
    const stored = async id => (await get(`/api/chat/sessions/${id}`)).messages.map(item => item.content)
    const shows = texts => page.waitForFunction(expected =>
      JSON.stringify([...document.querySelectorAll('#cloudroom-messages .cloudroom-message > p')].map(item => item.textContent)) === expected,
    JSON.stringify(texts))
    const open = async (id, texts) => {
      await page.locator(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-title`).click()
      await shows(texts)
    }
    const press = name => page.locator('#cloudroom-messages').getByRole('button', { name, exact: true }).click()
    const kept = page.locator('.cloudroom-kept > p')
    const says = text => page.waitForFunction(expected => document.getElementById('status').textContent.includes(expected), text)
    const workspace = id => page.selectOption('#workspace-switcher', id)
    // The server has answered the next request to `path`; the page is told when
    // `release` opens, or never when `lost`.
    const hold = async (path, { lost = false } = {}) => {
      const arrived = latch()
      const release = latch()
      await page.route(url => url.pathname.endsWith(path), async route => {
        if (route.request().method() !== 'POST') return route.continue()
        const response = await route.fetch()
        arrived.open()
        if (lost) return route.abort()
        await release.wait
        await route.fulfill({ response })
      }, { times: 1 })
      return { arrived: arrived.wait, release: release.open }
    }
    let sent = []
    page.on('request', request => {
      if (request.method() === 'POST' && /\/messages(\/stream)?$/.test(new URL(request.url()).pathname)) sent.push(request.url())
    })
    const other = ['Other p186', 'Yes.']
    const { undo, typed, again, moved, lostUndo, lostSend, cut, flow } = config.threads

    // Undo, and another thread opened before its answer.
    await open(undo, ['Undo p186', 'Yes.'])
    let held = await hold('/undo')
    await press('Undo')
    await held.arrived
    await open(config.other, other)
    held.release()
    await says('kept in its thread')
    assert.equal(await page.inputValue(box), '')
    assert.equal(await kept.count(), 0)
    await shows(other)
    await open(undo, [])
    assert.deepEqual(await kept.allTextContents(), ['Undo p186'])
    // Not over what is being written, and used once.
    await page.fill(box, 'Half a thought')
    await page.click('.cloudroom-kept button:has-text("Put in the message box")')
    await says('Send or clear')
    assert.equal(await page.inputValue(box), 'Half a thought')
    await page.fill(box, '')
    await page.click('.cloudroom-kept button:has-text("Put in the message box")')
    assert.equal(await page.inputValue(box), 'Undo p186')
    assert.equal(await kept.count(), 0)
    await page.fill(box, '')

    // Undo, and something else written before its answer.
    await open(typed, ['Typed p186', 'Yes.'])
    held = await hold('/undo')
    await press('Undo')
    await held.arrived
    await page.fill(box, 'Written meanwhile')
    held.release()
    await shows([])
    await kept.waitFor()
    assert.equal(await page.inputValue(box), 'Written meanwhile')
    assert.deepEqual(await kept.allTextContents(), ['Typed p186'])
    await page.click('.cloudroom-kept button:has-text("Discard")')
    assert.equal(await kept.count(), 0)
    await page.fill(box, '')

    // Ask again, and another thread opened before the first answer: sent to none.
    await open(again, ['Again p186', 'Yes.'])
    held = await hold('/undo')
    await press('Ask again')
    await held.arrived
    await open(config.other, other)
    held.release()
    await says('not sent again')
    assert.equal(await page.inputValue(box), '')
    assert.deepEqual([sent, await stored(again), await stored(config.other)], [[], [], other])
    await open(again, [])
    assert.deepEqual(await kept.allTextContents(), ['Again p186'])

    // The same with another workspace.
    await open(moved, ['Moved p186', 'Yes.'])
    held = await hold('/undo')
    await press('Ask again')
    await held.arrived
    await workspace(config.workspace)
    await shows(['Elsewhere p186', 'Yes.'])
    held.release()
    await says('not sent again')
    assert.equal(await page.inputValue(box), '')
    assert.equal(await kept.count(), 0)
    assert.deepEqual([sent, await stored(moved), await stored(config.elsewhere)], [[], [], ['Elsewhere p186', 'Yes.']])
    await workspace('default')
    await page.locator(`.cloudroom-thread[data-session="${moved}"]`).waitFor()
    await open(moved, [])
    assert.deepEqual(await kept.allTextContents(), ['Moved p186'])

    // The answer to the first request is lost: nothing is sent on a guess.
    await open(lostUndo, ['Lost undo p186', 'Yes.'])
    await hold('/undo', { lost: true })
    await press('Ask again')
    await says('not sent again')
    assert.deepEqual([sent, await stored(lostUndo)], [[], []])
    await shows([])
    const inBox = await page.inputValue(box)
    assert.equal(inBox || (await kept.allTextContents())[0], 'Lost undo p186')
    await page.fill(box, '')

    // The answer to the second is lost: it was sent, and is not sent twice.
    await open(lostSend, ['Lost send p186', 'Yes.'])
    await hold('/messages/stream', { lost: true })
    await press('Ask again')
    await says('its answer was not seen')
    assert.equal(sent.length, 1)
    assert.deepEqual(await stored(lostSend), ['Lost send p186', 'Again.'])
    assert.equal(await page.inputValue(box), '')
    assert.equal(await kept.count(), 0)

    // The second never leaves: the text is there to be sent by hand.
    sent = []
    await open(cut, ['Cut p186', 'Yes.'])
    await page.route(url => url.pathname.endsWith('/messages/stream'), route => route.abort(), { times: 1 })
    await press('Ask again')
    await says('may not have been sent')
    assert.equal(sent.length, 1)
    assert.deepEqual(await stored(cut), [])
    assert.equal(await page.inputValue(box), 'Cut p186')
    await page.fill(box, '')

    // A workflow runs again only when the person says so, and once.
    sent = []
    const ran = (await stored(flow))[1]
    await open(flow, ['Flow p186', ran])
    const asked = []
    page.once('dialog', dialog => { asked.push(dialog.message()); return dialog.dismiss() })
    await press('Ask again')
    await page.waitForFunction(() => [...document.querySelectorAll('#cloudroom-messages button')].every(item => !item.disabled))
    assert.match(asked[0], /Run the workflow again/)
    assert.deepEqual(sent, [])
    assert.equal((await stored(flow)).length, 2)
    const first = (await get(`/api/chat/sessions/${flow}`)).messages[0].id
    await hold('/messages/stream', { lost: true })
    page.once('dialog', dialog => dialog.accept())
    await press('Ask again')
    await says('its answer was not seen')
    assert.equal(sent.length, 1)
    const now = (await get(`/api/chat/sessions/${flow}`)).messages
    assert.equal(now.length, 2)
    assert.notEqual(now[0].id, first)

    // A first message, whose thread is made while another workspace is opened.
    sent = []
    await workspace(config.empty)
    await page.waitForFunction(() => !document.querySelector('.cloudroom-thread'))
    held = await hold('/api/chat/sessions')
    await page.fill(box, 'New p186')
    await page.click('#cloudroom-send')
    await held.arrived
    await workspace(config.workspace)
    await shows(['Elsewhere p186', 'Yes.'])
    held.release()
    await page.waitForFunction(() => document.getElementById('cloudroom-send').textContent.trim() !== 'Stop')
    let made = []
    for (let tries = 0; tries < 100 && made.length < 2; tries += 1) {
      const { sessions } = await get(`/api/chat/sessions?workspace_id=${config.empty}`)
      made = sessions.length ? await stored(sessions[0].id) : []
      if (made.length < 2) await page.waitForTimeout(100)
    }
    // Its model is the first of the server's, which nothing answers for here.
    assert.deepEqual([made.length, made[0]], [2, 'New p186'])
    assert.deepEqual(await stored(config.elsewhere), ['Elsewhere p186', 'Yes.'])
    await shows(['Elsewhere p186', 'Yes.'])
    assert.equal(sent.length, 1)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
