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

// A page of its own on one of the two small review workflows, so these checks can edit freely.
// `answer` is what a "leave without saving?" question gets.
async function openReview(browser, name, answer = 'accept') {
  const page = await openStudio(browser, config.base, `editor (${name})`)
  page.asked = []
  page.on('dialog', dialog => {
    page.asked.push(dialog.message())
    ;(answer === 'accept' ? dialog.accept() : dialog.dismiss()).catch(() => {})
  })
  await page.evaluate(wanted => {
    [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === wanted)?.click()
  }, name)
  await page.waitForFunction(() => document.querySelectorAll('#nodes .graph-node').length === 3)
  await page.evaluate(() => document.getElementById('fit-view').click())
  return page
}

const nodeIds = page => page.evaluate(() => [...document.querySelectorAll('#nodes .graph-node')].map(node => node.dataset.node))
// In sight: on the page with a size, and nothing else painted over its centre.
const inSight = (page, id) => page.evaluate(wanted => {
  const element = document.getElementById(wanted)
  const box = element?.getBoundingClientRect()
  if (!box || !(box.width > 0 && box.height > 0)) return false
  const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)
  return element === top || element.contains(top)
}, id)
const pick = (page, name) => page.evaluate(wanted => {
  [...document.querySelectorAll('button, li, a')].find(item => item.textContent.trim() === wanted)?.click()
}, name)

