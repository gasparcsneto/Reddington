const { chromium } = require('playwright')
const config = JSON.parse(process.env.REDDINGTON_CHILD_SEND_TEST)

async function main() {
  const browser = await chromium.launch({ headless: true })
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.locator('[data-studio-view="chat"]').click()
    const parent = page.locator(`.cloudroom-thread[data-session="${config.parent}"]`)
    await parent.getByRole('button', { name: 'Children', exact: true }).click()
    await parent.getByRole('checkbox', { name: 'Select First child', exact: true }).check()
    await parent.getByRole('checkbox', { name: 'Select Second child', exact: true }).check()
    const route = `/api/chat/sessions/${config.parent}/harness/children/send`
    page.on('dialog', async dialog => {
      if (dialog.type() === 'prompt') await dialog.accept('Browser group')
      else await dialog.accept()
    })
    const [response] = await Promise.all([
      page.waitForResponse(item => new URL(item.url()).pathname === route && item.request().method() === 'POST'),
      parent.getByRole('button', { name: 'Send to selected children', exact: true }).click(),
    ])
    if (response.status() !== 202) throw new Error('child dispatch failed: ' + response.status())
    const entries = (await response.json()).children
    if (entries.length !== 2 || !entries.every(item => item.state === 'started') ||
        !entries.some(item => item.id === config.first) || !entries.some(item => item.id === config.second)) {
      throw new Error('unexpected child receipt')
    }
    console.log(JSON.stringify({ phase137_child_send_browser: 'passed' }))
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
