/**
 * 首屏骨架时序守卫（states-spec v1.2）：
 * 1) 最短展示 300ms（数据早到也要显示满 300ms 再退场）；
 * 2) 弱网 800ms 阈值标记 slow，骨架继续保留；
 * 3) 8s 超时切 E6（onTimeout），超时后迟到的 finish 不再排退场；
 * 4) 与 tokens.wxss 的 --skeleton-min-show / --skeleton-max-show 对齐。
 */
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../..')
const SKELETON_TS = path.join(ROOT, 'miniprogram/utils/skeleton.ts')

function loadSkeletonModule() {
  const source = fs.readFileSync(SKELETON_TS, 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
  })
  const module = { exports: {} }
  new Function('exports', 'require', 'module', outputText)(module.exports, () => {
    throw new Error('unexpected require')
  }, module)
  return module.exports
}

function fakeClock() {
  let now = 0
  let nextId = 1
  const tasks = new Map()
  const timers = {
    now: () => now,
    setTimeout: (handler, timeout) => {
      const id = nextId++
      tasks.set(id, { at: now + timeout, handler })
      return id
    },
    clearTimeout: (id) => {
      tasks.delete(id)
    },
  }
  function advance(ms) {
    const target = now + ms
    for (;;) {
      let next = null
      for (const [id, task] of tasks) {
        if (task.at <= target && (next === null || task.at < next.task.at)) {
          next = { id, task }
        }
      }
      if (next === null) break
      tasks.delete(next.id)
      now = next.task.at
      next.task.handler()
    }
    now = target
  }
  return { timers, advance, pending: () => tasks.size }
}

test('骨架最短展示 300ms：数据 100ms 到达也显示满 300ms 再退场', () => {
  const { createSkeletonGate } = loadSkeletonModule()
  const { timers, advance } = fakeClock()
  const states = []
  const gate = createSkeletonGate(
    { onState: (state) => states.push(state), onTimeout: () => assert.fail('不应超时') },
    timers,
  )

  gate.start()
  assert.deepEqual(states, ['loading'])
  advance(100)
  assert.equal(gate.finish(), true)
  advance(39)
  assert.deepEqual(states, ['loading'])
  advance(1)
  assert.deepEqual(states, ['loading', 'exiting'])
  advance(159)
  assert.deepEqual(states, ['loading', 'exiting'])
  advance(1)
  assert.deepEqual(states, ['loading', 'exiting', 'done'])
  assert.equal(gate.isTimedOut(), false)
})

test('弱网 800ms 阈值：未返回时标记 slow 且骨架保持 loading', () => {
  const { createSkeletonGate } = loadSkeletonModule()
  const { timers, advance } = fakeClock()
  let slowCount = 0
  const states = []
  const gate = createSkeletonGate(
    {
      onState: (state) => states.push(state),
      onSlow: () => {
        slowCount += 1
      },
      onTimeout: () => assert.fail('不应超时'),
    },
    timers,
  )

  gate.start()
  advance(799)
  assert.equal(gate.isSlow(), false)
  assert.equal(slowCount, 0)
  advance(1)
  assert.equal(gate.isSlow(), true)
  assert.equal(slowCount, 1)
  assert.deepEqual(states, ['loading'])
  gate.finish()
  advance(160)
  assert.deepEqual(states, ['loading', 'exiting', 'done'])
})

test('8s 超时切 E6：onTimeout 触发且迟到的 finish 不排退场', () => {
  const { createSkeletonGate } = loadSkeletonModule()
  const { timers, advance } = fakeClock()
  const states = []
  let timeouts = 0
  const gate = createSkeletonGate(
    {
      onState: (state) => states.push(state),
      onTimeout: () => {
        timeouts += 1
      },
    },
    timers,
  )

  gate.start()
  advance(7999)
  assert.equal(timeouts, 0)
  advance(1)
  assert.equal(timeouts, 1)
  assert.equal(gate.isTimedOut(), true)
  assert.deepEqual(states, ['loading', 'done'])
  assert.equal(gate.finish(), false)
  advance(1000)
  assert.deepEqual(states, ['loading', 'done'])
})

