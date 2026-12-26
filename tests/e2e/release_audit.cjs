// Browser audit of the Studio's critical flows. Driven by tests/studio_release_e2e.py,
// which starts the servers and passes their addresses in REDDINGTON_E2E (JSON).
const { chromium } = require('playwright')

const config = JSON.parse(process.env.REDDINGTON_E2E)
const steps = []
const problems = []
// An unsaved draft has no tests yet; the Studio asks anyway.
const expected = [/^404 GET \/api\/workflows\/workflow-[a-z0-9]+\/tests$/, /^401 GET \/api\/system\/health$/]

function watch(page, label) {
  page.on('pageerror', error => problems.push(`${label}: page error ${error}`))
  page.on('response', response => {
    const line = `${response.status()} ${response.request().method()} ${new URL(response.url()).pathname}`
    if (response.status() >= 400 && !expected.some(pattern => pattern.test(line))) problems.push(`${label}: ${line}`)
  })
}

async function step(name, run) {
  const started = Date.now()
  try {
    const detail = await run()
    steps.push({ name, ok: true, ms: Date.now() - started, detail })
  } catch (error) {
    steps.push({ name, ok: false, ms: Date.now() - started, detail: String(error.message ?? error).slice(0, 600) })
  }
}

const check = (condition, message) => { if (!condition) throw new Error(message) }
// Opens the Explorer drawer from the icon rail when it is closed, then picks a tab, as a person would.
async function explorerTab(page, name) {
  const showsExplorer = await page.evaluate(() => ['ai', 'data', 'credentials', 'system'].includes(document.getElementById('workspace').dataset.panel))
  if (!showsExplorer) await page.click('[data-rail-panel="system"]')
  await page.locator('#explorer-tabs button', { hasText: new RegExp(`^\\s*${name}\\s*$`) }).click()
  // Let the tab finish loading before touching what it rendered.
  await page.waitForLoadState('networkidle')
}

async function openStudio(browser, base, label) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } })
  const page = await context.newPage()
  watch(page, label)
  await page.goto(base + '/', { waitUntil: 'networkidle' })
  return page
}

