const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const { base, auth } = JSON.parse(process.env.REDDINGTON_PHASE244)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(base)
    await page.getByLabel('Operator or profile ID').fill('operator')
    await page.getByLabel('Access token').fill(auth)
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()
    const form = page.locator('.graph-node[data-node="review"]')
    await form.dblclick()
    await page.getByLabel('Form timeout (milliseconds)', { exact: true }).fill('30000')
    const expiration = page.locator('#human-input-on-timeout')
    assert.equal(await expiration.isEnabled(), true)
    await expiration.selectOption('continue')
    await page.locator('#node-editor-back').press('Enter')
    const saving = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname === '/api/workflows')
    await page.getByRole('button', { name: 'Save revision', exact: true }).click()
    const saved = await saving
    assert.equal(saved.status(), 201)
    assert.deepEqual((await saved.json()).workflow.nodes.find(node => node.id === 'review').human_input.deadline,
      { after_ms: 30000, action: 'continue' })

    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    await form.dblclick()
    await page.locator('#human-input-form-inspector').getByText(/Respond by/).waitFor()
    await page.locator('#node-editor-back').press('Enter')
    await page.locator('[data-studio-view="chat"]').click()
    const chat = page.locator('#human-input-form-chat')
    await chat.getByText(/Respond by/).waitFor()
    await chat.getByLabel('Answer *', { exact: true }).fill('Confirmed before the deadline')
    const posting = page.waitForResponse(reply => reply.request().method() === 'POST' && reply.url().endsWith('/respond'))
    await chat.getByRole('button', { name: 'Submit', exact: true }).click()
    assert.equal((await posting).status(), 200)
    await chat.waitFor({ state: 'hidden' })
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