test('S2 五页已接入 .skeleton-host* 与 skeletonGateFor（骨架时序）', () => {
  const pages = [
    'miniprogram/pages/index/index',
    'miniprogram/pages/cart/index',
    'miniprogram/pages/checkout/index',
    'miniprogram/pages/order/result/index',
    'miniprogram/pages/order/list/index',
  ]
  for (const base of pages) {
    const wxml = fs.readFileSync(path.join(ROOT, `${base}.wxml`), 'utf8')
    const tsSource = fs.readFileSync(path.join(ROOT, `${base}.ts`), 'utf8')
    assert.ok(wxml.includes('skeleton-host--loading'), `${base}.wxml 缺 skeleton-host--loading`)
    assert.ok(wxml.includes('skeleton-host--exiting'), `${base}.wxml 缺 skeleton-host--exiting`)
    assert.ok(wxml.includes('skeletonState'), `${base}.wxml 缺 skeletonState 绑定`)
    assert.ok(tsSource.includes('skeletonGateFor'), `${base}.ts 未接入 skeletonGateFor`)
    assert.ok(tsSource.includes('timedOut'), `${base}.ts 未接入 8s 超时 E6 状态`)
  }
})

test('状态胶囊仅显式 .tag--status：S2 订单列表/结果页启用，S3 三页不被波及', () => {
  const appWxss = fs.readFileSync(path.join(ROOT, 'miniprogram/app.wxss'), 'utf8')
  assert.ok(appWxss.includes('.tag--status {'))
  assert.ok(appWxss.includes('.tag--status.status-tone--pending-payment'))
  const read = (rel) => fs.readFileSync(path.join(ROOT, 'miniprogram', rel), 'utf8')
  assert.ok(read('pages/order/list/index.wxml').includes('tag--status'))
  assert.ok(read('pages/order/result/index.wxml').includes('tag--status'))
  for (const rel of ['pages/order/detail/index.wxml', 'packages/aftersale/pages/home/index.wxml', 'packages/aftersale/pages/detail/index.wxml']) {
    assert.ok(!read(rel).includes('tag--status'), `${rel} 不应被胶囊样式波及`)
  }
})

test('结果页 loading 不覆盖已有订单；首页有缓存内容时静默刷新', () => {
  const resultWxml = fs.readFileSync(path.join(ROOT, 'miniprogram/pages/order/result/index.wxml'), 'utf8')
  assert.ok(resultWxml.includes("wx:if=\"{{loading && !order}}\""))
  const indexTs = fs.readFileSync(path.join(ROOT, 'miniprogram/pages/index/index.ts'), 'utf8')
  assert.ok(indexTs.includes('firstLoad = !this.data.loaded'))
})

test('骨架时序常量与 tokens.wxss 的 --skeleton-min-show / --skeleton-max-show 对齐', () => {
  const { SKELETON_MIN_SHOW_MS, SKELETON_MAX_SHOW_MS, SKELETON_WEAK_NETWORK_MS } = loadSkeletonModule()
  const tokens = fs.readFileSync(path.join(ROOT, 'miniprogram/styles/tokens.wxss'), 'utf8')
  const min = tokens.match(/--skeleton-min-show:\s*(\d+)ms/)
  const max = tokens.match(/--skeleton-max-show:\s*(\d+)ms/)
  assert.equal(Number(min[1]), SKELETON_MIN_SHOW_MS)
  assert.equal(Number(max[1]), SKELETON_MAX_SHOW_MS)
  assert.equal(SKELETON_WEAK_NETWORK_MS, 800)
  assert.ok(tokens.includes('.skeleton-host--loading'))
  assert.ok(tokens.includes('.skeleton-host--exiting'))
})
