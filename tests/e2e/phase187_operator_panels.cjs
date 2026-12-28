// The existing Explorer exposes legacy controls without changing server permissions.
const { chromium } = require('playwright')
const assert = require('node:assert/strict')
const { base, tokens, pin, legacy } = JSON.parse(process.env.REDDINGTON_OPERATOR_E2E)
const shown = (page, selector) => page.locator(selector).waitFor({ state: 'visible' })
const hidden = (page, selector) => page.locator(selector).waitFor({ state: 'hidden' })

async function login(page, id) {
  await page.goto(base + '/')
  await shown(page, '#signin')
  await page.locator('#operator-id').fill(id)
  await page.locator('#operator-token').fill(tokens[id])
  await page.locator('#sign-in').click()
  await shown(page, '#sign-out')
  await page.waitForFunction(() => document.querySelector('#agent-model').options.length > 0)
}

async function tab(page, label) {
  await page.locator('#explorer-tabs').getByRole('button', { name: label, exact: true }).click()
}

async function run() {
  const browser = await chromium.launch({ args: ['--no-sandbox'] })
  try {
    for (const width of [1440, 390]) {
      const context = await browser.newContext({ viewport: { width, height: 900 } })
      const page = await context.newPage()
      page.setDefaultTimeout(15000)
      const errors = []
      const requests = []
      page.on('pageerror', error => errors.push(String(error)))
      page.on('request', request => requests.push(new URL(request.url()).pathname))

      await login(page, 'olga')
      await page.locator('[data-rail-panel="ai"]').click()
      await tab(page, 'Skills')
      await shown(page, '#operator-skill-controls > #skill-admin')
      await page.locator('#skill-admin > summary').click()
      await page.locator('#skill-admin-catalog > summary').click()
      await page.waitForFunction(() => document.querySelector('#skill-admin-catalog-status').textContent === 'No revisions on this page.')
      await tab(page, 'Tools / MCP')
      await hidden(page, '#operator-skill-controls')
      await shown(page, '#operator-tool-controls > #mcp-catalog')
      await page.locator('#mcp-catalog > summary').click()
      assert.equal(await page.locator('#mcp-sha').textContent(), pin)
      await shown(page, '#operator-tool-controls > #mcp-preview')
      await page.locator('#mcp-preview > summary').click()
      await page.locator('#mcp-preview-text').fill('Reviewed locally')
      await page.locator('#mcp-preview-form button[type="submit"]').click()
      await shown(page, '#mcp-preview-review')
      assert.match(await page.locator('#mcp-preview-args').textContent(), /Reviewed locally/)
      await hidden(page, '#effect-panel') // disabled without an effect policy
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
      await page.locator('#sign-out').click()
      await shown(page, '#signin')

      for (const id of ['edu', 'vera', 'alpha']) {
        requests.length = 0
        await login(page, id)
        if (id === 'alpha') {
          await shown(page, '#profile-workspace')
          await hidden(page, '#studio-rail')
        } else {
          await page.locator('[data-rail-panel="ai"]').click()
          await tab(page, 'Skills')
          await hidden(page, '#operator-skill-controls')
          await tab(page, 'Tools / MCP')
          await hidden(page, '#operator-tool-controls')
          await shown(page, '#explorer-list')
        }
        assert.deepEqual(requests.filter(path => legacy.some(root => path === root || path.startsWith(root + '/'))), [])
        await page.locator('#sign-out').click()
        await shown(page, '#signin')
      }
      assert.deepEqual(errors, [])
      await context.close()
    }
  } finally {
    await browser.close()
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
