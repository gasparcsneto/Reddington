// A profile login can reach the existing private panels without the node editor.
const { chromium } = require('playwright')
const assert = require('node:assert/strict')
const { base, tokens } = JSON.parse(process.env.REDDINGTON_PROFILE_E2E)
const shown = async (page, selector) => page.locator(selector).waitFor({ state: 'visible' })
const hidden = async (page, selector) => page.locator(selector).waitFor({ state: 'hidden' })

async function login(page, id) {
  await page.goto(base + '/')
  await shown(page, '#signin')
  await page.locator('#operator-id').fill(id)
  await page.locator('#operator-token').fill(tokens[id])
  await page.locator('#sign-in').click()
  await shown(page, '#sign-out')
}

async function run() {
  const browser = await chromium.launch({ args: ['--no-sandbox'] })
  try {
    for (const width of [1440, 390]) {
      const context = await browser.newContext({ viewport: { width, height: 900 } })
      const page = await context.newPage()
      page.setDefaultTimeout(10000)
      const errors = []
      page.on('pageerror', error => errors.push(String(error)))
      await login(page, 'operator')
      await hidden(page, '#profile-workspace')
      await shown(page, '#studio-rail')
      await page.locator('#sign-out').click()
      await shown(page, '#signin')

      await login(page, 'alpha')
      await shown(page, '#profile-workspace')
      await hidden(page, '#studio-rail')
      await hidden(page, '#node-editor-modal')
      await hidden(page, '#save')
      for (const id of ['profile-goals', 'profile-kanban', 'profile-routines', 'profile-local-agent']) {
        await shown(page, '#profile-workspace > #' + id)
      }
      await page.locator('#profile-goals > summary').focus()
      await page.keyboard.press('Space')
      await shown(page, '#goal-refresh')
      await page.locator('#goal-create > summary').click()
      await page.locator('#goal-new-key').fill('private-' + width)
      await page.locator('#goal-new-title').fill('Private goal ' + width)
      await page.locator('#goal-new-criteria').fill('Only the signed-in profile sees this.')
      await page.locator('#goal-create-form button[type=submit]').click()
      await page.waitForFunction(w => document.querySelector('#goal-title').textContent === 'Private goal ' + w, width)
      await page.locator('#goal-activate').click()
      await page.waitForFunction(() => document.querySelector('#goal-meta').textContent.startsWith('Active'))
      await page.locator('#profile-kanban > summary').click()
      await shown(page, '#kanban-boards-refresh')
      await page.locator('#profile-routines > summary').click()
      await shown(page, '#routine-status')
      await page.locator('#profile-local-agent > summary').click()
      await shown(page, '#agent-profile')
      assert.equal(await page.locator('#agent-profile').inputValue(), 'alpha')
      assert.equal(await page.locator('#agent-profile').isDisabled(), true)
      await page.keyboard.press('Control+k')
      await hidden(page, '#command-palette')
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)

      await page.locator('#sign-out').click()
      await shown(page, '#signin')
      await login(page, 'beta')
      await shown(page, '#profile-workspace')
      await page.locator('#profile-goals > summary').click()
      await page.waitForFunction(() => document.querySelector('#goal-status').textContent === 'No goals on this page.')
      assert.equal((await page.locator('#profile-goals').textContent()).includes('Private goal ' + width), false)
      assert.deepEqual(errors, [])
      await context.close()
    }
  } finally {
    await browser.close()
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
