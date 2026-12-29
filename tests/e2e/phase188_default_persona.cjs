const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_DEFAULT_PERSONA)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const open = () => page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-actions button`, { hasText: 'Persona' }).click()
    const reads = (id, part) => page.waitForFunction(([node, text]) => document.getElementById(node).textContent.includes(text), [id, part])

    await open()
    await reads('thread-persona-default', 'begin with no persona')
    await page.fill('#thread-persona-text', config.lines + '\n- Name the tool.')
    await page.click('#thread-persona-new')
    // On one line, and cut.
    await reads('thread-persona-default', 'begin with: “You are a careful gardener p188. - Name the season. - Name the tool.”')
    await reads('thread-persona-status', 'This thread changes when you save.')
    if (config.shot) await page.locator('#thread-persona').screenshot({ path: config.shot })
    // Leaving the dialog keeps it, and leaves the thread as it was.
    await page.click('#thread-persona-cancel')
    await page.click('#cloudroom-new-thread')
    await page.waitForFunction(() => document.querySelectorAll('.cloudroom-thread').length === 2)

    // Still there when the dialog is opened again; taken away with empty text.
    await open()
    await reads('thread-persona-default', 'careful gardener')
    assert.equal(await page.inputValue('#thread-persona-text'), config.lines)
    await page.fill('#thread-persona-text', '')
    await page.click('#thread-persona-new')
    await reads('thread-persona-default', 'begin with no persona')
    // What cannot be a persona is refused, and the page says so.
    await page.fill('#thread-persona-text', 'x'.repeat(4001))
    await page.click('#thread-persona-new')
    await reads('thread-persona-status', 'invalid chat system_prompt')
    await page.click('#thread-persona-cancel')
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
