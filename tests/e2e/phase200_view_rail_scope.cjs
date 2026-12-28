const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } })
    await page.goto(process.env.REDDINGTON_VIEW_RAIL_BASE + '/', { waitUntil: 'networkidle' })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'View rail review')?.click()
    })
    await page.locator('#nodes .graph-node[data-node="compose"]').waitFor()
    const workspace = page.locator('#workspace')
    const rail = panel => page.locator('[data-rail-panel="' + panel + '"]')
    const view = mode => page.locator('[data-studio-view="' + mode + '"]')
    const closed = async mode => {
      assert.equal(await workspace.getAttribute('data-view'), mode)
      assert.equal(await workspace.getAttribute('data-panel'), '')
      assert.equal(await workspace.getAttribute('data-explorer'), 'closed')
      assert.equal(await page.locator('[data-rail-panel][aria-pressed="true"]').count(), 0)
      assert.equal(await page.locator('#toggle-explorer').getAttribute('aria-pressed'), 'false')
    }
    await rail('workflows').click()
    assert.equal(await workspace.getAttribute('data-panel'), 'workflows')
    await view('chat').click()
    await closed('chat')
    await page.click('#cloudroom-new-thread')
    await page.waitForFunction(() => document.getElementById('cloudroom-thread-title').textContent !== 'No thread selected')
    assert.equal(await page.locator('#cloudroom-mode').inputValue(), 'workflow')
    assert.equal(await page.locator('#cloudroom-workflow').inputValue(), 'p200-view')
    await page.fill('#cloudroom-prompt', 'Keep my draft')
    const title = await page.locator('#cloudroom-thread-title').textContent()

    await rail('ai').click()
    assert.equal(await workspace.getAttribute('data-panel'), 'ai')
    await view('chat').click()
    assert.equal(await workspace.getAttribute('data-panel'), 'ai', 'selecting the same view is not a transition')
    await view('split').click()
    await closed('split')
    assert.equal(await page.locator('#cloudroom-thread-title').textContent(), title)
    assert.equal(await page.locator('#cloudroom-prompt').inputValue(), 'Keep my draft')
    await rail('workflows').click()
    await view('canvas').click()
    await closed('canvas')
    const started = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/runs')
    await page.click('#run')
    assert.ok((await started).ok())
    await view('chat').click()
    await closed('chat')
    assert.equal(await page.locator('#cloudroom-thread-title').textContent(), title)
    assert.equal(await page.locator('#cloudroom-prompt').inputValue(), 'Keep my draft')
    await page.click('#cloudroom-send')
    await page.waitForFunction(() => [...document.querySelectorAll('.cloudroom-message-assistant p')]
      .some(item => item.textContent.includes('Hello Alice')), null, { timeout: 20000 })
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
