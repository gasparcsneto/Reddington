const assert = require('node:assert/strict')
const { chromium } = require('playwright')

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 1200 } })
    await page.goto(process.env.REDDINGTON_FIT_CANVAS_BASE + '/', { waitUntil: 'networkidle' })
    const geometry = await page.evaluate(async () => {
      const { fitVisibleGraph } = await import('/canvas-ergonomics.js')
      const bounds = { left: 80, top: 60, right: 270, bottom: 670 }
      const overlays = [
        { left: 14, top: 470, right: 540, bottom: 520 },
        { left: 690, top: 14, right: 726, bottom: 190 },
        { left: 546, top: 380, right: 726, bottom: 500 },
        { left: 320, top: 530, right: 460, bottom: 570 },
      ]
      const fit = fitVisibleGraph(bounds, 740, 590, overlays, 0.4, 2.4)
      const rect = { left: bounds.left * fit.scale + fit.x, top: bounds.top * fit.scale + fit.y,
        right: bounds.right * fit.scale + fit.x, bottom: bounds.bottom * fit.scale + fit.y }
      const intersects = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
      return {
        clear: !overlays.some(overlay => intersects(rect, overlay)),
        inside: rect.left >= 0 && rect.right <= 740 && rect.top >= 0 && rect.bottom <= 590,
        floor: fitVisibleGraph({ left: 0, top: 0, right: 10000, bottom: 10000 }, 200, 200, [], 0.4, 2.4).scale,
        blocked: fitVisibleGraph(bounds, 740, 590, [{ left: 0, top: 0, right: 740, bottom: 590 }], 0.4, 2.4),
      }
    })
    assert.deepEqual(geometry, { clear: true, inside: true, floor: 0.4, blocked: null })
    await page.evaluate(() => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === 'Fit canvas review')?.click()
    })
    const nodes = page.locator('#nodes .graph-node')
    await nodes.filter({ hasText: 'compose' }).waitFor()
    const positions = () => nodes.evaluateAll(items => items.map(node => [node.dataset.node, node.style.left, node.style.top]))
    const initial = await positions()
    assert.equal(initial.length, 3)
    for (const mode of ['canvas', 'split']) {
      await page.locator('[data-studio-view="' + mode + '"]').click()
      await page.evaluate(() => document.getElementById('fit-view').click())
      const result = await page.evaluate(() => {
        const viewport = document.querySelector('.canvas-viewport')
        const overlays = [...viewport.querySelectorAll('.canvas-controls, .canvas-mini-stack, .canvas-minimap, #run, #profiler-summary-bar')]
          .filter(element => element.getClientRects().length).map(element => element.getBoundingClientRect())
        const v = viewport.getBoundingClientRect()
        const intersects = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
        return [...document.querySelectorAll('#nodes .graph-node')].map(node => {
          const rect = node.getBoundingClientRect()
          return { node: node.dataset.node, covered: overlays.some(overlay => intersects(rect, overlay)),
            inside: rect.left >= v.left && rect.right <= v.right && rect.top >= v.top && rect.bottom <= v.bottom }
        })
      })
      assert.ok(result.every(item => !item.covered && item.inside), JSON.stringify({ mode, result }))
      assert.deepEqual(await positions(), initial, 'Fit must not move saved workflow nodes')
    }
    await page.locator('[data-studio-view="canvas"]').click()
    await page.evaluate(() => document.getElementById('fit-view').click())
    await nodes.filter({ hasText: 'compose' }).dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    assert.equal(await page.locator('#transform-template').inputValue(), 'Hello {{$node.produce.customer}}')
    await page.click('#node-editor-back')
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
