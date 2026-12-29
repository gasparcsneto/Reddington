const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    const base = process.env.REDDINGTON_PHASE199_BASE
    const explorer = page.locator('#visual-explorer')
    const rows = explorer.locator('.explorer-item')
    const filter = explorer.getByLabel('Favorites only')
    const star = id => explorer.locator(`[data-workflow-favorite="${id}"]`)
    const choices = page.locator('#cloudroom-workflow option')
    const library = page.locator('#workflows button')

    async function openExplorer() {
      if (await page.locator('#workspace').getAttribute('data-explorer') === 'closed') {
        await page.locator('#header-overflow-toggle').click()
        await page.locator('#toggle-explorer').click()
      }
      await explorer.getByRole('button', { name: 'Workflows', exact: true }).click()
    }
    async function switchWorkspace(id, expected) {
      await page.selectOption('#workspace-switcher', id)
      await star(expected).waitFor()
      const path = id === 'default' ? 'p199-a' : 'p199-other-a'
      await page.locator(`#cloudroom-workflow option[value="${path}"]`).waitFor({ state: 'attached' })
    }

    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await openExplorer()
    await star('p199-a').waitFor()
    const initial = await rows.evaluateAll(items => items.map(item => item.dataset.id))
    assert.equal(initial.length, 2)
    const target = initial[1] // Choosing one that starts second proves reordering.
    const original = initial[0]
    const selected = await page.locator('#cloudroom-workflow').inputValue()
    assert.equal(await star(target).getAttribute('aria-pressed'), 'false')
    await star(target).focus()
    await page.keyboard.press('Space')
    assert.equal(await star(target).getAttribute('aria-pressed'), 'true')
    assert.equal(await star(target).evaluate(element => document.activeElement === element), true)
    assert.equal(await rows.first().getAttribute('data-id'), target)
    assert.equal(await choices.first().getAttribute('value'), target)
    assert.match(await library.first().textContent(), /^★ /)
    assert.equal(await page.locator('#cloudroom-workflow').inputValue(), selected)

    await filter.check()
    assert.deepEqual(await rows.evaluateAll(items => items.map(item => item.dataset.id)), [target])
    await explorer.locator('#explorer-search').fill('does not match')
    await explorer.getByText('No matching items.', { exact: true }).waitFor()
    await explorer.locator('#explorer-search').clear()

    await page.reload({ waitUntil: 'networkidle' })
    await openExplorer()
    assert.equal(await star(target).getAttribute('aria-pressed'), 'true')
    assert.equal(await rows.first().getAttribute('data-id'), target)
    await page.click('[data-studio-view="chat"]')
    assert.equal(await choices.first().getAttribute('value'), target)
    await page.click('[data-studio-view="canvas"]')

    const anotherBrowserProfile = await browser.newPage()
    await anotherBrowserProfile.goto(base + '/', { waitUntil: 'networkidle' })
    const otherProfileChoices = await anotherBrowserProfile.locator('#cloudroom-workflow option').allTextContents()
    assert.equal(otherProfileChoices.length, 2)
    assert.ok(otherProfileChoices.every(name => !name.startsWith('★ ')))
    await anotherBrowserProfile.close()

    await switchWorkspace('p199-other', 'p199-other-a')
    assert.equal(await filter.isChecked(), false)
    assert.deepEqual(await rows.evaluateAll(items => items.map(item => item.dataset.id)), ['p199-other-a'])
    const otherStar = star('p199-other-a')
    assert.equal(await otherStar.getAttribute('aria-pressed'), 'false')
    await otherStar.click()
    assert.equal(await otherStar.getAttribute('aria-pressed'), 'true')
    const buckets = await page.evaluate(() => Object.keys(localStorage)
      .filter(key => key.startsWith('reddington.workflow-favorites.v1:'))
      .map(key => JSON.parse(localStorage.getItem(key)).join(',')).sort())
    assert.deepEqual(buckets, [target, 'p199-other-a'].sort())
    await switchWorkspace('default', target)
    assert.equal(await star(target).getAttribute('aria-pressed'), 'true')
    assert.equal(await star(original).getAttribute('aria-pressed'), 'false')
    await filter.check()
    await star(target).click()
    await explorer.getByText('No matching items.', { exact: true }).waitFor()
    assert.equal(await filter.evaluate(element => document.activeElement === element), true)
    await filter.uncheck()
    assert.equal(await star(target).getAttribute('aria-pressed'), 'false')

    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
