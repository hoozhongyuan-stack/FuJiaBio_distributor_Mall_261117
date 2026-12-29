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
  previewImage: [],
  stopPullDown: 0,
  fileBytes: null,
  chooseFiles: [],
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
  previewImage: (options) => wxState.previewImage.push(options),
  chooseImage: (options) => {
    if (typeof options.success === 'function') options.success({ tempFiles: wxState.chooseFiles })
  },
  getFileSystemManager: () => ({
    readFileSync: () => {
      if (wxState.fileBytes instanceof Error) throw wxState.fileBytes
      return wxState.fileBytes
    },
  }),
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
  wxState.previewImage = []
  wxState.stopPullDown = 0
  wxState.fileBytes = null
  wxState.chooseFiles = []
}

function makeRequestStub() {
  let keySeq = 0
  return {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: error && error.request_id ? error.request_id : 'req-test',
    }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
    isSessionTerminated: () => false,
    newIdempotencyKey: (prefix) => {
      keySeq += 1
      return `${prefix}-key-${keySeq}`
    },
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
    courier_fee_cent: 2400,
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
        courier_fee_cent: 2400,
      },
    ],
    ...overrides,
  }
}

function makePage(items, meta = {}) {
  return {
    items,
    meta: { page: 1, page_size: 20, total: items.length, ...meta },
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
    fetchDeliveryTasks: async () => makePage([makeTask()]),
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
    fetchDeliveryTasks: async () => makePage([makeTask(), makeTask({ task_no: 'SH2', status: 'delivering' })]),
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
    fetchDeliveryTasks: async () => makePage([makeTask()]),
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
      return makePage([makeTask()])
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
      return makePage([makeTask()])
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
      if (query.status === 'delivering') return makePage([])
      return makePage([makeTask()])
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
      return makePage([makeTask()])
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

// ---------- fees 试算器行为级测试 ----------

test('fees 试算器行为：首次预填 30 单与均值结果', async (t) => {
  setupTimers(t)
  resetWxState()
  const { api } = makeApi({
    fetchDeliveryFees: async () => makeFees({
      items: [
        { task_no: 'T1', order_no: 'O1', signed_at: '2026-12-15T06:20:00Z', courier_fee_cent: 2000 },
        { task_no: 'T2', order_no: 'O2', signed_at: '2026-12-15T07:20:00Z', courier_fee_cent: 3000 },
      ],
    }),
  })
  const page = loadPage('packages/delivery/pages/fees/index.ts', { api })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  // 均值 = (2000+3000)/2/100 = 25.00 元
  assert.equal(page.data.calculatorOrders, '30', '首次预填 30 单')
  assert.equal(page.data.calculatorFeePerOrder, '25.00', '均值 25.00 元/单')
  assert.equal(page.data.calculatorResult, '¥750.00', '结果 = 30 × 25.00 = ¥750.00')
  assert.equal(page.data.calculatorDirty, false, '首次预置 dirty=false')
})

test('fees 试算器行为：编辑后下拉刷新保留输入与结果、只更新列表与 hint', async (t) => {
  setupTimers(t)
  resetWxState()
  let callCount = 0
  const { api } = makeApi({
    fetchDeliveryFees: async () => {
      callCount += 1
      if (callCount === 1) {
        return makeFees({
          items: [
            { task_no: 'T1', order_no: 'O1', signed_at: '2026-12-15T06:20:00Z', courier_fee_cent: 2000 },
          ],
        })
      }
      // 第二次返回不同均值
      return makeFees({
        items: [
          { task_no: 'T1', order_no: 'O1', signed_at: '2026-12-15T06:20:00Z', courier_fee_cent: 2000 },
          { task_no: 'T2', order_no: 'O2', signed_at: '2026-12-15T07:20:00Z', courier_fee_cent: 4000 },
        ],
      })
    },
  })
  const page = loadPage('packages/delivery/pages/fees/index.ts', { api })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  // 首次：均值 20.00，30 单 → ¥600.00
  assert.equal(page.data.calculatorFeePerOrder, '20.00')
  assert.equal(page.data.calculatorResult, '¥600.00')
  // 用户编辑：单量改 50，费率改 15.00
  page.onCalculatorOrdersInput({ detail: { value: '50' } })
  page.onCalculatorFeeInput({ detail: { value: '15.00' } })
  assert.equal(page.data.calculatorDirty, true, '编辑后 dirty=true')
  assert.equal(page.data.calculatorResult, '¥750.00', '50 × 15.00 = ¥750.00')
  // 下拉刷新：列表更新但输入/结果不变
  await page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.calculatorOrders, '50', '刷新后单量保留 50')
  assert.equal(page.data.calculatorFeePerOrder, '15.00', '刷新后费率保留 15.00')
  assert.equal(page.data.calculatorResult, '¥750.00', '刷新后结果保留 ¥750.00')
  assert.equal(page.data.items.length, 2, '列表已更新为 2 条')
  assert.ok(page.data.calculatorHint.includes('2 笔'), 'hint 更新为新均值口径')
})

test('fees 试算器行为：切月重置并重新预填', async (t) => {
  setupTimers(t)
  resetWxState()
  const { api } = makeApi({
    fetchDeliveryFees: async (month) => makeFees({
      month,
      items: [
        { task_no: 'T1', order_no: 'O1', signed_at: '2026-12-15T06:20:00Z', courier_fee_cent: 2000 },
      ],
    }),
  })
  const page = loadPage('packages/delivery/pages/fees/index.ts', { api })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.calculatorFeePerOrder, '20.00')
  // 用户编辑
  page.onCalculatorFeeInput({ detail: { value: '15.00' } })
  assert.equal(page.data.calculatorDirty, true)
  // 切月：重置 dirty + 输入
  page.onMonthChange({ detail: { value: '2026-11' } })
  assert.equal(page.data.calculatorDirty, false, '切月重置 dirty=false')
  assert.equal(page.data.calculatorFeePerOrder, '', '切月清空费率输入')
  await flush()
  tickSkeletonExit(t)
  // 重新预填（新月份均值仍 20.00）
  assert.equal(page.data.calculatorFeePerOrder, '20.00', '切月后重新预填')
  assert.equal(page.data.calculatorOrders, '30', '切月后重新预填 30 单')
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
      billable_qty: [{ order_item_id: 11, qty: 4 }],
      courier_fee_cent: 800,
    }),
    signTask: async () => ({
      order_no: 'XS20261215001',
      order_status: 'completed',
      recovery_cent: 0,
      actual_collected_cent: 0,
      courier_fee_cent: 800,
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

// ---------- 返工：前端筛选/排序/搜索、凭证上传、骨架自适应与存活变异断言 ----------

test('pool：仓库筛选、4 种排序、关键词搜索、可抢单计数行均前端完成', async (t) => {
  setupTimers(t)
  resetWxState()
  const poolTasks = [
    makeTask({ task_no: 'SH-A', customer_company: '甲便利店', warehouse_name: '深圳仓', distance_km: 8, eta_minutes: 20, courier_fee_cent: 3000, expected_slot: 'pm' }),
    makeTask({ task_no: 'SH-B', customer_company: '乙超市', warehouse_name: '东莞仓', distance_km: 2, eta_minutes: 30, courier_fee_cent: 5000, expected_slot: 'am' }),
    makeTask({ task_no: 'SH-C', customer_company: '丙商行', warehouse_name: '深圳仓', distance_km: null, eta_minutes: 10, courier_fee_cent: null, expected_slot: 'am' }),
  ]
  const { api } = makeApi({ fetchDeliveryTasks: async () => makePage(poolTasks) })
  const page = loadPage('packages/delivery/pages/pool/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 3)
  assert.equal(page.data.allItems.length, 3)
  assert.deepEqual(page.data.warehouseOptions, ['全部仓库', '深圳仓', '东莞仓'])
  assert.equal(page.data.items[0].courier_fee_text, '¥30.00')
  assert.equal(page.data.items[1].courier_fee_text, '¥50.00')
  assert.equal(page.data.items[2].courier_fee_text, '—')

  // 4 种排序：综合 / 距离近 / 配送费高 / 送达早（空值排最后）
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-A', 'SH-B', 'SH-C'])
  page.onSortTap({ currentTarget: { dataset: { index: 1 } } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-B', 'SH-A', 'SH-C'])
  page.onSortTap({ currentTarget: { dataset: { index: 2 } } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-B', 'SH-A', 'SH-C'])
  page.onSortTap({ currentTarget: { dataset: { index: 3 } } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-C', 'SH-B', 'SH-A'])

  // 仓库筛选
  page.onSortTap({ currentTarget: { dataset: { index: 0 } } })
  page.onWarehouseChange({ detail: { value: '1' } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-A', 'SH-C'])

  // 关键词搜索（门店/任务号/地址）
  page.clearFilter()
  page.onKeywordInput({ detail: { value: '丙商行' } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-C'])
  page.onKeywordInput({ detail: { value: '不存在' } })
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.allItems.length, 3, '筛选无结果但可抢总单数仍保留')
  page.clearFilter()
  assert.equal(page.data.keyword, '')
  assert.equal(page.data.warehouseIndex, 0)
  assert.equal(page.data.sortIndex, 0)
  assert.equal(page.data.items.length, 3)
  assert.equal(page.data.showFee, true)
  assert.deepEqual(page.data.sortOptions.map((item) => item.label), ['综合', '距离近', '配送费高', '送达早'])
})

test('费用全为 null 时：pool 隐藏预估配送费与「配送费高」排序；tasks/detail 隐藏费用行', async (t) => {
  setupTimers(t)
  resetWxState()
  const noFeeTasks = [
    makeTask({ task_no: 'SH-NF1', courier_fee_cent: null }),
    makeTask({ task_no: 'SH-NF2', courier_fee_cent: null }),
  ]
  const pool = loadPage('packages/delivery/pages/pool/index.ts', {
    api: makeApi({ fetchDeliveryTasks: async () => makePage(noFeeTasks) }).api,
  })
  pool.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(pool.data.loaded, true)
  assert.equal(pool.data.showFee, false)
  assert.deepEqual(pool.data.sortOptions.map((item) => item.label), ['综合', '距离近', '送达早'])
  assert.equal(pool.data.items.length, 2)

  const tasks = loadPage('packages/delivery/pages/tasks/index.ts', {
    api: makeApi({ fetchDeliveryTasks: async () => makePage(noFeeTasks) }).api,
  })
  tasks.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(tasks.data.showFee, false)
  assert.equal(tasks.data.items.length, 2)

  // 空数据时也不留「配送费高」无效排序
  const emptyPool = loadPage('packages/delivery/pages/pool/index.ts', {
    api: makeApi({ fetchDeliveryTasks: async () => makePage([]) }).api,
  })
  emptyPool.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(emptyPool.data.showFee, false)
  assert.deepEqual(emptyPool.data.sortOptions.map((item) => item.label), ['综合', '距离近', '送达早'])
})

test('tasks：关键词搜索前端过滤；切 Tab 序号守卫防止旧响应覆盖新 Tab', async (t) => {
  setupTimers(t)
  resetWxState()
  const first = deferred()
  let calls = 0
  const { api } = makeApi({
    fetchDeliveryTasks: async (query) => {
      calls += 1
      if (calls === 1) return first.promise
      if (query.status === 'delivering') {
        return makePage([makeTask({ task_no: 'SH-NEW', status: 'delivering', customer_company: '乙超市' })])
      }
      return makePage([makeTask({ task_no: 'SH-P', customer_company: '甲便利店' })])
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })
  page.onShow()
  await flush()
  page.onTab({ currentTarget: { dataset: { tab: 'delivering' } } })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.activeTab, 'delivering')
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items[0].task_no, 'SH-NEW')

  // 旧 Tab 的迟到响应不得覆盖当前 Tab
  first.resolve(makePage([makeTask({ task_no: 'SH-OLD', status: 'pending_delivery' })]))
  await flush()
  await flush()
  assert.equal(page.data.activeTab, 'delivering')
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].task_no, 'SH-NEW')

  // 关键词搜索在已加载数据上过滤；clearFilter 清关键词并回到待配送
  page.onKeywordInput({ detail: { value: '乙超市' } })
  assert.equal(page.data.items.length, 1)
  page.onKeywordInput({ detail: { value: '不存在' } })
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.allItems.length, 1)
  page.clearFilter()
  assert.equal(page.data.keyword, '')
  assert.equal(page.data.activeTab, 'pending_delivery')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items[0].task_no, 'SH-P')
})

test('tasks：异常 Tab 请求带 abnormal_only=true，其它 Tab 不带参；前端如实渲染后端返回并按 meta 分页/总数', async (t) => {
  setupTimers(t)
  resetWxState()
  const seenQueries = []
  // 桩只代表「后端返回了什么」：前端不假定后端已按 abnormal_reason 过滤，
  // 「已签收异常单不出现」由后端用例保证；前端职责是如实渲染 items 并采用 meta.total。
  const { api } = makeApi({
    fetchDeliveryTasks: async (query) => {
      seenQueries.push({ ...query })
      if (query.abnormal_only === true) {
        // 异常 Tab：后端返回 2 条 items，但 meta.total=3（分页总数口径）——
        // 证明前端 total/hasMore 取自 meta 而非 items.length，且不二次过滤 abnormal_reason。
        return makePage(
          [
            makeTask({ task_no: 'SH-ABN-A', status: 'delivering', abnormal_reason: '客户拒收' }),
            makeTask({ task_no: 'SH-ABN-B', status: 'delivering', abnormal_reason: '地址有误' }),
          ],
          { total: 3 },
        )
      }
      if (query.status === 'completed') {
        return makePage([makeTask({ task_no: 'SH-DONE', status: 'completed', abnormal_reason: null })])
      }
      return makePage([makeTask({ task_no: 'SH-OK', status: 'pending_delivery' })])
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })

  // 默认「待配送」：不得携带 abnormal_only
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(seenQueries.length, 1)
  assert.equal(seenQueries[0].abnormal_only, undefined, '待配送 Tab 不得传 abnormal_only')
  assert.equal(seenQueries[0].status, 'pending_delivery')

  // 切到「异常」：请求必须带 abnormal_only=true，且不得再带 status
  page.onTab({ currentTarget: { dataset: { tab: 'abnormal' } } })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.activeTab, 'abnormal')
  assert.equal(seenQueries[seenQueries.length - 1].abnormal_only, true, '异常 Tab 必须传 abnormal_only=true')
  assert.equal(seenQueries[seenQueries.length - 1].status, undefined, '异常 Tab 不得再带 status')
  // 前端如实渲染后端返回的全部 items（不按 abnormal_reason 二次过滤）
  assert.equal(page.data.items.length, 2)
  assert.deepEqual(page.data.items.map((i) => i.task_no), ['SH-ABN-A', 'SH-ABN-B'])
  // 分页/总数采用后端 meta：total=3 而非 items.length=2，hasMore 按 meta(page*page_size<total) 计算
  assert.equal(page.data.total, 3, 'total 应取后端 meta.total')
  assert.equal(page.data.page, 1)
  assert.equal(page.data.hasMore, false, '1*20 < 3 为 false，hasMore 由 meta 推导而非 items.length')

  // 切到「已签收」：不带 abnormal_only，由后端按 status=completed 过滤
  page.onTab({ currentTarget: { dataset: { tab: 'completed' } } })
  await flush()
  tickSkeletonExit(t)
  assert.equal(seenQueries[seenQueries.length - 1].abnormal_only, undefined, '已签收 Tab 不得传 abnormal_only')
  assert.equal(seenQueries[seenQueries.length - 1].status, 'completed')
})

test('task/detail：每次 load 重置 forbidden；交接历史骨架条数随真实条数；预估配送费映射', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'forbidden'
  let detailPayload = makeDetail({ transfers: [] })
  const { api } = makeApi({
    fetchCourierTask: async () => {
      if (mode === 'forbidden') {
        const error = new Error('没有权限执行该操作')
        error.status = 403
        throw error
      }
      return detailPayload
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.forbidden, true)

  // 每次 load 开始即重置 forbidden，重试成功不再停留在 E3
  mode = 'ok'
  page.retry()
  assert.equal(page.data.forbidden, false, 'load 开始必须重置 forbidden')
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.forbidden, false)
  assert.equal(page.data.detail.task_no, 'SH20261215001')
  assert.equal(page.data.detail.courier_fee_text, '¥24.00')
  assert.equal(page.data.detail.show_fee, true)
  assert.deepEqual(page.data.historySkeletonRows, [], '0 条交接历史对应单行骨架（数组）')

  // 1 条 / ≥2 条：data 里生成数组，≥2 条时骨架数组非空
  const one = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  detailPayload = makeDetail({ transfers: makeDetail().transfers.slice(0, 1) })
  one.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(one.data.historySkeletonRows, [1])

  const two = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  detailPayload = makeDetail()
  two.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.ok(Array.isArray(two.data.historySkeletonRows))
  assert.equal(two.data.historySkeletonRows.length, 2, '≥2 条历史骨架数组非空')
  assert.deepEqual(two.data.historySkeletonRows, [1, 2])

  // 预估配送费字段缺失（R12 成本不可见）时隐藏费用行，文本回退「—」
  const hidden = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  detailPayload = makeDetail({ courier_fee_cent: null, transfers: [] })
  hidden.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(hidden.data.detail.courier_fee_text, '—')
  assert.equal(hidden.data.detail.show_fee, false)
  assert.equal(hidden.data.showFee, false)
  assert.deepEqual(hidden.data.historySkeletonRows, [])
})

test('task/detail：撤回转单仅本人 pending 申请可见；成功调用 rejectTransfer 并刷新详情', async (t) => {
  setupTimers(t)
  resetWxState()
  let withdrawn = false
  let fetchCalls = 0
  const { api, calls } = makeApi({
    fetchCourierTask: async () => {
      fetchCalls += 1
      // 撤回后后端把该行置 withdrawn，模拟详情刷新后的响应。
      const transfers = [
        {
          request_id: 7,
          task_no: 'SH20261215001',
          from_courier_id: 1,
          to_courier_id: 2,
          initiated_by: 'courier',
          status: withdrawn ? 'withdrawn' : 'pending',
          reason: '临时有事',
          created_at: '2026-12-15T02:00:00Z',
          decided_at: withdrawn ? '2026-12-15T02:10:00Z' : null,
        },
        {
          request_id: 8,
          task_no: 'SH20261215001',
          from_courier_id: 2,
          to_courier_id: 1,
          initiated_by: 'staff',
          status: 'accepted',
          reason: '后台派单',
          created_at: '2026-12-15T03:00:00Z',
          decided_at: '2026-12-15T03:00:00Z',
        },
      ]
      return makeDetail({ transfers })
    },
    rejectTransfer: async (requestId, key) => {
      withdrawn = true
      return { request_id: requestId, task_no: 'SH20261215001', from_courier_id: 1, to_courier_id: 2, status: 'withdrawn', reason: '临时有事', key }
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)

  // courier_id=1（makeTask 默认），故 request_id=7 本人发起 pending 可见撤回入口；
  // request_id=8 是别人发起/已终态，不展示撤回入口。
  assert.equal(page.data.detail.transfers[0].can_withdraw, true, '本人发起的 pending 申请应可撤回')
  assert.equal(page.data.detail.transfers[1].can_withdraw, false, '非本人/终态申请不应有撤回入口')

  // 重复点击只发一次请求（withdrawingRequestId 守卫）。
  page.onWithdrawTransfer({ currentTarget: { dataset: { requestId: 7 } } })
  page.onWithdrawTransfer({ currentTarget: { dataset: { requestId: 7 } } })
  await flush()
  assert.equal(calls.rejectTransfer || 0, 1, '重复点击撤回转单只应发一次请求')
  assert.equal(page.data.withdrawingRequestId, 0, '撤回成功后应复位撤回态')
  assert.equal(page.data.withdrawKey, '', '撤回成功后应清空幂等键')
  assert.equal(wxState.toast.at(-1).title, '已撤回转单')
  assert.ok(fetchCalls >= 2, '撤回成功后应重新拉取任务详情')
  assert.equal(page.data.detail.transfers[0].can_withdraw, false, '刷新后 pending 已变 withdrawn，撤回入口消失')
})

test('task/detail：撤回转单 409 读顶层 current_status/allowed_actions 并刷新；403 页面提示不登出', async (t) => {
  setupTimers(t)
  resetWxState()
  let mode = 'conflict'
  const { api, calls } = makeApi({
    fetchCourierTask: async () =>
      makeDetail({
        transfers: [
          {
            request_id: 7,
            task_no: 'SH20261215001',
            from_courier_id: 1,
            to_courier_id: 2,
            initiated_by: 'courier',
            status: 'pending',
            reason: '临时有事',
            created_at: '2026-12-15T02:00:00Z',
            decided_at: null,
          },
        ],
      }),
    rejectTransfer: async () => {
      if (mode === 'conflict') {
        const error = new Error('转单已被处理')
        error.status = 409
        error.current_status = 'delivering'
        error.allowed_actions = ['sign', 'transfer']
        throw error
      }
      const error = new Error('无权撤回该转单')
      error.status = 403
      throw error
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)

  await page.onWithdrawTransfer({ currentTarget: { dataset: { requestId: 7 } } })
  assert.equal(calls.rejectTransfer || 0, 1)
  assert.equal(page.data.withdrawingRequestId, 0)
  // 409 后 load() 成功会清 errorMessage，但 toast 文案与撤回态复位是稳定断言
  assert.equal(wxState.toast.at(-1).title, '任务状态已变为「配送中」')

  mode = 'forbidden'
  await page.onWithdrawTransfer({ currentTarget: { dataset: { requestId: 7 } } })
  assert.equal(page.data.errorMessage, '无权撤回该转单')
  assert.equal(page.data.withdrawingRequestId, 0, '403 后复位撤回态')
})

test('task/detail：本人 pending 转出期间隐藏底部「转单」入口，撤回入口保留；撤回后转单入口恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  let withdrawn = false
  const { api } = makeApi({
    fetchCourierTask: async () =>
      makeDetail({
        actions: ['transfer'],
        transfers: [
          {
            request_id: 7,
            task_no: 'SH20261215001',
            from_courier_id: 1,
            to_courier_id: 2,
            initiated_by: 'courier',
            status: withdrawn ? 'withdrawn' : 'pending',
            reason: '临时有事',
            created_at: '2026-12-15T02:00:00Z',
            decided_at: withdrawn ? '2026-12-15T02:10:00Z' : null,
          },
        ],
      }),
    rejectTransfer: async () => {
      withdrawn = true
      return { request_id: 7, task_no: 'SH20261215001', from_courier_id: 1, to_courier_id: 2, status: 'withdrawn', reason: '临时有事', key: 'k' }
    },
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)

  // 本人 pending：actions 含 transfer 但 can_transfer 应为 false（隐藏底部入口，避免必吃 409）
  assert.equal(page.data.detail.can_transfer, false, '本人 pending 转出期间应隐藏底部「转单」入口')
  assert.equal(page.data.detail.transfers[0].can_withdraw, true, '撤回入口应保留')

  // 撤回后转 pending → withdrawn，底部「转单」入口恢复
  await page.onWithdrawTransfer({ currentTarget: { dataset: { requestId: 7 } } })
  await flush()
  assert.equal(page.data.detail.can_transfer, true, '撤回后无 pending 申请，底部「转单」入口应恢复')
  assert.equal(page.data.detail.transfers[0].can_withdraw, false, '已撤回，行内撤回入口消失')
})

test('task/detail：can_withdraw 动态断言——非本人发起的 pending 为 false（即便 from_courier_id 不等于当前责任人）', async (t) => {
  setupTimers(t)
  resetWxState()
  // from_courier_id=99 不等于当前责任人（makeTask 默认 courier_id=1）
  const { api } = makeApi({
    fetchCourierTask: async () =>
      makeDetail({
        actions: ['transfer'],
        transfers: [
          {
            request_id: 9,
            task_no: 'SH20261215001',
            from_courier_id: 99,
            to_courier_id: 1,
            initiated_by: 'staff',
            status: 'pending',
            reason: '后台强制指派',
            created_at: '2026-12-15T02:00:00Z',
            decided_at: null,
          },
        ],
      }),
  })
  const page = loadPage('packages/delivery/pages/task/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)

  // 非本人发起的 pending：can_withdraw=false；但底部 can_transfer 不受影响（不是本人 pending）
  assert.equal(page.data.detail.transfers[0].can_withdraw, false, '非本人发起的 pending 不应有撤回入口')
  assert.equal(page.data.detail.can_transfer, true, '非本人 pending 不影响底部转单入口')
})

test('迟到响应不写数据：pool / tasks / task/detail / fees 超时后 resolve 旧请求不改状态', async (t) => {
  setupTimers(t)

  // pool
  resetWxState()
  const poolDeferred = deferred()
  const pool = loadPage('packages/delivery/pages/pool/index.ts', {
    api: makeApi({ fetchDeliveryTasks: () => poolDeferred.promise }).api,
  })
  pool.onShow()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  poolDeferred.resolve(makePage([makeTask()]))
  await flush()
  assert.equal(pool.data.timedOut, true)
  assert.equal(pool.data.allItems.length, 0)
  assert.equal(pool.data.items.length, 0)

  // tasks
  resetWxState()
  const tasksDeferred = deferred()
  const tasks = loadPage('packages/delivery/pages/tasks/index.ts', {
    api: makeApi({ fetchDeliveryTasks: () => tasksDeferred.promise }).api,
  })
  tasks.onShow()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  tasksDeferred.resolve(makePage([makeTask()]))
  await flush()
  assert.equal(tasks.data.timedOut, true)
  assert.equal(tasks.data.allItems.length, 0)
  assert.equal(tasks.data.items.length, 0)

  // task/detail
  resetWxState()
  const detailDeferred = deferred()
  const detail = loadPage('packages/delivery/pages/task/detail/index.ts', {
    api: makeApi({ fetchCourierTask: () => detailDeferred.promise }).api,
  })
  detail.onLoad({ task_no: 'SH20261215001' })
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  detailDeferred.resolve(makeDetail())
  await flush()
  assert.equal(detail.data.timedOut, true)
  assert.equal(detail.data.detail, null)
  assert.deepEqual(detail.data.historySkeletonRows, [])

  // fees
  resetWxState()
  const feesDeferred = deferred()
  const fees = loadPage('packages/delivery/pages/fees/index.ts', {
    api: makeApi({ fetchDeliveryFees: () => feesDeferred.promise }).api,
  })
  fees.onLoad()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  feesDeferred.resolve(makeFees())
  await flush()
  assert.equal(fees.data.timedOut, true)
  assert.equal(fees.data.items.length, 0)
  assert.equal(fees.data.count, 0)
})

test('骨架失败分支走 gate.cancel 而非 finish：skeletonState 立即 done，不进入 exiting', async (t) => {
  setupTimers(t)
  resetWxState()
  const { api } = makeApi({
    fetchDeliveryTasks: async () => {
      throw new Error('网络异常')
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })
  page.onShow()
  await flush()
  assert.equal(page.data.skeletonState, 'done', '失败应直接 cancel 到 done')
  assert.equal(page.data.loading, false)
  assert.equal(page.data.loaded, false)
  t.mock.timers.tick(140)
  assert.equal(page.data.skeletonState, 'done', 'finish 才会先进入 exiting')
  assert.equal(page.data.loaded, false)
})

test('sign：签收凭证上传失败保留幂等键重试，成功后预览/移除并提交 proof_file_id', async (t) => {
  setupTimers(t)
  resetWxState()
  const uploads = []
  let signCall = null
  const { api } = makeApi({
    fetchCourierTask: async () =>
      makeDetail({
        allowed_actions: ['sign'],
        receivable_cent: 0,
        items: [{ order_item_id: 11, product_name: '青屿小麦啤酒', spec_text: '500ml×12', unit_name: '箱', qty: 4 }],
      }),
    fetchSignPreview: async () => ({
      task_no: 'SH20261215001',
      order_no: 'XS20261215001',
      receivable_cent: 0,
      recovery_candidates: [],
      billable_qty: [
        { order_item_id: 11, qty: 4 },
      ],
      courier_fee_cent: 800,
    }),
    uploadProofFile: async (raw, mime, key) => {
      uploads.push({ mime, key })
      if (uploads.length === 1) {
        const error = new Error('上传失败')
        error.request_id = 'req-proof'
        throw error
      }
      return { id: 77, mime, size_bytes: raw.byteLength, sha256: 'x', visibility: 'private', created_by: 1 }
    },
    signTask: async (taskNo, input, key) => {
      signCall = { taskNo, input, key }
      return {
        order_no: 'XS20261215001',
        order_status: 'completed',
        recovery_cent: 0,
        actual_collected_cent: 0,
        courier_fee_cent: 800,
        billable_qty: [{ order_item_id: 11, qty: 4 }],
        shortage_inbound_no: null,
      }
    },
  })
  const page = loadPage('packages/delivery/pages/sign/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.items.length, 1)

  // 上传失败：保留凭证路径与幂等键，展示错误
  wxState.fileBytes = new Uint8Array([0xff, 0xd8, 0xff, 0x00]).buffer
  wxState.chooseFiles = [{ path: '/tmp/proof.jpg' }]
  page.onChooseProof()
  await flush()
  const retryKey = page.data.proofKey
  assert.ok(retryKey !== '')
  assert.equal(page.data.proofFileId, null)
  assert.equal(page.data.proofPath, '/tmp/proof.jpg')
  assert.equal(page.data.proofError, '上传失败')

  // proofPath 有值且 proofFileId === null（上传未成功）时禁用提交
  page.setData({ signerName: '张三' })
  await page.onSubmit()
  assert.equal(signCall, null, '凭证上传未成功时不得提交签收')
  assert.ok(page.data.errorMessage.includes('签收凭证'))

  // 重试复用同一把键并成功
  page.onRetryProof()
  await flush()
  assert.equal(uploads.length, 2)
  assert.equal(uploads[1].key, retryKey, '同一张图重试必须复用同一把幂等键')
  assert.equal(uploads[1].mime, 'image/jpeg')
  assert.equal(page.data.proofFileId, 77)
  assert.equal(page.data.proofError, '')
  assert.equal(page.data.proofKey, '')

  // 预览
  page.onPreviewProof()
  assert.deepEqual(wxState.previewImage.at(-1).urls, ['/tmp/proof.jpg'])

  // 上传成功后提交携带 proof_file_id
  page.setData({ signerName: '张三' })
  await page.onSubmit()
  assert.ok(signCall !== null)
  assert.equal(signCall.input.proof_file_id, 77)

  // 移除
  page.result = null
  page.setData({ result: null })
  page.onRemoveProof()
  assert.equal(page.data.proofFileId, null)
  assert.equal(page.data.proofPath, '')
  assert.equal(page.data.proofKey, '')
})

test('transfer：待确认失败用内联错误框不遮表单；详情失败 E6，离线 E7', async (t) => {
  setupTimers(t)
  resetWxState()
  let detailMode = 'ok'
  let incomingFail = false
  const { api } = makeApi({
    fetchCourierTask: async () => {
      if (detailMode === 'offline') {
        const error = new Error('网络已断开')
        error.status = 0
        throw error
      }
      if (detailMode === 'failed') throw new Error('网络异常')
      return makeDetail()
    },
    fetchIncomingTransfers: async () => {
      if (incomingFail) throw new Error('网络异常')
      return []
    },
  })
  const page = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(page.data.detailLoaded, true)
  assert.equal(page.data.incomingLoaded, true)

  // 待确认列表失败：内联 errorMessage，loadError 为空（不整页 E6 遮住表单）
  incomingFail = true
  page.retry()
  await flush()
  assert.equal(page.data.loadError, '')
  assert.equal(page.data.detailLoaded, true)
  assert.equal(page.data.incomingLoaded, false)
  assert.equal(page.data.errorMessage, '网络异常')

  // 详情失败：有网 E6；断网 E7
  const failed = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  detailMode = 'failed'
  incomingFail = false
  failed.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(failed.data.loadError, '网络异常')
  assert.equal(failed.data.errorKind, 'failed')

  const offline = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  detailMode = 'offline'
  offline.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(offline.data.loadError, '网络已断开')
  assert.equal(offline.data.errorKind, 'offline')
})

// ---------- transfer 门控行为级测试 ----------

function makePendingTransfer(overrides = {}) {
  return {
    request_id: 10,
    task_no: 'SH20261215001',
    from_courier_id: 1,
    to_courier_id: 2,
    initiated_by: 'courier',
    status: 'pending',
    reason: '车辆故障',
    created_at: '2026-12-15T02:00:00Z',
    decided_at: null,
    ...overrides,
  }
}

function makeTransferDetail(overrides = {}) {
  const { transfers, ...rest } = overrides
  return makeDetail({
    transfers: transfers === undefined ? [makePendingTransfer()] : transfers,
    ...rest,
  })
}

async function loadTransferPage(detail) {
  const { api } = makeApi({
    fetchCourierTask: async () => detail,
    fetchIncomingTransfers: async () => [],
  })
  const page = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  return page
}

test('transfer 门控行为：completed + 本人 pending → stale + 去撤回', async (t) => {
  setupTimers(t)
  resetWxState()
  // completed 终态 + 本人 pending（from_courier_id=1 = courier_id=1）
  const detail = makeTransferDetail({ status: 'completed' })
  const page = await loadTransferPage(detail)
  assert.equal(page.data.blockType, 'stale', 'completed + 本人 pending → stale')
  assert.equal(page.data.exitKind, 'back', 'stale → back 出口')
  assert.equal(page.data.canTransfer, false)
})

test('transfer 门控行为：cancelled + 本人 pending → stale', async (t) => {
  setupTimers(t)
  resetWxState()
  const detail = makeTransferDetail({ status: 'cancelled' })
  const page = await loadTransferPage(detail)
  assert.equal(page.data.blockType, 'stale', 'cancelled + 本人 pending → stale')
  assert.equal(page.data.exitKind, 'back')
})

test('transfer 门控行为：delivering + 他人 pending（from≠courier_id）→ back + 返回任务详情', async (t) => {
  setupTimers(t)
  resetWxState()
  // delivering 正常态 + 他人 pending（from_courier_id=2 ≠ courier_id=1）
  const detail = makeTransferDetail({
    status: 'delivering',
    transfers: [makePendingTransfer({ from_courier_id: 2 })],
  })
  const page = await loadTransferPage(detail)
  assert.equal(page.data.blockType, 'pending', 'delivering + 他人 pending → pending')
  assert.equal(page.data.exitKind, 'back', '他人 pending → back 出口（不能撤回他人申请）')
  assert.ok(
    page.data.transferBlockedReason.includes('他人发起'),
    '他人 pending 提示应含「他人发起」',
  )
})

test('transfer 门控行为：本人+他人混合 pending → stale（courierChanged）+ back', async (t) => {
  setupTimers(t)
  resetWxState()
  const detail = makeTransferDetail({
    status: 'delivering',
    transfers: [
      makePendingTransfer({ from_courier_id: 1, request_id: 10 }),
      makePendingTransfer({ from_courier_id: 2, request_id: 11 }),
    ],
  })
  const page = await loadTransferPage(detail)
  // 有他人 pending（from=2 ≠ courier_id=1）→ courierChanged=true → stale
  assert.equal(page.data.blockType, 'stale')
  assert.equal(page.data.exitKind, 'back', '有他人 pending → courierChanged → back 出口')
})

test('transfer 门控行为：正常本人 pending（delivering）→ pending + 去撤回', async (t) => {
  setupTimers(t)
  resetWxState()
  const detail = makeTransferDetail({ status: 'delivering' })
  const page = await loadTransferPage(detail)
  assert.equal(page.data.blockType, 'pending')
  assert.equal(page.data.exitKind, 'withdraw')
  assert.equal(page.data.canTransfer, false)
})

test('reject：离线错误走 E7 errorKind；列表与详情状态色统一', async (t) => {
  setupTimers(t)
  resetWxState()
  const offlineError = new Error('网络已断开')
  offlineError.status = 0
  const { api } = makeApi({
    fetchCourierTask: async () => {
      throw offlineError
    },
  })
  const reject = loadPage('packages/delivery/pages/reject/index.ts', { api })
  reject.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(reject.data.errorKind, 'offline')
  assert.equal(reject.data.loadError, '网络已断开')

  // 异常原因不改变列表/详情状态色（均按任务状态 delivering）
  const abnormalTask = makeTask({ status: 'delivering', abnormal_reason: '破损' })
  const tasks = loadPage('packages/delivery/pages/tasks/index.ts', {
    api: makeApi({ fetchDeliveryTasks: async () => makePage([abnormalTask]) }).api,
  })
  tasks.onTab({ currentTarget: { dataset: { tab: 'delivering' } } })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(tasks.data.items[0].status_tone, 'delivering')

  const detail = loadPage('packages/delivery/pages/task/detail/index.ts', {
    api: makeApi({ fetchCourierTask: async () => makeDetail({ status: 'delivering', abnormal_reason: '破损' }) }).api,
  })
  detail.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(detail.data.detail.status_tone, 'delivering')
})

// ---------- 契约阻塞四项：分页与 courier_fee_cent ----------

test('pool：分页显式 page/page_size，加载更多追加；收益 2000 不混用成本 3000，null/0 分别显示 — / 0', async (t) => {
  setupTimers(t)
  resetWxState()
  const queries = []
  const { api } = makeApi({
    fetchDeliveryTasks: async (query) => {
      queries.push({ ...query })
      if (query.page === 1) {
        return makePage(
          [
            makeTask({ task_no: 'SH-A', courier_fee_cent: 0, estimated_delivery_fee_cent: 3000, distance_km: 5 }),
            makeTask({ task_no: 'SH-B', courier_fee_cent: 2000, estimated_delivery_fee_cent: 5000, distance_km: 2 }),
          ],
          { page: 1, page_size: 2, total: 3 },
        )
      }
      return makePage(
        [makeTask({ task_no: 'SH-C', courier_fee_cent: null, distance_km: 1 })],
        { page: 2, page_size: 2, total: 3 },
      )
    },
  })
  const page = loadPage('packages/delivery/pages/pool/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(queries[0], { scope: 'pool', page: 1, page_size: 20 })
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.hasMore, true)
  assert.equal(page.data.items[0].courier_fee_text, '¥0.00')
  assert.equal(page.data.items[1].courier_fee_text, '¥20.00')
  assert.equal(page.data.showFee, true)

  await page.loadMore()
  assert.equal(queries[1].page, 2)
  assert.equal(queries[1].page_size, 20)
  assert.equal(page.data.allItems.length, 3)
  assert.equal(page.data.items[2].courier_fee_text, '—')
  assert.equal(page.data.hasMore, false)
  page.onSortTap({ currentTarget: { dataset: { index: 2 } } })
  assert.deepEqual(page.data.items.map((item) => item.task_no), ['SH-B', 'SH-A', 'SH-C'])
})

test('tasks：分页显式 page/page_size，加载更多追加并保持异常过滤', async (t) => {
  setupTimers(t)
  resetWxState()
  const queries = []
  const { api } = makeApi({
    fetchDeliveryTasks: async (query) => {
      queries.push({ ...query })
      if (query.page === 1) {
        return makePage(
          [
            makeTask({ task_no: 'SH-1' }),
            makeTask({ task_no: 'SH-AB', abnormal_reason: '破损' }),
          ],
          { page: 1, page_size: 2, total: 3 },
        )
      }
      return makePage([makeTask({ task_no: 'SH-2' })], { page: 2, page_size: 2, total: 3 })
    },
  })
  const page = loadPage('packages/delivery/pages/tasks/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(queries[0], {
    scope: 'mine',
    page: 1,
    page_size: 20,
    status: 'pending_delivery',
  })
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.hasMore, true)
  await page.loadMore()
  assert.equal(queries[1].page, 2)
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.hasMore, false)
})

test('home：分页拉取全部本人任务后再按状态计数', async (t) => {
  setupTimers(t)
  resetWxState()
  const all = [
    makeTask({ task_no: 'SH-1', status: 'pending_delivery' }),
    makeTask({ task_no: 'SH-2', status: 'delivering' }),
    makeTask({ task_no: 'SH-3', status: 'completed' }),
  ]
  const pages = []
  const { api } = makeApi({
    fetchMe: async () => makeMe(),
    fetchDeliveryTasks: async (query) => {
      pages.push(query.page)
      const start = (query.page - 1) * 2
      return makePage(all.slice(start, start + 2), {
        page: query.page,
        page_size: 2,
        total: all.length,
      })
    },
    fetchDeliveryFees: async () => makeFees(),
  })
  const page = loadPage('packages/delivery/pages/home/index.ts', { api })
  page.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(pages, [1, 2])
  assert.equal(page.data.pendingDelivery, 1)
  assert.equal(page.data.delivering, 1)
  assert.equal(page.data.completed, 1)
})

test('配送收益统一：pool/detail/sign-preview/sign/fees 同一 courier_fee_cent=2000，不混用成本 3000', async (t) => {
  setupTimers(t)
  resetWxState()
  const pool = loadPage('packages/delivery/pages/pool/index.ts', {
    api: makeApi({
      fetchDeliveryTasks: async () =>
        makePage([makeTask({ courier_fee_cent: 2000, estimated_delivery_fee_cent: 3000 })]),
    }).api,
  })
  pool.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(pool.data.items[0].courier_fee_text, '¥20.00')

  const detail = loadPage('packages/delivery/pages/task/detail/index.ts', {
    api: makeApi({
      fetchCourierTask: async () =>
        makeDetail({ courier_fee_cent: 2000, estimated_delivery_fee_cent: 3000 }),
    }).api,
  })
  detail.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(detail.data.detail.courier_fee_text, '¥20.00')

  const sign = loadPage('packages/delivery/pages/sign/index.ts', {
    api: makeApi({
      fetchCourierTask: async () =>
        makeDetail({
          allowed_actions: ['sign'],
          receivable_cent: 0,
          courier_fee_cent: 2000,
          estimated_delivery_fee_cent: 3000,
        }),
      fetchSignPreview: async () => ({
        task_no: 'SH20261215001',
        order_no: 'XS20261215001',
        receivable_cent: 0,
        recovery_candidates: [],
        billable_qty: [{ order_item_id: 11, qty: 4 }],
        courier_fee_cent: 2000,
      }),
      signTask: async () => ({
        order_no: 'XS20261215001',
        order_status: 'completed',
        recovery_cent: 0,
        actual_collected_cent: 0,
        courier_fee_cent: 2000,
        billable_qty: [{ order_item_id: 11, qty: 4 }],
        shortage_inbound_no: null,
      }),
    }).api,
  })
  sign.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(sign.data.courierFeeText, '¥20.00')
  sign.setData({ signerName: '张三' })
  await sign.onSubmit()
  assert.equal(sign.data.result.courier_fee_text, '¥20.00')

  const fees = loadPage('packages/delivery/pages/fees/index.ts', {
    api: makeApi({
      fetchDeliveryFees: async (month) => ({
        month,
        total_cent: 2000,
        settled_cent: 0,
        items: [
          {
            task_no: 'SH20261215001',
            order_no: 'XS20261215001',
            signed_at: null,
            courier_fee_cent: 2000,
          },
        ],
      }),
    }).api,
  })
  fees.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(fees.data.items[0].fee_text, '¥20.00')
})

test('sign/fees：courier_fee_cent 为 null 时显示 — 且不抛错，0 显示 ¥0.00', async (t) => {
  setupTimers(t)
  resetWxState()
  const sign = loadPage('packages/delivery/pages/sign/index.ts', {
    api: makeApi({
      fetchCourierTask: async () => makeDetail({ allowed_actions: ['sign'], receivable_cent: 0 }),
      fetchSignPreview: async () => ({
        task_no: 'SH20261215001',
        order_no: 'XS20261215001',
        receivable_cent: 0,
        recovery_candidates: [],
        billable_qty: [{ order_item_id: 11, qty: 4 }],
        courier_fee_cent: null,
      }),
      signTask: async () => ({
        order_no: 'XS20261215001',
        order_status: 'completed',
        recovery_cent: 0,
        actual_collected_cent: 0,
        courier_fee_cent: null,
        billable_qty: [{ order_item_id: 11, qty: 4 }],
        shortage_inbound_no: null,
      }),
    }).api,
  })
  sign.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(sign.data.courierFeeText, '—')
  assert.equal(sign.data.courierFeeConfigured, false)
  sign.setData({ signerName: '张三' })
  await sign.onSubmit()
  assert.equal(sign.data.result.courier_fee_text, '—')

  const fees = loadPage('packages/delivery/pages/fees/index.ts', {
    api: makeApi({
      fetchDeliveryFees: async (month) => ({
        month,
        total_cent: 0,
        settled_cent: 0,
        items: [
          { task_no: 'SH-1', order_no: 'XS-1', signed_at: null, courier_fee_cent: null },
          { task_no: 'SH-2', order_no: 'XS-2', signed_at: null, courier_fee_cent: 0 },
        ],
      }),
    }).api,
  })
  fees.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(fees.data.items[0].fee_text, '—')
  assert.equal(fees.data.items[1].fee_text, '¥0.00')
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

  // 3 个表单页：无骨架节点、整页 E6/E7、提交中按钮 loading
  const formPages = [`${delivery}/sign/index`, `${delivery}/transfer/index`, `${delivery}/reject/index`]
  for (const base of formPages) {
    const wxml = read(`${base}.wxml`)
    assert.ok(!wxml.includes('skeleton-host'), `${base}.wxml 表单页不铺骨架`)
    assert.ok(!wxml.includes('skeleton-line'), `${base}.wxml 表单页不铺骨架`)
    assert.ok(!/class="[^"]*\bskeleton\b/.test(wxml), `${base}.wxml 表单页不铺骨架`)
    assert.ok(wxml.includes('内容没加载出来'), `${base}.wxml 缺整页 E6 主文案`)
    assert.ok(wxml.includes('网络正常时重试一次通常能恢复'), `${base}.wxml 缺 E6 辅助文案`)
    assert.ok(wxml.includes('>重新加载<'), `${base}.wxml 缺 E6 主操作`)
    assert.ok(wxml.includes('网络已断开'), `${base}.wxml 缺表单离线 E7 主文案`)
    const offlineDesc = base.endsWith('/reject/index')
      ? '检查网络后点击重新加载，已加载的内容仍可查看'
      : '检查网络后下拉刷新，已加载的内容仍可查看'
    assert.ok(wxml.includes(offlineDesc), `${base}.wxml 缺表单离线 E7 辅助文案`)
    assert.ok(wxml.includes("errorKind !== 'offline'"), `${base}.wxml 离线不得滥用 E6 文案`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(read(`${base}.wxss`)), `${base}.wxss 不应出现硬编码十六进制色`)
  }

  // 空态文案与主操作逐字
  const poolWxml = read(`${delivery}/pool/index.wxml`)
  const poolWxss = read(`${delivery}/pool/index.wxss`)
  const poolTs = read(`${delivery}/pool/index.ts`)
  assert.ok(poolWxml.includes('暂时没有可抢订单'))
  assert.ok(poolWxml.includes('下拉刷新，新任务会出现在这里'))
  assert.ok(poolWxml.includes('没有符合条件的订单'))
  assert.ok(poolWxml.includes('可抢订单'))
  assert.ok(poolWxml.includes('bindchange="onWarehouseChange"'))
  assert.ok(poolWxml.includes('bindtap="onSortTap"'))
  assert.ok(poolWxml.includes('bindinput="onKeywordInput"'))
  assert.ok(poolWxml.includes('bindtap="clearFilter"'))
  assert.ok(poolTs.includes('POOL_SORT_OPTIONS'))
  assert.ok(poolTs.includes('sortOptionsFor'))
  assert.ok(poolWxml.includes('class="skeleton sk-tag"'), 'pool 骨架 tag 圆角收敛为标签圆角')
  assert.ok(poolWxss.includes('border-radius: var(--radius-tag)'))
  assert.ok(poolWxml.includes('wx:for="{{sortOptions}}"'), '排序项由 data.sortOptions 驱动')
  assert.ok(poolWxml.includes('wx:if="{{showFee}}"'), '费用全 null 时隐藏配送收益行')
  assert.ok(
    poolWxml.indexOf('class="pool-toolbar"') < poolWxml.indexOf('skeleton-host'),
    'pool 工具栏必须在 loaded 分支外常驻（骨架期间同高占位，首屏零位移）',
  )
  assert.ok(
    poolWxml.indexOf('class="pool-toolbar"') < poolWxml.indexOf('wx:elif="{{loaded}}"'),
    'pool 工具栏必须在 loaded 外常驻',
  )
  const poolE1Start = poolWxml.indexOf('暂时没有可抢订单')
  const poolE1End = poolWxml.indexOf('<view class="empty" wx:elif', poolE1Start)
  const poolE1 = poolWxml.slice(poolE1Start, poolE1End)
  assert.ok(poolE1End > poolE1Start)
  assert.ok(!poolE1.includes('empty__action'), 'pool E1 不给跳转按钮')

  const deliveryUtils = read('utils/delivery.ts')
  for (const label of ['综合', '距离近', '配送费高', '送达早']) {
    assert.ok(deliveryUtils.includes(label), `前端排序缺少 ${label}`)
  }

  const tasksWxml = read(`${delivery}/tasks/index.wxml`)
  const tasksTs = read(`${delivery}/tasks/index.ts`)
  const tasksWxss = read(`${delivery}/tasks/index.wxss`)
  assert.ok(tasksTs.includes('还没有待配送任务'))
  assert.ok(tasksWxml.includes('没有符合条件的任务'))
  assert.ok(tasksWxml.includes('清空筛选条件'))
  assert.ok(tasksWxml.includes('去抢单'))
  assert.ok(tasksWxml.includes('bindtap="clearFilter"'))
  assert.ok(tasksWxml.includes('bindtap="goPool"'))
  assert.ok(tasksWxml.includes('搜索订单号/任务号/门店/地址'))
  assert.ok(tasksWxml.includes('bindinput="onKeywordInput"'))
  assert.ok(tasksWxml.includes('sk-abnormal'), '异常行需要独立骨架行')
  assert.ok(tasksWxss.includes('.sk-abnormal'), '异常行骨架样式缺失')
  assert.ok(tasksWxml.includes('配送收益'))
  assert.ok(tasksWxml.includes('wx:if="{{showFee}}"'), 'tasks 费用全 null 时隐藏配送收益行')

  const detailWxml = read(`${delivery}/task/detail/index.wxml`)
  const detailWxss = read(`${delivery}/task/detail/index.wxss`)
  const detailTs = read(`${delivery}/task/detail/index.ts`)
  assert.ok(detailWxml.includes('这单不属于你的配送任务'))
  assert.ok(detailWxml.includes('转单完成后由新配送员负责，可在工作台查看自己的任务'))
  assert.ok(detailWxml.includes('>回到工作台<'))
  assert.ok(detailWxml.includes('route8'))
  assert.ok(detailWxml.includes('route-dot--pick'))
  assert.ok(detailWxml.includes('route-dot--drop'))
  assert.ok(detailWxml.includes('配送收益'))
  assert.ok(detailWxml.includes('wx:if="{{detail.show_fee}}"'), 'detail 费用缺失时隐藏配送收益行')
  assert.ok(detailWxml.includes('historySkeletonRows.length === 0'))
  assert.ok(detailWxml.includes('wx:for="{{historySkeletonRows}}"'), '交接历史骨架由 data 数组驱动')
  assert.ok(!detailWxml.includes('wx:for="{{[1, 2]}}"'), '交接历史不得写死 2 行')
  assert.ok(detailWxml.includes('sk-history-empty'))
  assert.ok(detailWxss.includes('.sk-history-empty'))
  assert.ok(detailTs.includes('historySkeletonRows'))
  assert.ok(detailTs.includes('Array.from({ length: view.transfers.length }'))
  assert.ok(detailTs.includes('forbidden: false'), 'task/detail 每次 load 必须重置 forbidden')
  assert.ok(detailTs.includes('courier_fee_text'))
  assert.ok(detailTs.includes('show_fee'))

  const feesWxml = read(`${delivery}/fees/index.wxml`)
  assert.ok(feesWxml.includes('本月还没有签收单'))
  assert.ok(feesWxml.includes('切换月份'))
  assert.ok(feesWxml.includes('empty-month-picker'))
  assert.ok(feesWxml.includes('当前仅展示配送费计提'))
  assert.ok(!feesWxml.includes('M3') && !feesWxml.includes('M4'), 'fees 页面不得出现 M3/M4 内部术语')

  const homeWxml = read(`${delivery}/home/index.wxml`)
  const homeWxss = read(`${delivery}/home/index.wxss`)
  assert.ok(homeWxml.includes('当前身份不能接单配送'))
  assert.ok(homeWxml.includes('>回到首页<'))
  assert.ok(!homeWxml.includes('>回到工作台<'))
  assert.ok(homeWxss.includes('font-size: var(--font-page-title-size)'), '工作台指标数字层级需加强')

  // 「回到工作台」全分包只保留一个去向（任务详情 E3 → 配送员工作台）
  const allWxml = [...skeletonPages, ...formPages].map((base) => read(`${base}.wxml`)).join('\n')
  assert.equal((allWxml.match(/>回到工作台</g) || []).length, 1)

  // 配送收益与凭证字段映射（客户端类型对齐契约：courier_fee_cent，不含成本口径）
  const apiTs = read('utils/api.ts')
  assert.ok(apiTs.includes('courier_fee_cent: number | null'))
  assert.ok(!apiTs.includes('estimated_delivery_fee_cent'))
  assert.ok(apiTs.includes('proof_file_id?: number | null'))
  assert.ok(apiTs.includes('payload.proof_file_id'))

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
  assert.ok(detailWxml.includes('bindtap="onWithdrawTransfer"'), 'task/detail 需接入撤回转单 handler')
  assert.ok(detailWxml.includes('item.can_withdraw'), '撤回转单入口由 can_withdraw（本人 pending）驱动')
  assert.ok(detailTs.includes('can_withdraw: item.status === \'pending\' && item.from_courier_id'), '撤回入口判定=pending 且本人发起')
  assert.ok(detailTs.includes('withdrawingRequestId'), '撤回转单需防重复点击守卫')
  assert.ok(detailTs.includes('await rejectTransfer(requestId, key)'), '撤回走 POST /transfer-requests/{id}/reject 端点')
  assert.ok(detailTs.includes('await this.load()'), '撤回成功/冲突后需刷新任务详情')
  assert.match(detailTs, /can_transfer:\s*\n\s*actions\.indexOf\('transfer'\) >= 0 &&\s*\n\s*\(task\.collected_cent \?\? 0\) <= 0 &&\s*\n\s*!task\.transfers\.some\(/, '本人 pending 转出期间应隐藏底部「转单」入口，collected_cent>0 同口径')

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
  assert.ok(signWxml.includes('签收凭证（选填）'))
  assert.ok(signWxml.includes('bindtap="onChooseProof"'))
  assert.ok(signWxml.includes('bindtap="onRemoveProof"'))
  assert.ok(signWxml.includes('bindtap="onPreviewProof"'))
  assert.ok(signWxml.includes('bindtap="onRetryProof"'))
  assert.ok(signWxml.includes('bindtap="copyProofRequestId"'))
  assert.ok(signWxml.includes('proofPath && proofFileId === null'), '凭证未上传成功时禁用提交按钮')
  assert.ok(read(`${delivery}/sign/index.ts`).includes('proof_file_id: this.data.proofFileId'))
  assert.ok(read(`${delivery}/sign/index.ts`).includes('this.data.proofPath !== \'\' && this.data.proofFileId === null'))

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
