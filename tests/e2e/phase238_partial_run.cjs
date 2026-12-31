const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const config = JSON.parse(process.env.REDDINGTON_PHASE238)
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(config.base)
    await page.getByLabel('Operator or profile ID').fill('operator')
    await page.getByLabel('Access token').fill(config.auth)
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await page.locator('#status').filter({ hasText: 'Opened revision' }).waitFor()

    async function execute(surface, fromChat) {
      await surface.getByRole('button', { name: 'Use saved inputs', exact: true }).click()
      const dialog = page.getByRole('dialog', { name: /Use inputs from run/ })
      if (fromChat) await dialog.getByLabel('Step').selectOption('target')
      const preview = dialog.getByRole('status').filter({ hasText: `Reuse: ${config.reuse ?? 'start, prep'}.` })
      try {
        await preview.waitFor({ timeout: 6000 })
        if (config.skipped) {
          assert.match(await preview.textContent(), new RegExp(`Skipped by the saved route: ${config.skipped}\\.`))
        }
      } catch (error) {
        const detail = await dialog.getByRole('status').allTextContents()
        const status = await page.locator('#status').textContent()
        throw new Error(`Partial-run preview did not reuse the expected inputs. Dialog: ${detail.join(' ')} Studio: ${status}`, { cause: error })
      }
      const response = page.waitForResponse(reply => new URL(reply.url()).pathname.endsWith('/partial-run'))
      await dialog.getByRole('button', { name: 'Execute step with saved inputs' }).click()
      const submitted = await response
      assert.equal(submitted.status(), 202)
      const { run_id } = await submitted.json()
      if (fromChat) {
        await dialog.getByRole('button', { name: 'View execution' }).click()
      } else {
        await dialog.getByRole('button', { name: 'Close', exact: true }).click()
        await page.locator('#node-editor-back').press('Enter')
      }
      const pill = page.locator('#run-state').filter({ hasText: `#${run_id} · succeeded · saved inputs` })
      await pill.waitFor()
      assert.equal(await page.locator('#replay-run').isVisible(), false)
      const restored = JSON.parse(await page.locator('#result').textContent())
        .steps.find(step => step.node_id === (config.restored ?? 'prep'))
      assert.equal(restored.restored, true)
      if (config.routed) assert.equal(restored.chosen_port, 'rush')
      if (config.skipped) {
        assert.deepEqual(restored.output.inputs.map(input => [input.port, input.state]),
          [[config.skipped, 'skipped'], ['left', 'produced']])
      }
    }

    await page.getByRole('button', { name: 'Run workflow', exact: true }).click()
    await page.locator('#run-state[data-state="succeeded"]').waitFor()
    await page.locator('.graph-node[data-node="target"]').dblclick()
    await execute(page.getByRole('complementary', { name: 'Node inspector' }), false)

    await page.locator('[data-studio-view="chat"]').click()
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    await execute(page.locator(`#cloudroom-messages [data-message="${config.assistant}"]`), true)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
