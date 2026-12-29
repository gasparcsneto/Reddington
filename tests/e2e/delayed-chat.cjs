// The short-lived reply routes must not toggle interception off while a
// follow-up fetch is already queued in Chromium.
const keepInterception = page => page.route(url => url.pathname.startsWith('/api/'), route => route.continue())

async function watchStatuses(page) {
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
}

async function waitForStatus(page, text) {
  await page.waitForFunction(expected => window.said.some(item => item.includes(expected)), text, { timeout: 10000 })
  await page.evaluate(() => { window.said = [] })
}

module.exports = { keepInterception, watchStatuses, waitForStatus }
