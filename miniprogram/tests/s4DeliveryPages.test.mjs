/**
 * S4 配送分包 8 页：页面级骨架 gate 行为测试 + 静态验收守卫（node --test）。
 *
 * 覆盖：
 * 1) 首次加载骨架（300ms 最短展示 + 8s 超时切 E6）；
 * 2) 失败分支不走 gate.finish() 翻转 loaded（保持 E6，300ms 后仍不翻内容）；
 * 3) 超时后下拉/重试重新进入骨架并恢复；
 * 4) 有缓存内容时静默刷新失败保留内容 + 提示条；
 * 5) 表单页（sign/transfer/reject）无骨架、整页 E6、校验逻辑不变；
 * 6) 静态锚点：三形态骨架/空态文案/状态胶囊作用域/无硬编码色/无「暂无」。
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

const baseRequire = createRequire(import.meta.url)
const ROOT = fileURLToPath(new URL('../', import.meta.url))

function relKey(filePath) {
  return filePath.slice(ROOT.length).replace(/\\/g, '/').replace(/\.ts$/, '')
}

function loadTsModule(filePath, stubs = {}) {
  const key = relKey(filePath)
  if (Object.prototype.hasOwnProperty.call(stubs, key)) return stubs[key]
  const source = readFileSync(filePath, 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
  })
  const module = { exports: {} }
  const requireFn = (specifier) => {
    if (!specifier.startsWith('.')) return baseRequire(specifier)
    const withExt = specifier.endsWith('.ts') ? specifier : `${specifier}.ts`
    const resolved = fileURLToPath(new URL(withExt, pathToFileURL(filePath)))
    return loadTsModule(resolved, stubs)
  }
  new Function('exports', 'require', 'module', outputText)(module.exports, requireFn, module)
  return module.exports
}

const wxState = {
  toast: [],
  modal: [],
  navigateTo: [],
  redirectTo: [],
  reLaunch: [],
  clipboard: [],
  stopPullDown: 0,
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  showModal: (options) => {
    wxState.modal.push(options)
    if (typeof options.success === 'function') options.success({ confirm: true, cancel: false, content: '' })
  },
  navigateTo: (options) => wxState.navigateTo.push(options),
  redirectTo: (options) => wxState.redirectTo.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  navigateBack: () => {},
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  pageScrollTo: () => {},
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: '', reduceMotion: false } })

function resetWxState() {
  wxState.toast = []
  wxState.modal = []
  wxState.navigateTo = []
  wxState.redirectTo = []
  wxState.reLaunch = []
  wxState.clipboard = []
  wxState.stopPullDown = 0
}

function makeRequestStub() {
  return {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: error && error.request_id ? error.request_id : 'req-test',
    }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
    isSessionTerminated: () => false,
    newIdempotencyKey: (prefix) => `${prefix}-key-1`,
  }
}

function makeApi(overrides = {}) {
  const calls = {}
  const base = new Proxy(overrides, {
    get(target, prop) {
      if (typeof prop !== 'string') return undefined
      if (!Object.prototype.hasOwnProperty.call(target, prop)) {
        return async () => {
          throw new Error(`api.${prop} 未设置桩`)
        }
      }
      const fn = target[prop]
      return (...args) => {
        calls[prop] = (calls[prop] || 0) + 1
        return fn(...args)
      }
    },
  })
  return { api: base, calls }
}

function loadPage(relPath, { api, extraStubs = {} }) {
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  const stubs = {
    'utils/api': api,
    'utils/request': makeRequestStub(),
    ...extraStubs,
  }
  loadTsModule(path.join(ROOT, relPath), stubs)
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return page
}

function deferred() {
  let resolve
  let reject
  const promise = new Promise((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

async function flush() {
  for (let i = 0; i < 20; i += 1) await Promise.resolve()
}

function setupTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 0 })
  t.after(() => t.mock.timers.reset())
}

function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

function makeMe(overrides = {}) {
  return {
    user_id: 1,
    identity_id: 1,
    identity_code: 'PS0001',
    identity_kind: 'courier',
    group_name: '配送组',
    permissions: [],
    can_view_cost: false,
    ...overrides,
  }
}

function makeTask(overrides = {}) {
  return {
    task_no: 'SH20261215001',
    order_no: 'XS20261215001',
    status: 'pending_delivery',
    warehouse_name: '深圳仓',
    customer_company: '甲便利店',
    receiver: '张三',
    receiver_phone: '13800000000',
    receiver_address: '科技南路 16 号',
    delivery_area: '南山区 · 科技园',
    expected_slot: 'am',
    box_count: 4,
    estimated_weight_kg: 15,
    distance_km: 4.2,
    eta_minutes: 15,
    receivable_cent: 1000,
    courier_id: 1,
    courier_name: '李四',
    courier_phone: '13800000001',
    abnormal_reason: null,
    version: 1,
    allowed_actions: ['start', 'transfer', 'reject'],
    ...overrides,
  }
}

function makeDetail(overrides = {}) {
  return {
    ...makeTask(),
    recovery_cent: 0,
    collected_cent: 0,
    grab_published_at: null,
    started_at: null,
    signed_at: null,
    items: [{ order_item_id: 11, product_name: '青屿小麦啤酒', spec_text: '500ml×12', unit_name: '箱', qty: 4 }],
    transfers: [
      {
        request_id: 1,
        task_no: 'SH20261215001',
        from_courier_id: 1,
        to_courier_id: 2,
        initiated_by: 'courier',
        status: 'accepted',
        reason: '车辆故障',
        created_at: '2026-12-15T02:00:00Z',
        decided_at: '2026-12-15T02:10:00Z',
      },
      {
        request_id: 2,
        task_no: 'SH20261215001',
        from_courier_id: 2,
        to_courier_id: 1,
        initiated_by: 'staff',
        status: 'accepted',
        reason: '后台派单',
        created_at: '2026-12-15T03:00:00Z',
        decided_at: '2026-12-15T03:00:00Z',
      },
    ],
    sign: null,
    transfer_candidates: [{ courier_id: 2, name: '陈曦' }],
    ...overrides,
  }
}

function makeFees(overrides = {}) {
  return {
    month: '2026-12',
    total_cent: 2400,
    settled_cent: 0,
    items: [
      {
        task_no: 'SH20261215001',
        order_no: 'XS20261215001',
        signed_at: '2026-12-15T06:20:00Z',
        delivery_fee_cent: 2400,
      },
    ],
    ...overrides,
  }
}

// ---------- home ----------

test('home：首次加载失败保持 E6（300ms 后不翻内容），重试重新进入骨架并恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'fail'
  const { api } = makeApi({
    fetchMe: async () => {
      if (mode === 'fail') throw new Error('网络异常')
      return makeMe()
    },
    fetchDeliveryTasks: async () => [makeTask()],
    fetchDeliveryFees: async () => makeFees(),
  })
  const page = loadPage('packages/delivery/pages/home/index.ts', { api })

  page.onShow()
  assert.equal(page.data.skeletonState, 'loading', '首次进入应进入骨架')
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')

  // 300ms 后仍保持 E6：失败分支不得用 gate.finish() 触发 loaded 翻转
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')

  mode = 'ok'
  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'loading', '重试应重新进入骨架')
  assert.equal(page.data.errorMessage, '')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.pendingDelivery, 1)
})

test('home：8s 超时切 E6，下拉重试重新进入骨架并恢复；缓存刷新失败保留内容', async (t) => {
  setupTimers(t)
  resetWxState()
  const first = deferred()
  let calls = 0
  let failAfter = false
  const { api } = makeApi({
    fetchMe: async () => {
      calls += 1
      if (calls === 1) return first.promise
      if (failAfter) throw new Error('网络异常')
      return makeMe()
    },
    fetchDeliveryTasks: async () => [makeTask(), makeTask({ task_no: 'SH2', status: 'delivering' })],
    fetchDeliveryFees: async () => makeFees(),
  })
  const page = loadPage('packages/delivery/pages/home/index.ts', { api })

  page.onShow()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.loaded, false)

  // 超时后迟到响应不落地
  first.resolve(makeMe())
  await flush()
  assert.equal(page.data.loaded, false)

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.pendingDelivery, 1)
  assert.equal(page.data.delivering, 1)
  assert.equal(wxState.stopPullDown, 1)

  // 有缓存时静默刷新失败：保留内容 + 提示，不回到骨架
  failAfter = true
  page.onShow()
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.pendingDelivery, 1)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
})

test('home：非配送员整页 E3，不保留部分内容', async (t) => {
  setupTimers(t)
  resetWxState()
  const { api } = makeApi({
    fetchMe: async () => makeMe({ identity_kind: 'customer' }),
    fetchDeliveryTasks: async () => [makeTask()],
    fetchDeliveryFees: async () => makeFees(),
  })
  const page = loadPage('packages/delivery/pages/home/index.ts', { api })
  page.onShow()
  await flush()
  assert.equal(page.data.notCourier, true)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)
})

// ---------- pool ----------

test('pool：首次加载失败保持 E6，重试重新进入骨架；超时后下拉恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'fail'
  let calls = 0
  const first = deferred()
  const { api } = makeApi({
    fetchDeliveryTasks: async () => {
      calls += 1
      if (mode === 'timeout') return first.promise
      if (mode === 'fail') throw new Error('网络异常')
      return [makeTask()]
    },
  })
  const page = loadPage('packages/delivery/pages/pool/index.ts', { api })

  page.onShow()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.loadError, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false, '失败后 300ms 不得翻内容')

  mode = 'timeout'
  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'loading', '重试应重新进入骨架')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  mode = 'ok'
  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.loadError, '')
})

test('pool：离线错误（status=0）走 E7 顶部条 + 单动作，不混用 E6 文案', async (t) => {
  setupTimers(t)
  resetWxState()
  const offlineError = new Error('网络已断开')
  offlineError.status = 0
  const { api } = makeApi({
    fetchDeliveryTasks: async () => {
      throw offlineError
    },
  })
  const page = loadPage('packages/delivery/pages/pool/index.ts', { api })
  page.onShow()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorKind, 'offline')
  assert.equal(page.data.loadError, '网络已断开')
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)
})

test('pool：有缓存下拉刷新与静默刷新失败保留列表 + 提示条；E1 无跳转按钮', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api } = makeApi({
    fetchDeliveryTasks: async () => {
      if (fail) throw new Error('网络异常')
      return [makeTask()]
    },
  })
  const page = loadPage('packages/delivery/pages/pool/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)

  // 有缓存时下拉刷新：不重新整页骨架
  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.skeletonState, 'done')
  await refresh
  await flush()
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.items.length, 1)
  assert.equal(wxState.stopPullDown, 1)

  // 静默刷新失败：保留列表 + noticeMessage
  fail = true
  page.retry()
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.noticeMessage, '网络异常')
  assert.equal(page.data.loadError, '')
})

// ---------- tasks ----------

test('tasks：首次加载失败保持 E6；超时后下拉重启骨架；Tab 切换骨架与 E2 清空筛选', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'fail'
  let calls = 0
  const first = deferred()
  const { api } = makeApi({
    fetchDeliveryTasks: async (query) => {
      calls += 1
      if (mode === 'fail' && calls === 1) throw new Error('网络异常')
      if (mode === 'timeout' && calls === 2) return first.promise
      if (query.status === 'delivering') return []
      return [makeTask()]
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })

  page.onShow()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)

  mode = 'timeout'
  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  mode = 'ok'
  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].status_text, '待配送')
  assert.equal(page.data.items[0].status_tone, 'delivering')

  // 切到「配送中」无结果：骨架退场后进入 E2（清空筛选条件）
  page.onTab({ currentTarget: { dataset: { tab: 'delivering' } } })
  await flush()
  assert.equal(page.data.activeTab, 'delivering')
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.emptyText, '没有符合条件的任务')

  page.clearFilter()
  await flush()
  assert.equal(page.data.activeTab, 'pending_delivery')
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
})

test('tasks：有缓存静默刷新失败保留列表 + 提示条，不重新骨架', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api } = makeApi({
    fetchDeliveryTasks: async () => {
      if (fail) throw new Error('网络异常')
      return [makeTask()]
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)

  fail = true
  page.onShow()
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
})

// ---------- task/detail ----------

test('task/detail：403 进 E3 原文；加载失败保持 E6，重试恢复；超时后下拉重试', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'forbidden'
  let calls = 0
  const first = deferred()
  const { api } = makeApi({
    fetchCourierTask: async () => {
      calls += 1
      if (mode === 'forbidden') {
        const error = new Error('没有权限执行该操作')
        error.status = 403
        throw error
      }
      if (mode === 'fail') throw new Error('网络异常')
      if (mode === 'timeout') return first.promise
      return makeDetail()
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.detail, null)
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.forbidden, true)

  // 重新加载仍失败 -> E6（不翻内容）
  const page2 = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  mode = 'fail'
  page2.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page2.data.detail, null)
  assert.equal(page2.data.loadError, '网络异常')
  assert.equal(page2.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page2.data.detail, null)

  // 超时 -> 下拉重试重新进入骨架并恢复
  const page3 = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  mode = 'timeout'
  page3.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page3.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page3.data.timedOut, true)
  assert.equal(page3.data.loading, false)

  mode = 'ok'
  const refresh = page3.onPullDownRefresh()
  await flush()
  assert.equal(page3.data.timedOut, false)
  assert.equal(page3.data.skeletonState, 'loading')
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(page3.data.detail.task_no, 'SH20261215001')
  assert.equal(page3.data.detail.status_tone, 'delivering')
  assert.equal(page3.data.skeletonState, 'done')
  assert.equal(page3.data.loading, false)
})

test('task/detail：有缓存时静默刷新失败保留内容 + noticeMessage，不整页报错', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api } = makeApi({
    fetchCourierTask: async () => {
      if (fail) throw new Error('网络异常')
      return makeDetail()
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.detail.task_no, 'SH20261215001')

  fail = true
  page.onShow()
  await flush()
  assert.equal(page.data.detail.task_no, 'SH20261215001', '静默刷新失败保留内容')
  assert.equal(page.data.noticeMessage, '网络异常')
  assert.equal(page.data.loadError, '')
  assert.equal(page.data.skeletonState, 'done')
})

// ---------- fees ----------

test('fees：首次加载失败保持 E6；超时后下拉重试；月份切换重新骨架', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'fail'
  let calls = 0
  const first = deferred()
  const { api } = makeApi({
    fetchDeliveryFees: async (month) => {
      calls += 1
      if (mode === 'fail' && calls === 1) throw new Error('网络异常')
      if (mode === 'timeout' && calls === 2) return first.promise
      return makeFees({ month })
    },
  })
  const page = loadPage('packages/delivery/pages/fees/index.ts', { api })
  page.onLoad()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false, '失败后 300ms 不得翻内容')

  mode = 'timeout'
  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  mode = 'ok'
  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.count, 1)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(wxState.stopPullDown, 1)

  // 切换月份：清空列表并重新进入骨架
  page.onMonthChange({ detail: { value: '2026-11' } })
  assert.equal(page.data.month, '2026-11')
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
})

test('fees：有缓存静默刷新失败保留内容；E1 空态可切换月份', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  let empty = false
  const { api } = makeApi({
    fetchDeliveryFees: async (month) => {
      if (fail) throw new Error('网络异常')
      if (empty) return makeFees({ month, total_cent: 0, items: [] })
      return makeFees({ month })
    },
  })
  const page = loadPage('packages/delivery/pages/fees/index.ts', { api })
  page.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)

  fail = true
  page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')

  fail = false
  empty = true
  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'done', '有缓存空结果刷新不闪骨架')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.count, 0)
})

// ---------- 表单页（sign / transfer / reject） ----------

test('reject：加载失败进整页 E6；空原因校验同时不调用 submit 且不消耗幂等键逻辑', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api, calls } = makeApi({
    fetchCourierTask: async () => {
      if (fail) throw new Error('网络异常')
      return makeDetail()
    },
    rejectTask: async () => ({ task: makeTask({ status: 'pending_delivery' }), return_inbound_no: null }),
  })
  const page = loadPage('packages/delivery/pages/reject/index.ts', { api })

  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.taskStatusText, '待配送')
  assert.equal(page.data.taskStatusTone, 'delivering')

  page.onSubmit()
  await flush()
  assert.equal(page.data.errorMessage, '请填写拒收/异常原因')
  assert.equal(calls.rejectTask || 0, 0)

  fail = true
  page.retry()
  await flush()
  assert.equal(page.data.loadError, '网络异常')
  assert.equal(page.data.loading, false)
})

test('transfer：加载失败进整页 E6；空原因校验不调用提交接口；候选与确认锚点保留', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api, calls } = makeApi({
    fetchCourierTask: async () => {
      if (fail) throw new Error('网络异常')
      return makeDetail()
    },
    fetchIncomingTransfers: async () => [],
    createTransfer: async () => ({ request_id: 1, task_no: 'SH20261215001', from_courier_id: 1, to_courier_id: 2, status: 'pending', reason: '顺路' }),
  })
  const page = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.detailLoaded, true)
  assert.equal(page.data.candidates.length, 1)

  page.onSubmitApply()
  await flush()
  assert.equal(page.data.errorMessage, '请填写转单原因')
  assert.equal(calls.createTransfer || 0, 0)

  fail = true
  page.retry()
  await flush()
  assert.equal(page.data.loadError, '网络异常')
  assert.equal(page.data.detailLoaded, false)
})

test('sign：加载失败进整页 E6；空签收人不调用签收接口；无骨架节点', async (t) => {
  setupTimers(t)
  resetWxState()
  let fail = false
  const { api, calls } = makeApi({
    fetchCourierTask: async () => {
      if (fail) throw new Error('网络异常')
      return makeDetail({ allowed_actions: ['sign'], receivable_cent: 0 })
    },
    fetchSignPreview: async () => ({
      task_no: 'SH20261215001',
      order_no: 'XS20261215001',
      receivable_cent: 0,
      recovery_candidates: [],
      billable_qty: [{ order_item_id: 11, qty: 4, unit_delivery_fee_cent: 200, delivery_fee_configured: true, delivery_fee_cent: 800 }],
      delivery_fee_cent: 800,
    }),
    signTask: async () => ({
      order_no: 'XS20261215001',
      order_status: 'completed',
      recovery_cent: 0,
      actual_collected_cent: 0,
      delivery_fee_cent: 800,
      billable_qty: [{ order_item_id: 11, qty: 4 }],
      shortage_inbound_no: null,
    }),
  })
  const page = loadPage('packages/delivery/pages/sign/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.signerName, '张三')

  page.setData({ signerName: '' })
  await page.onSubmit()
  assert.equal(page.data.errorMessage, '请填写签收人')
  assert.equal(calls.signTask || 0, 0)

  fail = true
  page.retry()
  await flush()
  assert.equal(page.data.loadError, '网络异常')
  assert.equal(page.data.loading, false)
})

// ---------- 静态验收守卫 ----------

test('S4 静态：骨架/空态/状态标签/无硬编码色/无「暂无」/表单无骨架/既有锚点', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')
  const delivery = 'packages/delivery/pages'

  // 5 个骨架页：skeleton-host 三态 + gate 接入 + reduceMotion 挂载
  const skeletonPages = [`${delivery}/home/index`, `${delivery}/pool/index`, `${delivery}/tasks/index`, `${delivery}/task/detail/index`, `${delivery}/fees/index`]
  for (const base of skeletonPages) {
    const wxml = read(`${base}.wxml`)
    const tsSource = read(`${base}.ts`)
    assert.ok(wxml.includes('skeleton-host--loading'), `${base}.wxml 缺 skeleton-host--loading`)
    assert.ok(wxml.includes('skeleton-host--exiting'), `${base}.wxml 缺 skeleton-host--exiting`)
    assert.ok(wxml.includes('skeletonState'), `${base}.wxml 缺 skeletonState 绑定`)
    assert.ok(wxml.includes('reduceMotion'), `${base}.wxml 缺 reduceMotion 挂载`)
    assert.ok(tsSource.includes('skeletonGateFor'), `${base}.ts 未接入 skeletonGateFor`)
    assert.ok(tsSource.includes('timedOut'), `${base}.ts 未接入 8s 超时状态`)
    assert.ok(tsSource.includes('getReduceMotion'), `${base}.ts 未同步 reduceMotion`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(read(`${base}.wxss`)), `${base}.wxss 不应出现硬编码十六进制色`)
  }

  // 3 个表单页：无骨架节点、整页 E6、提交中按钮 loading
  const formPages = [`${delivery}/sign/index`, `${delivery}/transfer/index`, `${delivery}/reject/index`]
  for (const base of formPages) {
    const wxml = read(`${base}.wxml`)
    assert.ok(!wxml.includes('skeleton-host'), `${base}.wxml 表单页不铺骨架`)
    assert.ok(!wxml.includes('skeleton-line'), `${base}.wxml 表单页不铺骨架`)
    assert.ok(!/class="[^"]*\bskeleton\b/.test(wxml), `${base}.wxml 表单页不铺骨架`)
    assert.ok(wxml.includes('内容没加载出来'), `${base}.wxml 缺整页 E6 主文案`)
    assert.ok(wxml.includes('网络正常时重试一次通常能恢复'), `${base}.wxml 缺 E6 辅助文案`)
    assert.ok(wxml.includes('>重新加载<'), `${base}.wxml 缺 E6 主操作`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(read(`${base}.wxss`)), `${base}.wxss 不应出现硬编码十六进制色`)
  }

  // 空态文案与主操作逐字
  const poolWxml = read(`${delivery}/pool/index.wxml`)
  assert.ok(poolWxml.includes('暂时没有可抢订单'))
  assert.ok(poolWxml.includes('下拉刷新，新任务会出现在这里'))
  const poolE1 = poolWxml.slice(poolWxml.indexOf('暂时没有可抢订单'), poolWxml.indexOf('<block wx:elif="{{loaded}}">'))
  assert.ok(!poolE1.includes('empty__action'), 'pool E1 不给跳转按钮')

  const tasksWxml = read(`${delivery}/tasks/index.wxml`)
  const tasksTs = read(`${delivery}/tasks/index.ts`)
  assert.ok(tasksTs.includes('还没有待配送任务'))
  assert.ok(tasksTs.includes('没有符合条件的任务'))
  assert.ok(tasksWxml.includes('清空筛选条件'))
  assert.ok(tasksWxml.includes('去抢单'))
  assert.ok(tasksWxml.includes('bindtap="clearFilter"'))
  assert.ok(tasksWxml.includes('bindtap="goPool"'))

  const detailWxml = read(`${delivery}/task/detail/index.wxml`)
  assert.ok(detailWxml.includes('这单不属于你的配送任务'))
  assert.ok(detailWxml.includes('转单完成后由新配送员负责，可在工作台查看自己的任务'))
  assert.ok(detailWxml.includes('>回到工作台<'))
  assert.ok(detailWxml.includes('route8'))
  assert.ok(detailWxml.includes('route-dot--pick'))
  assert.ok(detailWxml.includes('route-dot--drop'))

  const feesWxml = read(`${delivery}/fees/index.wxml`)
  assert.ok(feesWxml.includes('本月还没有签收单'))
  assert.ok(feesWxml.includes('切换月份'))
  assert.ok(feesWxml.includes('empty-month-picker'))

  const homeWxml = read(`${delivery}/home/index.wxml`)
  assert.ok(homeWxml.includes('当前身份不能接单配送'))
  assert.ok(homeWxml.includes('>回到工作台<'))
  assert.ok(homeWxml.includes('指标'))

  // 状态标签定稿规则：胶囊只挂 .tag--status；纯文字只用 .status-tone--*
  assert.ok(tasksWxml.includes('tag--status status-tone--{{item.status_tone}}'), '我的配送状态胶囊需显式 .tag--status')
  assert.ok(detailWxml.includes('status-tone--{{detail.status_tone}}'), '任务详情状态文字需 .status-tone--*')
  assert.ok(!detailWxml.includes('tag--status'), '任务详情状态为纯文字，不挂 .tag--status')
  const rejectWxml = read(`${delivery}/reject/index.wxml`)
  assert.ok(rejectWxml.includes('status-tone--'), '拒收页状态文字需 .status-tone--*')
  assert.ok(!rejectWxml.includes('tag--status'), '拒收页状态为纯文字，不挂 .tag--status')

  // E6 文案在 5 个骨架页也逐字存在
  for (const base of skeletonPages) {
    const wxml = read(`${base}.wxml`)
    assert.ok(wxml.includes('内容没加载出来'), `${base}.wxml 缺 E6 主文案`)
    assert.ok(wxml.includes('网络正常时重试一次通常能恢复'), `${base}.wxml 缺 E6 辅助文案`)
    assert.ok(wxml.includes('重新加载'), `${base}.wxml 缺 E6 主操作`)
  }

  // 8 页 WXML 无「暂无」类禁用文案
  for (const base of [...skeletonPages, ...formPages]) {
    const wxml = read(`${base}.wxml`)
    assert.ok(!wxml.includes('暂无'), `${base}.wxml 不得出现「暂无」类文案`)
  }

  // E7 文案与单动作（5 个骨架页）：顶部条 + 空态，同屏只保留一个「重新加载」
  for (const base of skeletonPages) {
    const wxml = read(`${base}.wxml`)
    assert.ok(wxml.includes('网络已断开'), `${base}.wxml 缺 E7 主文案`)
    assert.ok(wxml.includes('检查网络后下拉刷新，已加载的内容仍可查看'), `${base}.wxml 缺 E7 辅助文案`)
    assert.ok(!wxml.includes('notice-bar__action" bindtap="retry">重新加载'), `${base}.wxml E7 顶部条不应再有第二个重新加载`)
  }

  // 既有锚点保留（bindtap / 关键字段）
  assert.ok(homeWxml.includes('bindtap="goPool"'))
  assert.ok(homeWxml.includes('bindtap="goTasks"'))
  assert.ok(homeWxml.includes('bindtap="goFees"'))
  assert.ok(homeWxml.includes('bindtap="retry"'))
  assert.ok(poolWxml.includes('data-task-no="{{item.task_no}}"'))
  assert.ok(poolWxml.includes('bindtap="onGrab"'))
  assert.ok(tasksWxml.includes('bindtap="onTab"'))
  assert.ok(tasksWxml.includes('bindtap="onOpen"'))
  assert.ok(detailWxml.includes('bindtap="onStart"'))
  assert.ok(detailWxml.includes('bindtap="goTransfer"'))
  assert.ok(detailWxml.includes('bindtap="goReject"'))
  assert.ok(detailWxml.includes('bindtap="goSign"'))
  assert.ok(detailWxml.includes('交接历史') && detailWxml.includes('等待派单'))

  const signWxml = read(`${delivery}/sign/index.wxml`)
  assert.ok(signWxml.includes("{{submitting ? '提交中…' : '确认签收'}}"))
  assert.ok(signWxml.includes('bindinput="onSignerInput"'))
  assert.ok(signWxml.includes('bindinput="onQtyInput"'))
  assert.ok(signWxml.includes('bindinput="onRecoveryInput"'))
  assert.ok(signWxml.includes('bindinput="onActualInput"'))
  assert.ok(signWxml.includes('bindchange="onPayChannelChange"'))
  assert.ok(signWxml.includes('bindtap="onSubmit"'))
  assert.ok(signWxml.includes('bindtap="goFees"'))
  assert.ok(signWxml.includes('本次计费金额') && signWxml.includes('回收抵扣（仅货到付款）'))

  const transferWxml = read(`${delivery}/transfer/index.wxml`)
  assert.ok(transferWxml.includes("{{submitting ? '提交中…' : '提交转单申请'}}"))
  assert.ok(transferWxml.includes('bindchange="onCandidateChange"'))
  assert.ok(transferWxml.includes('bindinput="onReasonInput"'))
  assert.ok(transferWxml.includes('bindtap="onSubmitApply"'))
  assert.ok(transferWxml.includes('bindtap="onAccept"'))
  assert.ok(transferWxml.includes('bindtap="onReject"'))

  assert.ok(rejectWxml.includes("{{submitting ? '提交中…' : '提交登记'}}"))
  assert.ok(rejectWxml.includes('bindtap="onAction"'))
  assert.ok(rejectWxml.includes('bindinput="onReasonInput"'))
  assert.ok(rejectWxml.includes('bindtap="onSubmit"'))
  assert.ok(rejectWxml.includes('bindtap="goBack"'))
})
