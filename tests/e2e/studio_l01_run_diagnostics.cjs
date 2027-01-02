const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const config = JSON.parse(process.env.REDDINGTON_L01_BROWSER)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base)
    if (config.auth) {
      await page.getByLabel('Operator or profile ID').fill(config.actor ?? 'operator')
      await page.getByLabel('Access token').fill(config.auth)
      await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    }
    await page.waitForFunction(() => document.body.dataset.role === 'owner')
    const workspace = config.workspace ?? 'recovery-lab'
    await page.locator('#workspace-switcher').selectOption(workspace)

    const openDiagnostics = async (host, run) => {
      await host.locator(`[data-run-diagnostics-for="${run}"]`).click()
      const dialog = page.getByRole('dialog', { name: `Run #${run} diagnostics` })
      const summary = dialog.locator('[data-run-diagnostic-summary]')
      await summary.filter({ hasText: workspace }).waitFor()
      return { dialog, summary }
    }
    const closeDiagnostics = dialog => dialog.getByRole('button', { name: 'Close', exact: true }).click()
    const history = page.locator('#triggers-history-panel')

    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const chat = await openDiagnostics(page.locator('#cloudroom-messages'), config.run)
    const chatSummary = await chat.summary.textContent()
    assert.match(chatSummary, /Revision \d+.*workflow chat/)
    await closeDiagnostics(chat.dialog)

    async function openHistory() {
      await page.keyboard.press('Control+k')
      await page.locator('#command-palette input').fill('Open Triggers')
      await page.getByText('Open Triggers & Run History', { exact: true }).click()
    }
    await openHistory()
    const canvas = await openDiagnostics(history, config.run)
    assert.equal(await canvas.summary.textContent(), chatSummary)
    await canvas.dialog.getByRole('button', { name: 'Inspect timeline', exact: true }).click()
    await page.locator('#replay-bar').waitFor()
    await page.locator('#replay-close').click()
    await openHistory()

    const blocked = await openDiagnostics(history, config.receipt_run)
    await blocked.dialog.getByRole('status').filter({ hasText: 'Reconcile the recorded effects' }).waitFor()
    assert.equal(await blocked.dialog.getByRole('button', { name: 'Replay failed run', exact: true }).isEnabled(), false)
    await closeDiagnostics(blocked.dialog)

    if (config.wait_run != null) {
      const waiting = await openDiagnostics(history, config.wait_run)
      assert.match(await waiting.summary.textContent(), /waiting \(running\)/)
      await waiting.dialog.getByRole('button', { name: 'Resume waiting step…', exact: true }).click()
      await page.locator('#run-waits').getByRole('button', { name: 'Resume now', exact: true }).click()
      await page.locator('#run-state[data-state="succeeded"]').filter({ hasText: `#${config.wait_run} ·` }).waitFor()
    }

    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
