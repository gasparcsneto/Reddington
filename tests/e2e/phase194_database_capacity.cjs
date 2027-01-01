const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_PHASE194)
const signs = { ok: 'PASS', warning: 'WARN', skipped: 'SKIP' }

async function main() {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    const health = page.getByRole('dialog', { name: 'System Health & Readiness' })
    const open = async () => {
      await page.keyboard.press('Control+k')
      await page.locator('#command-palette input').fill('Open System Health')
      await page.getByText('Open System Health Dashboard', { exact: true }).click()
      await health.waitFor()
    }
    const check = async level => {
      await open()
      const reported = page.waitForResponse(response =>
        new URL(response.url()).pathname === '/api/system/self-check' && response.request().method() === 'POST')
      await health.getByRole('button', { name: 'Run Self-Check', exact: true }).click()
      const report = await (await reported).json()
      const row = report.checks.find(item => item.name === 'database_capacity')
      assert.equal(row.level, level)
      const label = health.getByText(`${signs[level]} · Database free space`, { exact: true })
      await label.waitFor()
      assert.equal(await label.locator('..').getAttribute('data-level'), level)
      await health.getByRole('button', { name: 'Close', exact: true }).click()
    }

    await check(config.level)
    await page.click('[data-studio-view="chat"]')
    await check(config.level)

    // Exercise the browser's unavailable state without remounting the fixture filesystem.
    await page.route('**/api/system/self-check', async route => {
      const response = await route.fetch()
      const report = await response.json()
      const row = report.checks.find(item => item.name === 'database_capacity')
      Object.assign(row, { level: 'skipped', detail: 'test measurement unavailable' })
      delete row.fix
      await route.fulfill({ response, json: report })
    }, { times: 1 })
    await check('skipped')
    await open()
    const generated = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/system/security-reports' && response.request().method() === 'POST')
    await health.getByRole('button', { name: 'Generate security report' }).click()
    const response = await generated
    assert.equal(response.status(), 201)
    const report = await response.json()
    assert.equal(report.workspace_id, 'default')
    assert.equal(report.report_version, 1)
    await health.getByText(`${report.findings.length} findings`, { exact: true }).waitFor()
    await health.getByText('Audit coverage', { exact: true }).click()
    assert.ok((await health.locator('#security-report-counts').textContent()).includes('workflows'))
    await health.getByRole('button', { name: 'Close', exact: true }).click()
    await page.reload({ waitUntil: 'networkidle' })
    await open()
    await health.locator(`#security-report-select option[value="${report.id}"]`).waitFor({ state: 'attached' })
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
