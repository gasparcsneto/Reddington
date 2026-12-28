// Exercise real clicks against the test Studio and its fake ACP config.
const { chromium } = require('playwright')
const config = JSON.parse(process.env.REDDINGTON_CHILD_TEST)

async function main() {
  const browser = await chromium.launch({ headless: true })
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.locator('[data-studio-view="chat"]').click()
    const parent = page.locator(`.cloudroom-thread[data-session="${config.parent}"]`)
    await parent.getByRole('button', { name: 'New child', exact: true }).waitFor()
    const route = `/api/chat/sessions/${config.parent}/harness/children`
    page.once('dialog', dialog => dialog.accept('Browser child'))
    const [created] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname === route && response.request().method() === 'POST'),
      parent.getByRole('button', { name: 'New child', exact: true }).click(),
    ])
    if (created.status() !== 201) throw new Error('child creation failed: ' + created.status())
    const child = await created.json()
    if (child.parent_session_id !== config.parent) throw new Error('wrong parent')
    await page.waitForFunction(() => document.getElementById('cloudroom-thread-title')?.textContent === 'Browser child')
    await page.waitForFunction(() => document.getElementById('cloudroom-harness-mode')?.value === 'manual')
    const row = page.locator(`.cloudroom-thread[data-session="${child.id}"]`)
    await row.getByRole('button', { name: 'Parent', exact: true }).click()
    await page.waitForFunction(id => document.querySelector('.cloudroom-thread[aria-pressed="true"]')?.dataset.session === id, config.parent)
    const [listed] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname === route && response.request().method() === 'GET'),
      parent.getByRole('button', { name: 'Children', exact: true }).click(),
    ])
    if (listed.status() !== 200) throw new Error('children list failed: ' + listed.status())
    const entries = (await listed.json()).children
    if (!entries.some(item => item.id === config.existing && item.last_turn_state === 'completed') ||
        !entries.some(item => item.id === child.id && item.last_turn_state === null && !item.running)) {
      throw new Error('wrong child status')
    }
    await parent.getByRole('button', { name: 'Browser child · not started', exact: true }).click()
    await page.waitForFunction(() => document.getElementById('cloudroom-thread-title')?.textContent === 'Browser child')
    console.log(JSON.stringify({ phase127_children_browser: 'passed' }))
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