async function audit(browser) {
  const page = await openStudio(browser, config.base, 'studio')

  await step('shell: one-line header, canvas and overflow menu', async () => {
    await page.waitForSelector('#workspace:not([hidden])')
    const header = await page.evaluate(() => ({
      views: ['[data-studio-view="canvas"]', '#header-executions', '[data-studio-view="chat"]', '[data-studio-view="split"]', '#header-arena']
        .map(selector => document.querySelector(selector)?.textContent.trim()),
      save: !!document.getElementById('save'), run: document.getElementById('run')?.textContent.trim(),
      copyCliInMenu: !!document.querySelector('#header-overflow-menu #copy-cli-command'),
    }))
    check(header.views.join('|') === 'Editor|Executions|Chat|Split|Arena', `header views: ${header.views}`)
    check(header.save && /Execute workflow/.test(header.run) && header.copyCliInMenu, JSON.stringify(header))
    return header.views.join(' | ')
  })

  await step('canvas: open a workflow, execute it, see it succeed', async () => {
    await page.evaluate(async id => {
      const response = await fetch(`/api/workflows/${id}`)
      if (!response.ok) throw new Error(`workflow ${id}: ${response.status}`)
    }, config.workflow)
    await page.evaluate(name => {
      [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === name)?.click()
    }, config.workflowName)
    await page.waitForFunction(count => document.querySelectorAll('#nodes .graph-node').length === count, config.nodeCount)
    const started = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === '/api/runs')
    await page.evaluate(() => document.getElementById('run').click())
    const runId = (await (await started).json()).run_id
    const state = await page.evaluate(async id => {
      for (let turn = 0; turn < 200; turn += 1) {
        const run = await (await fetch(`/api/runs/${id}`)).json()
        if (['succeeded', 'dead_letter', 'cancelled'].includes(run.state)) return run.state
        await new Promise(resolve => setTimeout(resolve, 100))
      }
      return 'timeout'
    }, runId)
    check(state === 'succeeded', `run ${runId} ended ${state}`)
    // Executing a workflow nobody edited runs the saved revision; it does not save a new one.
    const revision = await page.evaluate(async id => (await (await fetch(`/api/workflows/${id}`)).json()).revision, config.workflow)
    check(revision === 1, `executing an untouched workflow left it at revision ${revision}`)
    return `run ${runId} succeeded on revision ${revision}`
  })

  await step('node editor: a double-click opens INPUT | Parameters | OUTPUT', async () => {
    await page.locator('#nodes .graph-node[data-node="ask"]').dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    const editor = await page.evaluate(() => ({
      panes: [...document.querySelectorAll('#node-editor-modal .node-editor-pane')].map(pane => pane.dataset.pane),
      visible: [...document.querySelectorAll('#node-editor-modal .node-editor-pane')].every(pane => pane.getBoundingClientRect().width > 100),
      title: document.getElementById('node-editor-center-title').textContent.trim(),
      back: !!document.getElementById('node-editor-back'), execute: !!document.getElementById('node-editor-execute-step'),
    }))
    check(editor.panes.join('|') === 'input|center|output', `panes: ${editor.panes}`)
    check(editor.visible && editor.title && editor.back && editor.execute, JSON.stringify(editor))
    await page.click('#node-editor-back')
    await page.waitForSelector('#node-editor-modal[data-open="false"]', { state: 'attached' })
    return `${editor.title}: ${editor.panes.join(' | ')}`
  })

  await step('drawer: the + on a node opens "What happens next?" and adds a connected node', async () => {
    // Real mouse clicks: the buttons drawn on a node must not be swallowed by the node's drag handling.
    await page.locator('#nodes .graph-node[data-node="mark"] .node-leaf-add').click()
    await page.waitForSelector('#node-drawer[data-open="true"]')
    await page.fill('#node-palette-search', 'guardrail')
    await page.locator('#node-drawer button[data-kind="guardrail"]').first().click()
    await page.waitForFunction(count => document.querySelectorAll('#nodes .graph-node').length === count, config.nodeCount + 1)
    check(await page.locator('#node-drawer').isHidden(), 'the drawer stayed open after adding a node')
    const added = await page.evaluate(() => {
      const node = document.querySelector('#nodes .graph-node[aria-pressed="true"]')
      return { id: node?.dataset.node, kind: node?.dataset.kind }
    })
    check(added.kind === 'guardrail', `the new node is ${JSON.stringify(added)}`)
    // Dragging a node still works, and the hover action removes the new node again.
    const node = page.locator(`#nodes .graph-node[data-node="${added.id}"]`)
    const before = await node.boundingBox()
    await page.mouse.move(before.x + 30, before.y + 20)
    await page.mouse.down()
    await page.mouse.move(before.x + 90, before.y + 70, { steps: 5 })
    await page.mouse.up()
    const after = await node.boundingBox()
    check(Math.abs(after.x - before.x - 60) < 12 && Math.abs(after.y - before.y - 50) < 12, `dragged by ${after.x - before.x}, ${after.y - before.y}`)
    await node.hover()
    await node.locator('.node-hover-actions button[title="Delete"]').click()
    await page.waitForFunction(count => document.querySelectorAll('#nodes .graph-node').length === count, config.nodeCount)
    return `added, dragged and removed a ${added.kind} node`
  })

  await step('command palette: Ctrl+K finds Copy CLI', async () => {
    await page.keyboard.press('Control+k')
    await page.waitForSelector('#command-palette[open]')
    await page.fill('#command-palette-query', 'cli')
    await page.waitForFunction(() => /cli/i.test(document.getElementById('command-palette-results').textContent))
    const results = await page.locator('#command-palette-results').innerText()
    await page.keyboard.press('Escape')
    check(!(await page.locator('#command-palette').evaluate(dialog => dialog.open)), 'the palette stayed open')
    return results.split('\n').filter(Boolean).slice(0, 2).join(' / ').slice(0, 120)
  })

  await step('executions: the header view lists the run that just finished', async () => {
    await page.click('#header-executions')
    await page.waitForFunction(() => /succeeded/i.test(document.getElementById('runs')?.innerText ?? ''))
    check(await page.evaluate(() => document.body.classList.contains('logs-open')), 'the logs bar did not open')
    await page.click('[data-studio-view="canvas"]')
    return (await page.locator('#runs').innerText()).split('\n').filter(Boolean).slice(0, 2).join(' / ').slice(0, 120)
  })

  await step('explorer: every tab of every rail panel renders', async () => {
    const seen = []
    const opened = new Set()
    const openDrawers = () => page.evaluate(() => [...document.querySelectorAll('aside button[id$="-close"]')]
      .filter(button => button.getBoundingClientRect().width > 0).map(button => button.id))
    const baseline = await openDrawers()
    for (const panel of ['ai', 'data', 'credentials', 'system']) {
      await page.click(`[data-rail-panel="${panel}"]`)
      await page.waitForFunction(expected => document.getElementById('workspace').dataset.panel === expected, panel)
      const names = await page.locator('#explorer-tabs button').evaluateAll(buttons => buttons
        .filter(button => button.getBoundingClientRect().width > 0).map(button => button.textContent.trim()))
      check(names.length > 0, `the ${panel} panel shows no tab`)
      for (const name of names) {
        await page.locator('#explorer-tabs button', { hasText: new RegExp(`^\\s*${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*$`) }).first().click()
        await page.waitForLoadState('networkidle')
        const text = (await page.locator('#explorer-list').innerText()).trim()
        check(!/^(failed|error|not found|forbidden)\b/i.test(text), `${panel} > ${name}: ${text.slice(0, 120)}`)
        // Some tabs open their own drawer (tables, tests, triggers…): close it before the next tab.
        for (const id of await openDrawers()) {
          if (baseline.includes(id)) continue
          await page.click(`#${id}`)
          opened.add(id.replace(/-close$/, ''))
        }
        seen.push(name)
      }
    }
    // Put the side drawers away, as a person does before going back to work.
    await page.click('[data-rail-panel="system"]')
    check(await page.evaluate(() => !document.getElementById('workspace').dataset.panel), 'the side drawer did not close')
    return `${seen.length} tabs; drawers opened and closed: ${[...opened].join(', ') || 'none'}`.slice(0, 400)
  })

  await step('chat: a direct-model thread streams a reply', async () => {
    await page.click('[data-studio-view="chat"]')
    await page.click('#cloudroom-new-thread')
    await page.waitForFunction(() => document.getElementById('cloudroom-thread-title').textContent !== 'No thread selected')
    await page.selectOption('#cloudroom-mode', 'direct_model')
    await page.selectOption('#cloudroom-provider', config.provider)
    await page.waitForTimeout(400)
    await page.fill('#cloudroom-prompt', 'Say hello')
    await page.click('#cloudroom-send')
    await page.waitForFunction(text => [...document.querySelectorAll('.cloudroom-message-assistant p')].some(item => item.textContent.includes(text)),
      config.reply, { timeout: 20000 })
    await page.waitForFunction(() => /Send/.test(document.getElementById('cloudroom-send').textContent))
    return 'assistant reply rendered'
  })

  await step('arena: two candidates answer side by side', async () => {
    await page.click('#header-arena')
    await page.waitForSelector(`#arena-candidate-list input[value="${config.provider}"]`)
    await page.evaluate(ids => {
      for (const box of document.querySelectorAll('#arena-candidate-list input[type=checkbox]')) {
        if (box.checked !== ids.includes(box.value)) box.click()
      }
    }, [config.provider, config.secondProvider])
    await page.fill('#arena-prompt', 'Compare these models')
    await page.click('#arena-run')
    await page.waitForFunction(text => [...document.querySelectorAll('#arena-result-cards pre')].filter(item => item.textContent.includes(text)).length >= 2,
      config.reply, { timeout: 30000 })
    await page.waitForFunction(() => /Run Arena/.test(document.getElementById('arena-run').textContent), null, { timeout: 30000 })
    return await page.locator('#model-arena-status').innerText()
  })

  await step('packages: pick a workflow from the checklist and export it', async () => {
    await page.click('[data-studio-view="canvas"]')
    await explorerTab(page, 'Integrations')
    const section = page.locator('.hub-section', { has: page.locator('summary', { hasText: /^Packages/ }) })
    await section.locator('summary').waitFor()
    await section.evaluate(node => { node.open = true })
    await section.locator('input[placeholder^="Package id"]').fill('picked-kit')
    await section.locator('.hub-checklist', { hasText: 'Workflows' }).locator(`input[value="${config.workflow}"]`).check()
    const download = page.waitForEvent('download')
    await section.getByRole('button', { name: 'Export package' }).click()
    const file = await download
    const made = JSON.parse(require('fs').readFileSync(await file.path(), 'utf8'))
    check(file.suggestedFilename() === 'picked-kit.reddington.json', file.suggestedFilename())
    check(made.format === 'reddington.package' && made.contents.workflows.map(item => item.id).join() === config.workflow, 'unexpected package contents')
    check(made.requirements.providers[0].id === config.provider, 'the package does not list its provider')
    return `${file.suggestedFilename()} with ${made.contents.workflows.length} workflow`
  })

  await step('integrations: hub sections render and a package imports with mapping', async () => {
    await page.click('[data-studio-view="canvas"]')
    await explorerTab(page, 'Integrations')
    await page.waitForFunction(() => document.querySelectorAll('.hub-section').length >= 5)
    const titles = await page.evaluate(() => [...document.querySelectorAll('.hub-section > summary')].map(item => item.textContent.replace(/\s*\(.*$/, '')))
    const section = page.locator('.hub-section', { has: page.locator('summary', { hasText: /^Packages/ }) })
    await section.evaluate(node => { node.open = true })
    await section.locator('textarea').fill(config.packageJson)
    await section.getByRole('button', { name: 'Inspect package' }).click()
    const select = section.locator('.hub-assistant select').first()
    await select.waitFor()
    check(await select.inputValue() !== '', 'no local provider was suggested for the package')
    await section.locator('.hub-assistant').getByRole('button', { name: 'Import', exact: true }).click()
    await page.waitForFunction(() => [...document.querySelectorAll('.hub-section > summary')].some(item => /^Packages \(1 installed\)/.test(item.textContent)))
    await page.waitForFunction(count => document.querySelectorAll('#nodes .graph-node').length === count, config.packageNodeCount)
    const imported = await page.evaluate(async id => JSON.stringify(await (await fetch(`/api/workflows/${id}`)).json()), config.packageWorkflow)
    check(!imported.includes(config.packageProvider), 'the imported workflow still names the package provider')
    return titles.join(', ')
  })

  await step('audit: the log lists what just happened', async () => {
    await explorerTab(page, 'Audit')
    await page.waitForFunction(() => /workflow|provider|package/i.test(document.getElementById('explorer-list')?.innerText ?? ''))
    return (await page.locator('#explorer-list').innerText()).split('\n').slice(0, 3).join(' / ').slice(0, 160)
  })
  await page.context().close()

  // Optional sign-in: the same Studio with roles.
  for (const [member, role, canSave] of [['vera', 'viewer', false], ['olga', 'owner', true]]) {
    await step(`sign-in: ${role} session`, async () => {
      const signedIn = await openStudio(browser, config.authBase, role)
      await signedIn.fill('#operator-id', member)
      await signedIn.fill('#operator-token', config.tokens[member])
      await signedIn.click('#sign-in')
      await signedIn.waitForFunction(expected => document.body.dataset.role === expected, role)
      await signedIn.waitForSelector('#workspace:not([hidden])')
      const save = await signedIn.evaluate(() => getComputedStyle(document.getElementById('save')).pointerEvents !== 'none')
      check(save === canSave, `Save clickable is ${save} for ${role}`)
      if (role === 'owner') {
        await explorerTab(signedIn, 'Audit')
        await signedIn.waitForSelector('.audit-members')
        // The owner manages members here: reload, change a role, remove.
        await signedIn.locator('.audit-member-admin > summary').click()
        await signedIn.getByRole('button', { name: 'Reload members' }).click()
        await signedIn.waitForFunction(() => /Reloaded — nothing changed/.test(document.querySelector('.audit-member-note')?.textContent ?? ''))
        check(await signedIn.locator('select[aria-label="Role of olga"]').isDisabled(), 'an owner could edit their own role')
        await signedIn.selectOption('select[aria-label="Role of vera"]', 'editor')
        await signedIn.waitForFunction(() => /vera is now editor/.test(document.querySelector('.audit-member-note')?.textContent ?? ''))
        const row = signedIn.locator('.audit-member-row', { hasText: 'vera' })
        await row.getByRole('button', { name: 'Remove' }).click()
        await row.getByRole('button', { name: 'Confirm remove' }).click()
        await signedIn.waitForFunction(() => !/vera/.test(document.querySelector('.audit-members')?.textContent ?? 'vera'))
      }
      const label = await signedIn.locator('#sign-out').innerText()
      await signedIn.context().close()
      return label
    })
  }
  await step('phone: the Studio fits a 390 px screen without sideways scrolling', async () => {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true })
    const phone = await context.newPage()
    watch(phone, 'phone')
    await phone.goto(config.base + '/', { waitUntil: 'networkidle' })
    await phone.waitForSelector('#workspace:not([hidden])')
    const layout = await phone.evaluate(() => ({
      overflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      run: (() => { const box = document.getElementById('run').getBoundingClientRect(); return box.width > 0 && box.left >= 0 && box.right <= innerWidth })(),
      save: (() => { const box = document.getElementById('save').getBoundingClientRect(); return box.width > 0 && box.left >= 0 && box.right <= innerWidth })(),
    }))
    await context.close()
    check(layout.overflow <= 1, `the page is ${layout.overflow}px wider than the screen`)
    check(layout.run && layout.save, `Execute/Save off screen: ${JSON.stringify(layout)}`)
    return 'no horizontal overflow; Save and Execute workflow on screen'
  })

  await step('sign-in: a wrong token is refused', async () => {
    const context = await browser.newContext()
    const refused = await context.newPage()
    refused.on('pageerror', error => problems.push(`refused: page error ${error}`))
    await refused.goto(config.authBase + '/', { waitUntil: 'networkidle' })
    await refused.fill('#operator-id', 'olga')
    await refused.fill('#operator-token', 'not-the-token')
    await refused.click('#sign-in')
    await refused.waitForTimeout(1200)
    check(await refused.locator('#workspace').isHidden(), 'the Studio opened with a wrong token')
    await context.close()
    return 'still on the sign-in form'
  })
}

;(async () => {
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    await audit(browser)
  } finally {
    await browser.close()
  }
  const failed = steps.filter(item => !item.ok)
  console.log(JSON.stringify({ steps, problems }, null, 1))
  process.exit(failed.length || problems.length ? 1 : 0)
})()
