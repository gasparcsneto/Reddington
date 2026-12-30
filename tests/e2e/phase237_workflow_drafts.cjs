const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const { base, auth, workflow } = JSON.parse(process.env.REDDINGTON_PHASE237)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    async function signIn() {
      await page.goto(base)
      await page.getByLabel('Operator or profile ID').fill('operator')
      await page.getByLabel('Access token').fill(auth)
      await page.getByRole('button', { name: 'Sign in', exact: true }).click()
      await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()
    }
    await signIn()
    const original = await page.locator('#workflow-name').inputValue()
    const draft = page.waitForResponse(response => response.request().method() === 'PUT' &&
      new URL(response.url()).pathname === `/api/workflow-drafts/${workflow}`)
    await page.locator('#workflow-name').fill('Recover this draft')
    assert.equal((await draft).status(), 200)
    await signIn()
    assert.equal(await page.locator('#workflow-name').inputValue(), original)
    await page.locator('[data-rail-panel="workflows"]').click()
    await page.getByRole('navigation', { name: 'Workflow drafts' })
      .getByRole('button', { name: 'Recover this draft', exact: true }).click()
    await page.locator('#status').filter({ hasText: 'Opened workflow draft' }).waitFor()
    assert.equal(await page.locator('#workflow-name').inputValue(), 'Recover this draft')
    await page.locator('[data-rail-panel="workflows"]').click()
    await page.locator('.graph-node[data-node="start"]').dblclick()
    const published = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/triggers/sync')
    await page.getByRole('button', { name: 'Publish triggers', exact: true }).click()
    const publishedResult = await published
    assert.equal(publishedResult.status(), 200)
    const { triggers } = await publishedResult.json()
    assert.equal(triggers[0].publication_revision, 3)
    assert.equal(triggers[0].enabled, true)
    await page.locator('#status').filter({ hasText: 'Published 1 trigger(s) for revision 3.' }).waitFor()
    const unpublished = page.waitForResponse(response => response.request().method() === 'DELETE' &&
      new URL(response.url()).pathname === `/api/triggers/publications/${workflow}`)
    await page.getByRole('button', { name: 'Unpublish triggers', exact: true }).click()
    assert.equal((await unpublished).status(), 204)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
