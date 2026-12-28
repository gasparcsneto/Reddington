const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    await page.addInitScript(() => localStorage.setItem('reddington.workspace', 'p201-workspace'))
    await page.goto(process.env.REDDINGTON_HEADER_BASE + '/', { waitUntil: 'networkidle' })
    const name = process.env.REDDINGTON_HEADER_NAME
    const updated = 'Renamed ' + 'R'.repeat(112)
    const input = page.locator('#workflow-name')
    await page.waitForFunction(() => document.querySelector('#workspace-switcher')?.value === 'p201-workspace')
    await page.evaluate(name => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === name)?.click()
    }, name)
    await page.waitForFunction(name => document.querySelector('#workflow-name')?.value === name, name)
    assert.equal(await page.locator('#workspace-switcher option:checked').textContent(), 'Workspace ' + 'L'.repeat(110))

    for (const width of [390, 768, 1024, 1200, 1440, 1920]) {
      await page.setViewportSize({ width, height: 900 })
      const bounds = await page.evaluate(() => {
        const rect = selector => {
          const b = document.querySelector(selector).getBoundingClientRect()
          return { left: b.left, right: b.right, width: b.width }
        }
        return {
          left: rect('.n8n-header-left'), center: rect('.n8n-header-center'),
          fields: ['#workspace-switcher', '#workflow-name', '#revision-label', '#system-health-open'].map(rect)
        }
      })
      for (const item of bounds.fields) {
        assert.ok(item.left >= bounds.left.left - 1 && item.right <= bounds.left.right + 1,
          'header item escapes left column at ' + width + ': ' + JSON.stringify(bounds))
      }
      for (let i = 1; i < bounds.fields.length; i++) {
        assert.ok(bounds.fields[i - 1].right <= bounds.fields[i].left + 1, 'header overlaps at ' + width)
      }
      assert.ok(bounds.fields[0].width >= 24 && bounds.fields[1].width >= 24, 'fields too narrow at ' + width)
      if (width > 980) assert.ok(bounds.left.right <= bounds.center.left + 1, 'header columns overlap')
      assert.equal(await input.inputValue(), name)
    }
    await page.setViewportSize({ width: 1200, height: 900 })
    await input.fill(updated)
    const saved = page.waitForResponse(response => response.request().method() === 'POST' &&
      new URL(response.url()).pathname === '/api/workflows')
    await page.locator('#save').click()
    const response = await saved
    assert.ok(response.ok(), 'save returned ' + response.status())
    assert.equal(response.request().postDataJSON().workflow.name, updated)
    assert.equal(await input.inputValue(), updated)
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
