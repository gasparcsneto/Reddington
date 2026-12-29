const assert = require('node:assert/strict')
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_SNIPPETS)

async function main() {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(String(error)))
    await page.goto(config.base + '/', { waitUntil: 'networkidle' })
    let read = 0
    page.on('request', request => { if (new URL(request.url()).pathname === '/api/prompts') read += 1 })
    await page.click('[data-studio-view="chat"]')
    await page.locator(`.cloudroom-thread[data-session="${config.thread}"] .cloudroom-thread-title`).click()
    const box = page.locator('#cloudroom-prompt')
    const list = page.locator('#cloudroom-snippets')
    const options = list.locator('li')
    const names = () => list.locator('li strong').allTextContents()
    const value = () => box.inputValue()
    const marked = () => list.locator('li[aria-selected="true"] strong').allTextContents()
    const selected = () => box.evaluate(node => node.value.slice(node.selectionStart, node.selectionEnd))

    // Not in the middle of a word, and the library is not read for it.
    await box.click()
    await page.keyboard.type('Hello and/or ')
    assert.equal(await list.isHidden(), true)
    assert.equal(read, 0)

    // A slash alone offers, and holds back neither Enter nor Tab.
    await page.keyboard.type('/')
    await options.first().waitFor()
    assert.deepEqual(await marked(), [])
    assert.ok(await options.count() <= 8)
    await page.keyboard.press('Enter')
    assert.equal(await value(), 'Hello and/or /\n')
    assert.equal(await list.isHidden(), true)
    await page.keyboard.press('Backspace')
    await options.first().waitFor()

    // Names that begin with the letters come first. A persona and another workspace's prompt are not offered.
    const before = read
    await page.keyboard.type('zeb')
    await page.waitForFunction(() => document.querySelectorAll('#cloudroom-snippets li').length === 4)
    assert.deepEqual(await names(), ['Zebra long', 'Zebra review', 'Zebra signature', 'Mild zebra'])
    assert.deepEqual(await marked(), ['Zebra long'])
    // Read once for a word, not at every letter of it.
    assert.equal(read, before)
    assert.equal(await box.getAttribute('aria-activedescendant'), 'cloudroom-snippet-0')
    if (config.shot) await page.screenshot({ path: config.shot })

    // Escape puts it away, and the text is what was typed.
    await page.keyboard.press('Escape')
    assert.equal(await list.isHidden(), true)
    assert.equal(await box.getAttribute('aria-activedescendant'), null)
    assert.equal(await value(), 'Hello and/or /zeb')

    // Chosen with the keys: around the ends of the list, then the second one.
    await page.keyboard.type('r')
    await options.first().waitFor()
    await page.keyboard.press('ArrowUp')
    assert.deepEqual(await marked(), ['Mild zebra'])
    await page.keyboard.press('ArrowDown')
    await page.keyboard.press('ArrowDown')
    assert.deepEqual(await marked(), ['Zebra review'])
    await page.keyboard.press('Enter')
    assert.equal(await value(), 'Hello and/or Review this:\n- {{subject}}\nin {{tone}} tone.')
    assert.equal(await list.isHidden(), true)
    // The first name to fill in is selected, and the page says a name is sent as it is.
    assert.equal(await selected(), '{{subject}}')
    assert.match(await page.textContent('#status'), /in place of \{\{subject\}\}, \{\{tone\}\}/)
    await page.keyboard.type('the fence')

    // One that does not fit is refused and nothing of it is put in.
    await page.keyboard.press('Control+End')
    await page.keyboard.type('\n' + 'y'.repeat(200) + ' /zebra-l')
    assert.equal(await list.isHidden(), true)
    for (let i = 0; i < 2; i += 1) await page.keyboard.press('Backspace')
    await options.first().waitFor()
    await page.keyboard.press('Tab')
    assert.match(await page.textContent('#status'), /Zebra long does not fit/)
    assert.ok((await value()).endsWith('y /zebra'))
    await box.evaluate(node => { node.setRangeText('', node.value.length - 207, node.value.length, 'end') })

    // Chosen with the mouse, in the middle of a text.
    await page.keyboard.type('/signature')
    await options.first().waitFor()
    await options.first().click()
    assert.equal(await value(), 'Hello and/or Review this:\n- the fence\nin {{tone}} tone.\nKind regards from the zebra.')
    assert.equal(await box.evaluate(node => document.activeElement === node && node.selectionEnd === node.value.length), true)

    await page.click('#cloudroom-send')
    await page.waitForFunction(() => document.querySelectorAll('#cloudroom-messages .cloudroom-message[data-message]').length === 2)
    // Leaving the box puts the list away.
    await box.click()
    await page.keyboard.type('/zeb')
    await options.first().waitFor()
    await page.locator('#cloudroom-thread-search').focus()
    assert.equal(await list.isHidden(), true)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
