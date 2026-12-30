const assert = require('node:assert/strict')
const { setTimeout: delay } = require('node:timers/promises')
const { chromium } = require('playwright')

async function completedRun(request, url) {
  const deadline = Date.now() + 15000
  let run
  do {
    const response = await request.get(url)
    assert.equal(response.status(), 200)
    run = await response.json()
    if (run.state === 'succeeded') return run
    assert.ok(['queued', 'running'].includes(run.state), JSON.stringify(run))
    await delay(30)
  } while (Date.now() < deadline)
  assert.fail(`Run did not finish: ${JSON.stringify(run)}`)
}

async function main() {
  const base = process.env.REDDINGTON_PHASE215_BASE
  const workflowId = process.env.REDDINGTON_PHASE215_WORKFLOW
  const browser = await chromium.launch(process.env.REDDINGTON_TEST_CHROMIUM
    ? { executablePath: process.env.REDDINGTON_TEST_CHROMIUM, args: ['--no-sandbox'] } : {})
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } })
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(base + '/', { waitUntil: 'networkidle' })
    await page.locator('.graph-node[data-node="select"]').dblclick()
    await page.locator('#transform-operation').selectOption('rename')
    await page.getByLabel('Rename mapping JSON').fill('{"order":"picked_order"}')
    await page.locator('#node-editor-back').click()
    const saved = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/workflows' && response.request().method() === 'POST')
    await page.getByRole('button', { name: 'Save revision' }).click()
    const revision = await (await saved).json()
    assert.equal(revision.workflow.id, workflowId)
    const node = revision.workflow.nodes.find(candidate => candidate.id === 'select')
    assert.equal(node.transform.operation, 'rename')
    assert.equal(node.execute_once, true)
    const submitted = await page.request.post(base + '/api/runs', {
      data: { workflow_id: workflowId, input: { items: [{ order: 43 }, { order: 44 }] } }
    })
    assert.equal(submitted.status(), 202)
    const { run_id } = await submitted.json()
    const run = await completedRun(page.request, base + '/api/runs/' + run_id)
    const transformed = run.steps.find(candidate => candidate.node_id === 'select')
    assert.equal(transformed?.state, 'succeeded', JSON.stringify(run))
    const { items } = transformed.output
    assert.equal(items.length, 1)
    assert.equal(items[0].json.picked_order, 43)
    assert.equal(items[0].json.order, undefined)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
