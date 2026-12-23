/**
 * 业务员端「我的提成」页面 + 登录分流（node --test）。
 *
 * 覆盖：
 * 1) 首次加载骨架（LIST 形态）与列表渲染（汇总/冲减/状态语义色）；
 * 2) E1 空态口径说明（不跳转）与月份切换（88rpx 触控区）；
 * 3) E6 失败/8s 超时/迟到响应与重试；E7 离线；缓存静默刷新失败保留内容；
 * 4) 非业务员 403 整页 E3；
 * 5) 登录页按 identity_kind 分流业务员工作台，客户/配送员保留原行为，Mock 仅客户；
 * 6) 静态守卫：LIST 骨架、token-only、无原生 button、状态胶囊、app.json 与工作台入口。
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
  navigateTo: [],
  reLaunch: [],
  clipboard: [],
  stopPullDown: 0,
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  navigateTo: (options) => wxState.navigateTo.push(options),
  redirectTo: (options) => wxState.navigateTo.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: 'https://api.example.test', reduceMotion: false } })

function resetWxState() {
  wxState.toast = []
  wxState.navigateTo = []
  wxState.reLaunch = []
  wxState.clipboard = []
  wxState.stopPullDown = 0
}

function makeSession() {
  const state = { token: 'token-1', acting: null, profile: null }
  const stub = {
    getToken: () => state.token,
    setToken: (token) => {
      state.token = token
    },
    hasToken: () => state.token !== '',
    clearToken: () => {
      state.token = ''
    },
    clearRealToken: () => {
      state.token = ''
    },
    getDevMockToken: () => '',
    setDevMockToken: () => {},
    clearDevMockToken: () => {},
    getActingCustomerId: () => state.acting,
    setActingCustomerId: (id) => {
      state.acting = id
    },
    getActingCustomerProfile: () => state.profile,
    setActingCustomerProfile: (profile) => {
      state.profile = profile
    },
    clearActingScope: () => {
      state.acting = null
      state.profile = null
    },
  }
  return { stub, state }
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

function loadPage(relPath, { api, session, extraStubs = {} }) {
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  const stubs = {
    'utils/api': api,
    'utils/request': makeRequestStub(),
    'utils/session': session.stub,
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

function makeCommission(overrides = {}) {
  return {
    month: '2026-12',
    total_cent: 1200,
    accrual_cent: 2000,
    reversal_cent: 800,
    items: [
      {
        order_item_id: 11,
        order_no: 'XS20261215001',
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 2,
        commission_kind: 'fixed',
        signed_at: '2026-12-15T06:20:00Z',
        commission_cent: 2000,
        settled: false,
      },
    ],
    reversals: [
      {
        after_sale_item_id: 21,
        after_sale_no: 'AS20261218001',
        order_item_id: 11,
        order_no: 'XS20261215001',
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 1,
        reversal_at: '2026-12-18T03:00:00Z',
        reversal_cent: 800,
        accrual_settled: false,
      },
    ],
    ...overrides,
  }
}

// ---------- 页面行为 ----------

test('commission：首屏 LIST 骨架 → 列表与汇总渲染（金额/冲减/状态语义色）', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const { api, calls } = makeApi({
    fetchSalesmanCommission: async () => makeCommission(),
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })

  page.onLoad()
  assert.equal(page.data.loading, true)
  assert.equal(page.data.skeletonState, 'loading')
  assert.equal(page.data.loaded, false)
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(calls.fetchSalesmanCommission, 1)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.count, 1)
  assert.equal(page.data.reversalCount, 1)
  assert.equal(page.data.totalText, '¥12.00')
  assert.equal(page.data.accrualText, '¥20.00')
  assert.equal(page.data.reversalText, '¥8.00')
  const item = page.data.items[0]
  assert.equal(item.order_no, 'XS20261215001')
  assert.equal(item.product_line, '青屿小麦啤酒 · 500ml×12')
  assert.equal(item.qty_text, '2箱')
  assert.equal(item.commission_text, '¥20.00')
  assert.equal(item.status_text, '待结算')
  assert.equal(item.status_tone, 'commission-pending')
  assert.equal(page.data.summaryMonth, '2026-12')
  const reversal = page.data.reversals[0]
  assert.equal(reversal.after_sale_no, 'AS20261218001')
  assert.equal(reversal.order_no, 'XS20261215001')
  assert.equal(reversal.reversal_text, '-¥8.00')
  assert.equal(reversal.qty_text, '1箱')
  assert.ok(reversal.reversal_at_text.includes('2026-12-18'))
})

test('commission：E1 空态只给口径说明且不跳转；切月只替换列表区不整页骨架', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let month = ''
  const { api } = makeApi({
    fetchSalesmanCommission: async (requested) => {
      month = requested
      if (requested === '2026-11') return makeCommission({ month: requested })
      return makeCommission({
        month: requested,
        total_cent: 0,
        accrual_cent: 0,
        reversal_cent: 0,
        items: [],
        reversals: [],
      })
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.reversals.length, 0)
  assert.equal(page.data.count, 0)
  assert.equal(page.data.reversalCount, 0)
  assert.equal(page.data.totalText, '¥0.00')
  assert.equal(wxState.navigateTo.length, 0, 'E1 不得自动跳转')
  assert.equal(wxState.reLaunch.length, 0, 'E1 不得自动跳转')

  page.onMonthChange({ detail: { value: '2026-11' } })
  assert.equal(page.data.month, '2026-11')
  assert.equal(page.data.loaded, true, '切月不得置 loaded=false（保留汇总卡与月份 picker）')
  assert.equal(page.data.listLoading, true, '切月只显示列表遮罩，不出骨架')
  assert.equal(page.data.summaryMonth, '1970-01', '切月期间汇总仍显示上一月')
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.reversals.length, 0)
  await flush()
  assert.equal(month, '2026-11')
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.listLoading, false)
  assert.equal(page.data.summaryMonth, '2026-11')
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.reversals.length, 1)
  assert.equal(page.data.totalText, '¥12.00')
})

test('commission：切月保留旧汇总/旧列表；失败保留旧内容 + 列表区提示，不显示 0', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let mode = 'ok'
  const { api } = makeApi({
    fetchSalesmanCommission: async (requested) => {
      if (mode === 'fail') throw new Error('网络异常')
      if (requested === '2026-11') {
        return makeCommission({
          month: '2026-11',
          total_cent: 500,
          accrual_cent: 500,
          reversal_cent: 0,
          reversals: [],
        })
      }
      return makeCommission()
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.totalText, '¥12.00')

  mode = 'fail'
  page.onMonthChange({ detail: { value: '2026-11' } })
  // 请求未返回：旧汇总 4 个金额与旧列表仍在，绝不先写 ¥0.00
  assert.equal(page.data.totalText, '¥12.00')
  assert.equal(page.data.accrualText, '¥20.00')
  assert.equal(page.data.reversalText, '¥8.00')
  assert.equal(page.data.count, 1)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.reversals.length, 1)
  assert.equal(page.data.summaryMonth, '2026-12')
  assert.equal(page.data.listLoading, true)
  await flush()
  assert.equal(page.data.loaded, true, '切月失败仍保留汇总卡与月份 picker')
  assert.equal(page.data.listLoading, false)
  assert.equal(page.data.listError, '网络异常')
  assert.equal(page.data.listErrorKind, 'failed')
  assert.equal(page.data.month, '2026-12', '失败回退 picker 到已加载的 summaryMonth')
  assert.equal(page.data.pendingMonth, '2026-11', '保留失败月份供重试')
  assert.equal(page.data.totalText, '¥12.00', '失败时保留旧汇总，不显示 0')
  assert.equal(page.data.items.length, 1, '失败时保留旧列表')
  assert.equal(page.data.reversals.length, 1)
  assert.equal(page.data.summaryMonth, '2026-12')
  assert.equal(page.data.errorMessage, '', '列表区失败不应切到整页错误')

  mode = 'ok'
  page.retryList()
  assert.equal(page.data.listError, '')
  assert.equal(page.data.listLoading, true)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.listLoading, false)
  assert.equal(page.data.month, '2026-11')
  assert.equal(page.data.summaryMonth, '2026-11')
  assert.equal(page.data.pendingMonth, '')
  assert.equal(page.data.totalText, '¥5.00')
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.reversals.length, 0)
})

test('commission：失败回退后同月重选绕过早退重新加载', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const requested = []
  let failNext = false
  const { api } = makeApi({
    fetchSalesmanCommission: async (month) => {
      requested.push(month)
      if (failNext) throw new Error('网络异常')
      return makeCommission({ month })
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.month, '1970-01')
  assert.equal(page.data.summaryMonth, '1970-01')

  failNext = true
  page.onMonthChange({ detail: { value: '2026-11' } })
  await flush()
  assert.equal(page.data.month, '1970-01', '失败后回退到已加载月份')
  assert.equal(page.data.pendingMonth, '2026-11')
  assert.equal(page.data.listError, '网络异常')

  // 同月重选（当前显示 1970-01）：有 listError 时不得被早退拦截。
  failNext = false
  page.onMonthChange({ detail: { value: '1970-01' } })
  assert.equal(page.data.listError, '')
  assert.equal(page.data.pendingMonth, '1970-01')
  assert.equal(page.data.listLoading, true)
  await flush()
  assert.deepEqual(requested, ['1970-01', '2026-11', '1970-01'])
  assert.equal(page.data.listError, '')
  assert.equal(page.data.month, '1970-01')
  assert.equal(page.data.summaryMonth, '1970-01')
  assert.equal(page.data.pendingMonth, '')
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.listLoading, false)
})

test('commission：无冲减月不渲染冲减行（reversals 为空）', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const { api } = makeApi({
    fetchSalesmanCommission: async () =>
      makeCommission({
        total_cent: 2000,
        accrual_cent: 2000,
        reversal_cent: 0,
        reversals: [],
      }),
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.reversals.length, 0)
  assert.equal(page.data.reversalCount, 0)
  assert.equal(page.data.reversalText, '¥0.00')
  const wxml = readFileSync(
    path.join(ROOT, 'packages/salesman/pages/commission/index.wxml'),
    'utf8',
  )
  assert.ok(wxml.includes('wx:if="{{reversals.length > 0}}"'), '无冲减时冲减区必须条件隐藏')
  assert.ok(wxml.includes('wx:for="{{reversals}}"'), '有冲减时必须渲染冲减行')
  assert.ok(wxml.includes('item.reversal_text'))
  assert.ok(wxml.includes('item.after_sale_no'))
})

test('commission：失败保持 E6，300ms 不翻内容；重试重新骨架并恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let mode = 'fail'
  const { api } = makeApi({
    fetchSalesmanCommission: async () => {
      if (mode === 'fail') throw new Error('网络异常')
      return makeCommission()
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false, '失败后 300ms 不得翻内容')
  assert.equal(page.data.errorMessage, '网络异常')

  mode = 'ok'
  page.retry()
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
})

test('commission：8s 超时切 E6、迟到响应不落地；离线 E7；缓存静默刷新失败保留内容', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let mode = 'timeout'
  const { api } = makeApi({
    fetchSalesmanCommission: async () => {
      if (mode === 'timeout') return first.promise
      if (mode === 'offline') {
        const error = new Error('网络异常')
        error.status = 0
        throw error
      }
      if (mode === 'fail') throw new Error('刷新失败')
      return makeCommission()
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loaded, false)
  first.resolve(makeCommission())
  await flush()
  assert.equal(page.data.loaded, false, '超时后迟到响应不得落地')
  assert.equal(page.data.items.length, 0)

  mode = 'offline'
  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.errorKind, 'offline')
  assert.equal(page.data.loaded, false)
  await refresh
  assert.equal(wxState.stopPullDown, 1)

  mode = 'ok'
  page.retry()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)

  mode = 'fail'
  page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.loaded, true, '有缓存刷新失败保留内容')
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.errorMessage, '刷新失败')
  assert.equal(page.data.skeletonState, 'done')
})

test('commission：非业务员 403 整页 E3，重试可恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let forbidden = true
  const { api } = makeApi({
    fetchSalesmanCommission: async () => {
      if (forbidden) {
        const error = new Error('没有权限执行该操作')
        error.status = 403
        throw error
      }
      return makeCommission()
    },
  })
  const page = loadPage('packages/salesman/pages/commission/index.ts', { api, session })
  page.onLoad()
  await flush()
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.loaded, false)
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)

  forbidden = false
  page.retry()
  assert.equal(page.data.forbidden, false)
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
})

// ---------- 登录分流 ----------

function makeMe(kind) {
  return {
    user_id: 1,
    identity_id: 1,
    identity_code: kind === 'salesperson' ? 'YW0001' : kind === 'courier' ? 'PS0001' : 'KH0001',
    identity_kind: kind,
    group_name: kind === 'salesperson' ? '业务组' : '',
    permissions: [],
    can_view_cost: false,
  }
}

test('登录页：identity_kind=salesperson 分流业务员工作台；客户/配送员保留原行为', async () => {
  for (const kind of ['salesperson', 'customer', 'courier']) {
    resetWxState()
    const session = makeSession()
    const { api } = makeApi({
      miniLogin: async () => ({
        token: 'real-token',
        identity_id: 1,
        expires_in_seconds: 7200,
        identity_kind: kind,
      }),
      fetchMe: async () => makeMe(kind),
      fetchHomeLayout: async () => ({ banners: [], nav_items: [], popup_ads: [], pages: [] }),
      fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
      downloadPublicImage: async () => '',
    })
    const page = loadPage('pages/index/index.ts', { api, session })
    page.onPhoneInput({ detail: { value: '13800138000' } })
    await page.onLogin()
    await flush()
    if (kind === 'salesperson') {
      assert.deepEqual(wxState.reLaunch, [{ url: '/packages/salesman/pages/home/index' }])
      assert.equal(page.data.isSalesman, true)
    } else {
      assert.equal(wxState.reLaunch.length, 0, `${kind} 不得被分流到业务员工作台`)
      assert.equal(page.data.isSalesman, false)
      assert.equal(page.data.isCourier, kind === 'courier')
    }
  }
})

test('Mock 登录仍只做 customer（避免真机误判）', () => {
  const mock = loadTsModule(path.join(ROOT, 'utils/devMock.ts'))
  const login = mock.devMockLoginResult()
  assert.equal(login.identity_kind, 'customer')
  assert.equal(mock.devMockMeInfo().identity_kind, 'customer')
})

test('api：fetchSalesmanCommission 必须把 month 传给后端（杀掉丢参变异）', async () => {
  const calls = []
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
    'utils/request': {
      get: async (requestPath, data) => {
        calls.push({ requestPath, data })
        return makeCommission()
      },
      post: async () => {
        throw new Error('不应调用 post')
      },
      patch: async () => {
        throw new Error('不应调用 patch')
      },
      del: async () => {
        throw new Error('不应调用 del')
      },
      upload: async () => {
        throw new Error('不应调用 upload')
      },
      downloadStoredFile: async () => '',
    },
    'utils/session': { setIdentityKind: () => {} },
  })
  await api.fetchSalesmanCommission('2026-12')
  assert.deepEqual(calls, [
    { requestPath: '/salesman/commission', data: { month: '2026-12' } },
  ])
})

// ---------- 静态守卫 ----------

test('commission 静态：LIST 骨架/88rpx 月份触控区/E1 口径/六语义状态色/无十六进制/无原生 button', () => {
  const base = 'packages/salesman/pages/commission/index'
  const wxml = readFileSync(path.join(ROOT, `${base}.wxml`), 'utf8')
  const wxss = readFileSync(path.join(ROOT, `${base}.wxss`), 'utf8')
  const tsSource = readFileSync(path.join(ROOT, `${base}.ts`), 'utf8')
  const appJson = readFileSync(path.join(ROOT, 'app.json'), 'utf8')
  const homeWxml = readFileSync(path.join(ROOT, 'packages/salesman/pages/home/index.wxml'), 'utf8')
  const homeTs = readFileSync(path.join(ROOT, 'packages/salesman/pages/home/index.ts'), 'utf8')

  assert.ok(wxml.includes('skeleton-host--loading'))
  assert.ok(wxml.includes('skeleton-host--exiting'))
  assert.ok(!wxml.includes('skeleton-list__thumb'), '骨架不得再有缩略图')
  assert.ok(!wxml.includes('skeleton-list__row'), '骨架改用 .cell 3/4 行结构')
  assert.ok(wxml.includes('skeleton-cell'), '骨架必须落在白卡 .cell 上')
  assert.ok(wxml.includes('sk-row-main'))
  assert.ok(wxml.includes('sk-product'))
  assert.ok(wxml.includes('sk-meta'))
  assert.ok(wxml.includes('sk-tag'))
  assert.ok(!wxml.includes('skeletonHasReversals'), '首屏骨架改为中性两段式，不再依赖响应态')
  assert.equal((wxml.match(/class="cell commission-cell skeleton-cell"/g) || []).length, 2,
    '首屏中性骨架：2 行计提 + 1 行冲减占位')
  assert.equal((wxml.match(/wx:for="\{\{\[1, 2\]\}\}"/g) || []).length, 1,
    '首屏骨架为 2 行计提')
  assert.ok(!wxml.includes('206rpx') && !wxml.includes('248rpx'), 'WXML 不得残留旧骨架尺寸')
  const harnessSource = readFileSync(
    path.join(ROOT, '../docs/ui-refresh/tools/build-s7-harness.mjs'),
    'utf8',
  )
  assert.ok(!harnessSource.includes('206rpx') && !harnessSource.includes('248rpx'))
  assert.ok(
    wxss.includes('.sk-row-main') &&
      wxss.includes('height: var(--font-section-title-line-height)'),
  )
  assert.ok(wxss.includes('.skeleton-cell .product-line') && wxss.includes('height: 34rpx'))
  assert.ok(wxss.includes('.meta-row') && wxss.includes('height: 40rpx'))
  assert.ok(wxss.includes('.skeleton-cell .amount-line') && wxss.includes('height: 34rpx'))
  assert.ok(wxss.includes('.skeleton-cell') && wxss.includes('background: var(--color-bg-card)'))
  assert.ok(!wxss.includes('.tag-group'), '删除 .tag-group 死 CSS')
  assert.ok(tsSource.includes('skeletonGateFor'))
  assert.ok(tsSource.includes('getReduceMotion'))
  assert.ok(tsSource.includes("'commission-pending'"))
  assert.ok(!tsSource.includes("'to-ship'"))
  assert.ok(wxml.includes('mode="date"'))
  assert.ok(wxml.includes('fields="month"'))
  assert.ok(wxss.includes('min-height: var(--layout-tap-target-min)'), '月份切换触控区应 ≥88rpx')
  assert.ok(wxml.includes('按已签收订单、扣除退货后按月结算'))
  assert.ok(wxml.includes('内容没加载出来'))
  assert.ok(wxml.includes('网络已断开'))
  assert.ok(wxml.includes('wx:if="{{reversals.length > 0}}"'))
  assert.ok(wxml.includes('wx:for="{{reversals}}"'))
  assert.ok(wxml.includes('summaryMonth'), '切月期间汇总标签保留上一月')
  assert.ok(wxml.includes('listLoading'), '切月只替换列表区需有独立加载态')
  assert.ok(wxml.includes('list-mask'), '切月列表遮罩（不出骨架）')
  assert.ok(wxml.includes('list-area'))
  assert.ok(wxml.includes('listError'), '切月失败走列表区错误提示')
  assert.ok(wxml.includes('tag--status'))
  assert.ok(wxml.includes('status-tone--commission-reversal'))
  assert.ok(!wxml.includes('status-tone--exception'), '正常冲减不得借异常红语义')
  assert.ok(!wxml.includes('to-ship'), '待结算不得借 to-ship 语义')
  assert.ok(!wxml.includes('<button'), '不得使用微信原生 button')
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxss), 'wxss 不得出现硬编码十六进制色')
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxml), 'wxml 不得出现硬编码十六进制色')
  assert.ok(appJson.includes('pages/commission/index'))
  assert.ok(homeWxml.includes('我的提成'))
  assert.ok(homeWxml.includes('bindtap="goCommission"'))
  assert.ok(homeTs.includes('/packages/salesman/pages/commission/index'))
})

test('S7 metrics：骨架 vs 内容逐项/总高相等、对比度达标、切月保留旧汇总', () => {
  const metrics = JSON.parse(
    readFileSync(
      path.join(ROOT, '../docs/ui-refresh/S7/evidence/mini-s7-metrics.json'),
      'utf8',
    ),
  )
  const { content, skeleton, contentNoReversal, monthSwitch, contrast } = metrics.derived
  assert.equal(skeleton.page, content.page, '首屏中性骨架总高必须与有冲减内容相等')
  // 锁定规范值：首屏总高 634px / 1268rpx；逐项等高。
  assert.equal(content.page, 634, '内容态首屏规范总高 634px')
  assert.equal(skeleton.page, 634, '骨架态首屏规范总高 634px')
  assert.equal(skeleton.page * 2, 1268, '骨架态首屏规范总高 1268rpx')
  for (const key of ['summaryCard', 'listTitle', 'row1', 'row2', 'reversalTitle', 'reversalRow']) {
    assert.equal(skeleton[key], content[key], `${key} 必须等高`)
  }
  assert.equal(content.row1 * 2, 198, '计提行规范高 198rpx')
  assert.equal(content.reversalRow * 2, 240, '冲减行规范高 240rpx')
  assert.ok(contentNoReversal.page < content.page, '无冲减内容更短，中性骨架保留冲减占位')
  assert.equal(monthSwitch.summaryCard, content.summaryCard, '切月保留上一月汇总卡高度')
  assert.equal(monthSwitch.page, content.page, '切月加载中页面高度与旧内容一致')
  assert.ok(contrast.ratio >= contrast.threshold, '骨架条与白卡对比度 ≥1.1')
})
