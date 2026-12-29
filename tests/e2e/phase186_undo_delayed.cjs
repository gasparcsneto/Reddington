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
    // Keep interception enabled as one-shot routes disappear. Otherwise a
    // follow-up chat refresh can race Chromium's interception being disabled.
    await page.route(url => url.pathname.startsWith('/api/'), route => route.continue())
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const box = '#cloudroom-prompt'
    const get = async path => (await page.request.get(config.base + path)).json()
    const stored = async id => (await get(`/api/chat/sessions/${id}`)).messages.map(item => item.content)
    const storedReply = async (id, text) => {
      const deadline = Date.now() + 10000
      let messages = await stored(id)
      while (messages.length < 2 && Date.now() < deadline) {
        await new Promise(resolve => setTimeout(resolve, 50))
        messages = await stored(id)
      }
      assert.deepEqual(messages, [text, 'Again.'])
    }
    const shows = texts => page.waitForFunction(expected =>
      JSON.stringify([...document.querySelectorAll('#cloudroom-messages .cloudroom-message > p')].map(item => item.textContent)) === expected,
    JSON.stringify(texts))
    const open = async (id, texts) => {
      await page.locator(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-title`).click()
      await shows(texts)
    }
    const press = name => page.locator('#cloudroom-messages').getByRole('button', { name, exact: true }).click()
    const kept = page.locator('.cloudroom-kept > p')
    // Collect the text from each mutation, including writes displaced before delivery.
    await page.evaluate(() => {
      const status = document.getElementById('status')
      window.said = []
      new MutationObserver(records => {
        for (const record of records) {
          if (record.type === 'characterData' && record.oldValue !== null) window.said.push(record.oldValue)
          for (const node of record.addedNodes) window.said.push(node.textContent)
        }
        window.said.push(status.textContent)
      }).observe(status, { childList: true, characterData: true, characterDataOldValue: true, subtree: true })
    })
    const says = async text => {
      try {
        await page.waitForFunction(expected => window.said.some(item => item.includes(expected)), text, { timeout: 10000 })
      } catch (error) {
        const seen = await page.evaluate(() => window.said)
        throw new Error(`Missing status ${JSON.stringify(text)}; saw ${JSON.stringify(seen)}; requests ${JSON.stringify(network.slice(-45))}; page errors ${JSON.stringify(errors)}`, { cause: error })
      }
      await page.evaluate(() => { window.said = [] })
    }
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
    // A workflow thread may be rejected when the open canvas belongs to a
    // different workspace. Hold only the successful creation response.
    const holdCreatedThread = async () => {
      const arrived = latch()
      const release = latch()
      const match = url => url.pathname === '/api/chat/sessions'
      let held = false
      const intercept = async route => {
        if (held || route.request().method() !== 'POST') return route.fallback()
        const response = await route.fetch()
        if (response.status() !== 201) return route.fulfill({ response })
        held = true
        arrived.open(await response.json())
        await release.wait
        await route.fulfill({ response })
      }
      await page.route(match, intercept)
      return { arrived: arrived.wait, release: release.open, remove: () => page.unroute(match, intercept) }
    }
    let sent = []
    const network = []
    page.on('request', request => {
      network.push([request.method(), new URL(request.url()).pathname])
      if (request.method() === 'POST' && /\/messages(\/stream)?$/.test(new URL(request.url()).pathname)) sent.push(request.url())
    })
    page.on('response', response => {
      network.push([response.status(), new URL(response.url()).pathname])
    })
    page.on('requestfailed', request => {
      network.push([request.failure()?.errorText, new URL(request.url()).pathname])
    })
    const other = ['Other p186', 'Yes.']
    const replyTo = id => page.waitForResponse(response =>
      response.request().method() === 'POST'
      && new URL(response.url()).pathname === `/api/chat/sessions/${id}/messages/stream`)
    const { undo, typed, again, moved, between, lostUndo, lostSend, cut, flow } = config.threads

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

    // A thread read late is not drawn over the one opened since.
    const late = latch()
    const begun = latch()
    const reading = url => url.pathname === `/api/chat/sessions/${config.other}`
    await page.route(reading, async route => {
      const response = await route.fetch()
      begun.open()
      await late.wait
      await route.fulfill({ response })
    })
    await page.locator(`.cloudroom-thread[data-session="${config.other}"] .cloudroom-thread-title`).click()
    await begun.wait
    const drawn = page.waitForResponse(response => response.url().endsWith(`/api/chat/sessions/${moved}/harness`))
    await page.locator(`.cloudroom-thread[data-session="${moved}"] .cloudroom-thread-title`).click()
    await drawn
    await page.waitForTimeout(200)
    late.open()
    await page.waitForTimeout(300)
    await page.click('.cloudroom-kept button:has-text("Discard")')
    assert.equal(await kept.count(), 0)
    await shows([])
    await page.unroute(reading)

    // A thread left open by a search does not come along to another workspace.
    await page.fill('#cloudroom-thread-search', 'Elsewhere')
    await page.waitForFunction(() => !document.querySelector('.cloudroom-thread'))
    await workspace(config.workspace)
    await shows(['Elsewhere p186', 'Yes.'])
    await page.fill('#cloudroom-thread-search', '')
    await workspace('default')
    await page.locator(`.cloudroom-thread[data-session="${moved}"]`).waitFor()

    // And with the other workspace chosen while the page has read nothing of it yet.
    await open(between, ['Between p186', 'Yes.'])
    held = await hold('/undo')
    await press('Ask again')
    await held.arrived
    const chosen = latch()
    const read = latch()
    const firstRead = url => url.pathname === '/api/approvals'
    await page.route(firstRead, async route => {
      chosen.open()
      await read.wait
      await route.continue()
    })
    await workspace(config.workspace)
    await chosen.wait
    held.release()
    // Long enough for a message sent in error to have left.
    await page.waitForTimeout(300)
    assert.equal(await page.inputValue(box), '')
    read.open()
    await says('not sent again')
    await shows(['Elsewhere p186', 'Yes.'])
    await page.unroute(firstRead)
    assert.deepEqual([sent, await stored(between)], [[], []])
    await workspace('default')
    await page.locator(`.cloudroom-thread[data-session="${between}"]`).waitFor()
    await open(between, [])
    assert.deepEqual(await kept.allTextContents(), ['Between p186'])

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
    held = await holdCreatedThread()
    await page.fill(box, 'New p186')
    await page.click('#cloudroom-send')
    const createdHere = await held.arrived
    assert.equal(createdHere.workspace_id, config.empty)
    await workspace(config.workspace)
    await shows(['Elsewhere p186', 'Yes.'])
    const firstReply = replyTo(createdHere.id)
    held.release()
    const firstStream = await firstReply
    assert.equal(firstStream.status(), 200)
    await held.remove()
    await storedReply(createdHere.id, 'New p186')
    await page.locator('#cloudroom-send[data-streaming="false"]').waitFor()
    assert.deepEqual(await stored(config.elsewhere), ['Elsewhere p186', 'Yes.'])
    await shows(['Elsewhere p186', 'Yes.'])
    assert.equal(sent.length, 1)

    // The same with another new thread opened: the first does not take its place.
    await workspace(config.empty2)
    await page.waitForFunction(() => !document.querySelector('.cloudroom-thread'))
    held = await holdCreatedThread()
    await page.fill(box, 'Newer p186')
    await page.click('#cloudroom-send')
    const createdFirst = await held.arrived
    assert.equal(createdFirst.workspace_id, config.empty2)
    await page.click('#cloudroom-new-thread')
    await says('Opened thread')
    const opened = await page.locator('.cloudroom-thread[aria-pressed="true"]').getAttribute('data-session')
    assert.notEqual(opened, createdFirst.id)
    const secondReply = replyTo(createdFirst.id)
    held.release()
    const secondStream = await secondReply
    assert.equal(secondStream.status(), 200)
    await held.remove()
    await storedReply(createdFirst.id, 'Newer p186')
    await page.locator('#cloudroom-send[data-streaming="false"]').waitFor()
    assert.deepEqual(await stored(opened), [])
    await page.waitForFunction(() => document.querySelectorAll('.cloudroom-thread').length === 2)
    assert.equal(await page.locator('.cloudroom-thread[aria-pressed="true"]').getAttribute('data-session'), opened)
    await shows([])
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
