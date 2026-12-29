const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_PERSONA)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    const changes = []
    page.on('request', request => { if (request.method() === 'PATCH') changes.push(request.url()) })
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    await page.click('[data-studio-view="chat"]')
    const button = id => page.locator(`.cloudroom-thread[data-session="${id}"] .cloudroom-thread-actions button`, { hasText: 'Persona' })
    const dialog = page.locator('#thread-persona')
    const text = page.locator('#thread-persona-text')
    const library = page.locator('#thread-persona-library')
    const status = page.locator('#thread-persona-status')
    const says = expected => page.waitForFunction(part =>
      document.getElementById('thread-persona-status').textContent.includes(part), expected)

    await button(config.one).click()
    await page.waitForFunction(() => document.getElementById('thread-persona-library').options.length > 1)
    assert.equal(await page.locator('#thread-persona-title').textContent(), 'Persona · First p185')
    assert.equal(await text.inputValue(), '')
    // Prompts of this workspace that have a system prompt, by name.
    const names = await library.locator('option').allTextContents()
    assert.equal(names[0], 'Choose a prompt')
    assert.deepEqual(names.slice(1), [...names.slice(1)].sort((a, b) => a.localeCompare(b)))
    assert.ok(names.includes('Careful gardener') && names.includes('Any tone'))
    assert.ok(!names.includes('Only a user template') && !names.includes('Of another workspace'))
    // What nothing would fill in is pointed out.
    await library.selectOption({ label: 'Any tone' })
    assert.equal(await text.inputValue(), 'Answer in a {{tone}} tone.')
    await says('in place of {{tone}}')
    await library.selectOption({ label: 'Careful gardener' })
    assert.equal(await text.inputValue(), config.lines)
    assert.equal(await status.textContent(), '')
    // Choosing changes the text on the page and not the thread; leaving changes nothing.
    await page.click('#thread-persona-cancel')
    assert.equal(await dialog.isVisible(), false)
    assert.deepEqual(changes, [])

    await button(config.one).click()
    await page.waitForFunction(() => document.getElementById('thread-persona-library').options.length > 1)
    assert.equal(await text.inputValue(), '')
    // Nothing to keep yet.
    await page.click('#thread-persona-keep')
    await says('Write a persona')
    await library.selectOption({ label: 'Careful gardener' })
    await text.fill(config.lines + '\n- Name the tool.')
    await page.fill('#thread-persona-name', 'Gardener with tools')
    await page.click('#thread-persona-keep')
    await says('Kept in the prompt library as Gardener with tools')
    assert.equal(await library.evaluate(item => item.selectedOptions[0].textContent), 'Gardener with tools')
    assert.deepEqual(changes, [])
    if (config.shot) await dialog.screenshot({ path: config.shot })
    await page.click('#thread-persona-save')
    await page.waitForFunction(() => !document.getElementById('thread-persona').open)
    await button(config.one).filter({ hasText: 'Persona ✓' }).waitFor()
    assert.equal(changes.length, 1)

    // Too long for a thread: said in the dialog, which stays open with the text.
    await button(config.one).click()
    await text.fill('x'.repeat(4001))
    await page.click('#thread-persona-save')
    await says('invalid chat system_prompt')
    assert.equal(await status.getAttribute('data-error'), 'true')
    assert.equal((await text.inputValue()).length, 4001)
    await page.click('#thread-persona-cancel')

    // The other thread's persona, with its lines, and cleared.
    await button(config.two).click()
    assert.equal(await text.inputValue(), config.lines)
    await page.click('#thread-persona-clear')
    await page.waitForFunction(id => document.querySelector(`.cloudroom-thread[data-session="${id}"]`)
      ?.textContent.includes('Persona') && !document.querySelector(`.cloudroom-thread[data-session="${id}"]`).textContent.includes('Persona ✓'), config.two)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