// What the review of the editor found, each as a person would meet it.
async function editorReview(browser) {
  await step('editor: the hover Delete of a node removes that node, and leaving unsaved edits asks first', async () => {
    const page = await openReview(browser, 'Review flow', 'dismiss')
    const nodes = page.locator('#nodes .graph-node')
    await nodes.nth(1).click()
    await nodes.nth(2).hover()
    await nodes.nth(2).locator('.node-hover-actions button[title="Delete"]').click()
    await page.waitForFunction(() => document.querySelectorAll('#nodes .graph-node').length === 2)
    const left = await nodeIds(page)
    check(left.join() === 'start,alpha', `Delete on beta while alpha was selected left ${left}`)
    await pick(page, 'Review memory')
    await page.waitForTimeout(400)
    check(page.asked.some(text => /not saved/.test(text)), `no question before leaving edits: ${JSON.stringify(page.asked)}`)
    const name = await page.inputValue('#workflow-name')
    check(name === 'Review flow' && (await nodeIds(page)).join() === 'start,alpha', `answering no still left the workflow (${name})`)
    await page.context().close()
    return 'beta removed; answering no kept the edited workflow open'
  })

  await step('editor: run input and workflow JSON can be reached, typed and used', async () => {
    const page = await openReview(browser, 'Review flow')
    await page.click('#header-overflow-toggle')
    await page.click('#run-input-open')
    check(await inSight(page, 'input'), 'the run input is not in sight')
    await page.fill('#input', '{"source": "typed-in-the-dialog"}')
    await page.click('#workflow-io-close')
    const started = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === '/api/runs')
    await page.click('#run')
    const sent = (await started).request().postDataJSON()
    check(sent.input?.source === 'typed-in-the-dialog', `the run was sent ${JSON.stringify(sent.input)}`)
    await page.click('#header-overflow-toggle')
    await page.click('#export-workflow')
    await page.waitForFunction(() => document.getElementById('workflow-io-dialog').open && document.getElementById('workflow-import-json').value.includes('"review-flow"'))
    check(await inSight(page, 'workflow-import-json'), 'the exported bundle is not in sight')
    const bundle = await page.inputValue('#workflow-import-json')
    await page.fill('#workflow-import-json', bundle.replaceAll('review-flow', 'review-copy').replaceAll('Review flow', 'Review copy'))
    await page.click('#workflow-io-import')
    await page.waitForFunction(() => document.getElementById('workflow-name').value === 'Review copy' && !document.getElementById('workflow-io-dialog').open)
    await page.waitForFunction(() => /Imported workflow/.test(document.getElementById('status').textContent))
    await page.evaluate(() => { document.getElementById('workflow-import-json').value = '' })
    await page.click('#header-overflow-toggle')
    await page.click('#import-workflow')
    await page.waitForFunction(() => document.getElementById('workflow-io-dialog').open)
    await page.context().close()
    return 'typed input sent with the run; export shown; pasted bundle imported'
  })

  await step('node editor: typed fields are kept, an invalid one is reported in sight, the menu opens above it', async () => {
    const page = await openReview(browser, 'Review flow')
    await page.locator('#nodes .graph-node').nth(1).dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    await page.click('#header-overflow-toggle')
    check(await inSight(page, 'export-workflow'), 'the overflow menu opens behind the node editor')
    await page.click('#header-overflow-toggle')
    // A field pill goes into the field being edited, where the caret is.
    await page.fill('#fields', '{"a": 1, "next": ""}')
    await page.evaluate(() => { const field = document.getElementById('fields'); field.focus(); field.setSelectionRange(field.value.length - 2, field.value.length - 2) })
    await page.locator('#node-editor-input-fields button').first().click()
    const withToken = await page.inputValue('#fields')
    check(/"next": "\{\{[^"]*\}\}"\}$/.test(withToken), `the pill went to ${withToken}`)
    // Set without a change event, as when the field still has the focus.
    await page.evaluate(() => { document.getElementById('fields').value = '{"a": 1, "typed": "kept"}' })
    await page.click('#node-editor-back')
    await page.waitForSelector('#node-editor-modal[data-open="false"]', { state: 'attached' })
    await page.evaluate(() => document.getElementById('auto-layout').click())
    check((await page.inputValue('#fields')).includes('"typed": "kept"'), 'Back to canvas dropped what was typed')
    await page.locator('#nodes .graph-node').nth(1).dblclick()
    await page.waitForSelector('#node-editor-modal[data-open="true"]')
    await page.evaluate(() => { document.getElementById('fields').value = '{ not json' })
    await page.click('#node-editor-back')
    await page.waitForFunction(() => document.getElementById('status').dataset.error === 'true')
    const open = await page.evaluate(() => document.getElementById('node-editor-modal').dataset.open)
    check(open === 'true' && await inSight(page, 'status'), `invalid field: editor open=${open}, status in sight=${await inSight(page, 'status')}`)
    const hidden = await page.evaluate(() => [...document.querySelectorAll('#node-editor-modal > details, #node-editor-modal > .agent-panel')].filter(item => item.getClientRects().length).length)
    check(hidden === 0, `${hidden} legacy panel(s) show inside the node editor`)
    await page.context().close()
    return 'menu above the editor; pill at the caret; typed fields kept; invalid field reported'
  })

  await step('editor: a memory node bound to a path can be left, and a node put on a connection of a new workflow saves', async () => {
    const page = await openReview(browser, 'Review memory')
    await page.locator('#nodes .graph-node[data-kind="memory"]').click()
    await page.locator('#nodes .graph-node').first().click()
    const selected = await page.evaluate(() => document.querySelector('.graph-node[aria-pressed="true"]')?.dataset.node)
    check(selected === 'start', `the selection stayed on ${selected}: ${await page.textContent('#status')}`)
    await page.fill('#workflow-name', 'Review memory, renamed')
    const stored = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const memory = (await stored).request().postDataJSON().workflow.nodes.find(node => node.kind === 'memory').memory
    check(JSON.stringify(memory.value_path) === '["reply"]' && !('value' in memory), `the memory node was saved as ${JSON.stringify(memory)}`)
    await page.click('#rail-create')
    await page.waitForFunction(() => document.querySelectorAll('#nodes .graph-node').length === 2)
    await page.locator('#edge-inserts button, #edge-inserts .edge-insert').first().click({ force: true })
    await page.waitForSelector('#edge-insert-popover:not([hidden])')
    check(await page.evaluate(() => document.getElementById('node-drawer').dataset.open !== 'true'), 'the + on a connection also opened the drawer')
    await page.locator('#edge-insert-popover button', { hasText: /Set/ }).first().click()
    await page.waitForFunction(() => document.querySelectorAll('#nodes .graph-node').length === 3)
    const reply = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === '/api/workflows')
    await page.click('#save')
    const saved = await reply
    check(saved.status() === 201, `saving the new workflow answered ${saved.status()}: ${await saved.text()}`)
    await page.context().close()
    return 'path kept; inserted node saved'
  })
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

  await step('agent profile route can be checked from Canvas and Chat without adding a node', async () => {
    const profilePage = await openStudio(browser, config.base, 'profile route')
    try {
      for (const view of ['canvas', 'chat']) {
        await profilePage.locator(`[data-studio-view="${view}"]`).click()
        await profilePage.locator('[data-rail-panel="ai"]').click()
        await explorerTab(profilePage, 'Agents')
        const item = profilePage.locator('.explorer-item[data-tab="agents"][data-id="local-writer"]')
        await item.getByRole('button', { name: 'Check route', exact: true }).click()
        await profilePage.waitForFunction(() => {
          const row = document.querySelector('.explorer-item[data-tab="agents"][data-id="local-writer"]')
          return row?.textContent.includes('Configuration only') && row.textContent.includes('llama-local')
        })
        await profilePage.locator('[data-rail-panel="ai"]').click()
      }
      return 'shared profile route check in both views'
    } finally {
      await profilePage.context().close()
    }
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
  await editorReview(browser)

  await step('checkpoint: confirm a local continuation from the Chat explorer', async () => {
    const resumed = await openStudio(browser, config.base, 'checkpoint')
    try {
      await resumed.locator('[data-studio-view="chat"]').click()
      // Hold the Audit response while switching tabs. It must not replace
      // Checkpoints after its network request finally completes.
      let releaseAudit
      const auditGate = new Promise(resolve => { releaseAudit = resolve })
      const auditPath = /\/api\/audit\?/
      await resumed.route(auditPath, async route => {
        await auditGate
        await route.continue()
      })
      try {
        const requested = resumed.waitForRequest(auditPath)
        await resumed.locator('[data-rail-panel="system"]').click()
        await requested
        await resumed.getByRole('button', { name: 'Checkpoints', exact: true }).click()
        const item = resumed.locator('.explorer-item[data-tab="checkpoints"][data-id="' + config.checkpoint + '"]')
        await item.getByRole('button', { name: 'Handoff', exact: true }).waitFor({ state: 'visible' })
      } finally {
        releaseAudit()
      }
      await resumed.waitForLoadState('networkidle')
      await resumed.unroute(auditPath)
      const item = resumed.locator('.explorer-item[data-tab="checkpoints"][data-id="' + config.checkpoint + '"]')
      check(await item.getByRole('button', { name: 'Handoff', exact: true }).isVisible(), 'late audit replaced checkpoints')
      const admission = resumed.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === '/api/checkpoints/' + config.checkpoint + '/resume')
      await Promise.all([
        (async () => {
          const confirmation = await resumed.waitForEvent('dialog')
          check(confirmation.message().includes('side effects'), 'missing continuation warning')
          await confirmation.accept()
        })(),
        item.getByRole('button', { name: 'Resume', exact: true }).click(),
      ])
      const response = await admission
      check(response.status() === 202, 'continuation not admitted')
      const runId = (await response.json()).run_id
      const run = await resumed.evaluate(async id => {
        for (let turn = 0; turn < 100; turn += 1) {
          const result = await (await fetch('/api/runs/' + id)).json()
          if (['succeeded', 'dead_letter', 'cancelled'].includes(result.state)) return result
          await new Promise(resolve => setTimeout(resolve, 100))
        }
        return { state: 'timeout' }
      }, runId)
      check(run.state === 'succeeded' && run.replay_of === config.checkpointSource && run.resume_after === 'save', 'wrong continuation: ' + run.state)
      check(run.steps.filter(step => step.restored).length === 3, 'restored prefix missing')
      return 'real click, confirmed, restored three steps without running them'
    } finally {
      await resumed.context().close()
    }
  })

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
