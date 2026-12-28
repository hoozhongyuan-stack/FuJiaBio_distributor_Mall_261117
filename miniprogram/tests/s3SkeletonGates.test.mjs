/**
 * S3 页面级骨架 gate 集成测试 + 静态验收守卫（node --test）。
 *
 * 覆盖：
 * 1) 支付后刷新（order/detail、order/result）走静默刷新，不闪骨架；
 * 2) onShow 缓存（aftersale/home、salesman/home、salesman/assist/cart）静默刷新，
 *    失败保留内容 + 提示条；
 * 3) 8s 超时切 E6，超时后下拉/重试重新进入骨架并恢复；
 * 4) 首页静默刷新失败不切 E4，保留内容 + 顶部提示条；
 * 5) 结账/订单列表骨架 gate 语义一致（超时→下拉重启、静默刷新失败保留列表）；
 * 6) S3 11 页静态锚点：骨架/空态基类、无硬编码色、状态文字不加胶囊、售后 WXML 锚点。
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

function makeSession(overrides = {}) {
  const cache = new Map()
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
    readScopedCache: (name) => (cache.has(name) ? cache.get(name) : null),
    writeScopedCache: (name, value) => {
      cache.set(name, value)
    },
    clearActingScope: () => {
      state.acting = null
      state.profile = null
      cache.clear()
    },
    ...overrides,
  }
  return { stub, state, cache }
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

/** 触发 gate.finish 的退出定时器（140ms 进入 exiting + 160ms 进入 done）。 */
function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

function makeOrder(overrides = {}) {
  return {
    order_no: 'SO-1',
    status: 'pending_payment',
    customer_status: 'pending_payment',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 1,
    goods_amount_cent: 6000,
    discount_cent: 0,
    payable_cent: 6000,
    paid_cent: 0,
    refunded_cent: 0,
    recovery_cent: 0,
    items: [],
    coupons: [],
    receiver: { name: '张三', phone: '13800000000', address: '测试地址' },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    delivery: null,
    documents: {
      note_no: null,
      version_no: null,
      print_status: null,
      receipt_status: null,
      collection_status: null,
    },
    after_sale_deadline_at: null,
    allowed_actions: ['pay', 'cancel'],
    ...overrides,
  }
}

function makeAfterSale(overrides = {}) {
  return {
    after_sale_no: 'AS202612210001',
    order_no: 'SO-1',
    customer_id: 1,
    company_name: '测试客户',
    kind: 'return_refund',
    status: 'pending_review',
    initiated_by: 'customer',
    initiator_id: 1,
    initiated_channel: 'miniprogram',
    is_complaint: false,
    description: '',
    reason: '破损',
    reject_reason: null,
    reviewed_by: null,
    reviewed_at: null,
    warehouse_id: null,
    received_by: null,
    received_at: null,
    received_mismatch: false,
    received_remark: '',
    invoice_check_required: false,
    refund: null,
    proof_file_ids: [],
    items: [
      {
        order_item_id: 11,
        product_name: '测试商品',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 2,
        refund_cent: 1000,
        received_qty: 0,
        restock_qty: 0,
        damage_qty: 0,
      },
    ],
    created_at: '2026-12-21T02:00:00Z',
    cancelled_at: null,
    closed_at: null,
    allowed_actions: ['withdraw_after_sale'],
    ...overrides,
  }
}

function makeCart() {
  return {
    acting_customer_id: null,
    price_visible: true,
    goods_amount_cent: 1000,
    items: [
      {
        item_id: 1,
        sku_unit_id: 2,
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 1,
        unit_price_cent: 1000,
        line_amount_cent: 1000,
        price_source: 'customer',
        invalid_reason: null,
        min_order_met: true,
      },
    ],
  }
}

// ---------- 支付后刷新（order/detail） ----------

test('order/detail：支付后刷新走静默刷新，不重新闪骨架；状态更新落地', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let current = makeOrder()
  const { api } = makeApi({
    fetchOrder: async () => current,
    createPayment: async () => ({ prepay: null, payment: null }),
  })
  const page = loadPage('pages/order/detail/index.ts', { api, session })

  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  assert.equal(page.data.order.order_no, 'SO-1')
  assert.equal(page.data.skeletonState, 'loading')
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.loading, false)

  current = makeOrder({ status: 'completed', customer_status: 'completed', paid_cent: 6000, allowed_actions: [] })
  await page.onPay()
  assert.equal(page.data.order.customer_status, 'completed')
  assert.equal(page.data.skeletonState, 'done', '支付后刷新不应重新进入骨架')
  assert.equal(page.data.loading, false)
})

test('order/detail：8s 超时切 E6；超时后下拉重新进入骨架并恢复内容', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let calls = 0
  const { api } = makeApi({
    fetchOrder: async () => {
      calls += 1
      if (calls === 1) return first.promise
      return makeOrder({ status: 'completed', customer_status: 'completed' })
    },
  })
  const page = loadPage('pages/order/detail/index.ts', { api, session })

  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading', '超时后下拉应重新进入骨架')
  await refresh
  await flush()
  assert.equal(page.data.order.customer_status, 'completed')
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(wxState.stopPullDown, 1)
})

test('order/detail：403 / 404 越权统一进 E3，不暴露「订单不存在」', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const { api } = makeApi({
    fetchOrder: async () => {
      const error = new Error('没有权限执行该操作')
      error.status = 403
      throw error
    },
  })
  const page = loadPage('pages/order/detail/index.ts', { api, session })
  page.onLoad({ orderNo: 'SO-2' })
  await flush()
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.order, null)
  assert.equal(page.data.loading, false)
  const wxml = readFileSync(path.join(ROOT, 'pages/order/detail/index.wxml'), 'utf8')
  assert.ok(wxml.includes('这单不属于你的订单'))
  assert.ok(!wxml.includes('订单不存在'))
})

// ---------- 结账 / 订单列表 gate 语义 ----------

test('checkout：8s 超时切 E6，重试后重新进入骨架并恢复内容（gate 语义一致）', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let cartCalls = 0
  const { api } = makeApi({
    fetchCart: async () => {
      cartCalls += 1
      return cartCalls === 1 ? first.promise : makeCart()
    },
    fetchWarehouses: async () => [{ warehouse_id: 1, name: '深圳仓', is_default: true }],
    fetchAddresses: async () => [],
    fetchCoupons: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
    createQuote: async () => ({
      quote_id: 1,
      quote_version: 1,
      goods_amount_cent: 1000,
      discount_cent: 0,
      payable_cent: 1000,
      min_order_gap_cent: 0,
      expires_at: null,
      payment_methods: ['cod'],
      coupons: [],
    }),
  })
  const page = loadPage('pages/checkout/index.ts', { api, session })

  page.onLoad()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  page.retryLoad()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await flush()
  assert.equal(page.data.loadError, '')
  assert.ok(page.data.quote !== null)
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.loading, false)
})

test('order/list：超时后下拉重启骨架；静默刷新失败保留列表 + 错误提示', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let calls = 0
  const row = {
    order_no: 'SO-1',
    customer_status: 'pending_payment',
    channel: 'self',
    warehouse_name: '深圳仓',
    company_name: '甲便利店',
    payable_cent: 1000,
    paid_cent: 0,
    placed_at: '2026-12-21T02:00:00Z',
    payment_method: 'online',
    cod_overdue: false,
  }
  const { api } = makeApi({
    fetchOrders: async () => {
      calls += 1
      if (calls === 1) return first.promise
      if (calls === 2) return { items: [row], page: { page: 1, page_size: 10, total: 1 } }
      throw new Error('网络异常')
    },
  })
  const page = loadPage('pages/order/list/index.ts', { api, session })

  page.onLoad()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  assert.equal(page.data.items.length, 1)
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')

  // 有缓存内容时 onShow 静默刷新失败：保留列表，不整页换成错误框
  page.onShow()
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
})

// ---------- 首页静默刷新失败（S2 遗留） ----------

test('index：静默刷新失败保留内容与身份 + 顶部提示条，不切回 E4 登录引导', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let fail = false
  const { api } = makeApi({
    fetchMe: async () => {
      if (fail) throw new Error('网络异常')
      return {
        user_id: 1,
        identity_id: 1,
        identity_code: 'YW0001',
        identity_kind: 'salesperson',
        group_name: '一组',
        permissions: [],
        can_view_cost: false,
      }
    },
    miniLogin: async () => ({ token: 't', identity_id: 1, expires_in_seconds: 7200 }),
  })
  const page = loadPage('pages/index/index.ts', { api, session })

  await page.refresh()
  tickSkeletonExit(t)
  assert.equal(page.data.loggedIn, true)
  assert.equal(page.data.identityCode, 'YW0001')
  assert.equal(page.data.skeletonState, 'done')

  fail = true
  await page.refresh()
  assert.equal(page.data.loggedIn, true, '静默刷新失败不得切回 E4')
  assert.equal(page.data.identityCode, 'YW0001')
  assert.equal(page.data.noticeMessage, '网络异常')
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')

  const wxml = readFileSync(path.join(ROOT, 'pages/index/index.wxml'), 'utf8')
  assert.ok(wxml.includes('notice-bar'))
  assert.ok(wxml.includes('noticeMessage'))
  assert.ok(wxml.includes('bindtap="retryLoad"'))
})

// ---------- onShow 缓存静默刷新 ----------

test('aftersale/home：onShow 有缓存时静默刷新（不闪骨架）', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let items = [makeAfterSale({ after_sale_no: 'AS-1' })]
  const { api, calls } = makeApi({
    fetchMyAfterSales: async () => ({ items, page: { page: 1, page_size: 10, total: 1 } }),
  })
  const page = loadPage('packages/aftersale/pages/home/index.ts', { api, session })

  page.onLoad({})
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.items.length, 1)

  items = [makeAfterSale({ after_sale_no: 'AS-2' })]
  page.onShow()
  await flush()
  assert.equal(calls.fetchMyAfterSales, 2)
  assert.equal(page.data.skeletonState, 'done', 'onShow 缓存刷新不重新进入骨架')
  assert.equal(page.data.items[0].after_sale_no, 'AS-2')
})

test('salesman/home：onShow 缓存静默刷新，失败保留内容 + 提示；403 进 E3', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let mode = 'ok'
  const { api, calls } = makeApi({
    fetchMe: async () => {
      if (mode === 'fail') throw new Error('网络异常')
      if (mode === 'forbidden') {
        const error = new Error('身份已停用')
        error.status = 403
        throw error
      }
      return {
        user_id: 1,
        identity_id: 1,
        identity_code: 'YW0001',
        identity_kind: 'salesperson',
        group_name: '一组',
        permissions: [],
        can_view_cost: false,
      }
    },
  })
  const page = loadPage('packages/salesman/pages/home/index.ts', { api, session })

  page.onShow()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.identityCode, 'YW0001')

  mode = 'fail'
  page.onShow()
  await flush()
  assert.equal(calls.fetchMe, 2)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.identityCode, 'YW0001')
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')

  mode = 'forbidden'
  page.onShow()
  await flush()
  assert.equal(page.data.forbidden, true)
  const wxml = readFileSync(path.join(ROOT, 'packages/salesman/pages/home/index.wxml'), 'utf8')
  assert.ok(wxml.includes('当前身份不能代客下单'))
})

test('salesman/assist/cart：onShow 缓存静默刷新，失败保留列表', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  session.state.profile = { customer_id: 1, company_name: '甲便利店', contact_name: '张三', phone: '13800000000' }
  session.state.acting = 1
  let fail = false
  const { api, calls } = makeApi({
    fetchCart: async () => {
      if (fail) throw new Error('网络异常')
      return makeCart()
    },
  })
  const page = loadPage('packages/salesman/pages/assist/cart/index.ts', { api, session })

  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.rows.length, 1)

  fail = true
  page.onShow()
  await flush()
  assert.equal(calls.fetchCart, 2)
  assert.equal(page.data.rows.length, 1, '静默刷新失败应保留列表')
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.skeletonState, 'done')
})

// ---------- 超时后下拉：覆盖本片其余新增页面 ----------

test('S3 其余页面：8s 超时切 E6，超时后下拉重启骨架并恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  const scenarios = [
    {
      name: 'coupon/list',
      rel: 'pages/coupon/list/index.ts',
      api: {
        fetchCoupons: async () => ({
          items: [
            {
              coupon_instance_id: 1,
              coupon_id: 1,
              name: '满减券',
              face_cent: 2000,
              threshold_cent: 50000,
              expires_at: '2026-12-31T15:59:00Z',
              status: 'available',
              source: 'self',
              unavailable_reason: null,
            },
          ],
          page: { page: 1, page_size: 20, total: 1 },
        }),
      },
      start: (page) => page.onLoad(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.items.length, 1),
    },
    {
      name: 'notifications',
      rel: 'pages/notifications/index.ts',
      api: {
        fetchNotifications: async () => ({
          items: [
            {
              notification_id: 1,
              node: 'order_submitted',
              title: '订单已提交',
              body: '订单已提交',
              status: 'sent',
              order_id: 1,
              is_read: false,
              read_at: null,
              created_at: '2026-12-21T02:00:00Z',
            },
          ],
          page: { page: 1, page_size: 50, total: 1, unread: 1 },
        }),
        fetchSubscriptionPreferences: async () => ({ items: [] }),
      },
      start: (page) => page.onLoad(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.items.length, 1),
    },
    {
      name: 'marketing/home',
      rel: 'pages/marketing/home/index.ts',
      api: {
        fetchHomeLayout: async () => ({
          banners: [
            {
              id: 1,
              title: 'Banner A',
              image_file_id: null,
              link_type: 'none',
              link_ref: '',
              sort_no: 1,
              status: 'enabled',
            },
          ],
          nav_items: [],
          popup_ads: [],
          pages: [],
        }),
        downloadPublicImage: async () => '',
      },
      start: (page) => page.onLoad(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.banners.length, 1),
    },
    {
      name: 'marketing/page',
      rel: 'pages/marketing/page/index.ts',
      api: {
        fetchPublishedPage: async () => ({
          page_id: 1,
          slug: 'member-day',
          title: '会员日',
          version_id: 1,
          version_no: 1,
          published_at: '2026-12-21T00:00:00Z',
          components: [{ component_type: 'notice', sort_no: 1, title: '公告', config: { text: '早安' }, ref_ids: [] }],
        }),
        downloadPublicImage: async () => '',
      },
      start: (page) => page.onLoad({ slug: 'member-day' }),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.blocks.length, 1),
    },
    {
      name: 'salesman/assist/customers',
      rel: 'packages/salesman/pages/assist/customers/index.ts',
      api: {
        fetchCustomers: async () => ({
          items: [
            {
              customer_id: 1,
              company_name: '甲便利店',
              contact_name: '张三',
              phone: '13800000000',
              status: 'approved',
              level_name: 'VIP',
              payment_methods: ['cod'],
            },
          ],
          page: { page: 1, page_size: 20, total: 1 },
        }),
      },
      start: (page) => page.onLoad(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.items.length, 1),
    },
    {
      name: 'salesman/assist/cart',
      rel: 'packages/salesman/pages/assist/cart/index.ts',
      setup: (session) => {
        session.state.profile = { customer_id: 1, company_name: '甲便利店', contact_name: '张三', phone: '13800000000' }
        session.state.acting = 1
      },
      api: { fetchCart: async () => makeCart() },
      start: (page) => page.onShow(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.rows.length, 1),
    },
    {
      name: 'aftersale/home',
      rel: 'packages/aftersale/pages/home/index.ts',
      api: { fetchMyAfterSales: async () => ({ items: [makeAfterSale()], page: { page: 1, page_size: 10, total: 1 } }) },
      start: (page) => page.onLoad({}),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.items.length, 1),
    },
    {
      name: 'aftersale/detail',
      rel: 'packages/aftersale/pages/detail/index.ts',
      api: { fetchAfterSale: async () => makeAfterSale() },
      start: (page) => page.onLoad({ after_sale_no: 'AS-1' }),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.detail.after_sale_no, 'AS202612210001'),
    },
    {
      name: 'salesman/home',
      rel: 'packages/salesman/pages/home/index.ts',
      api: {
        fetchMe: async () => ({
          user_id: 1,
          identity_id: 1,
          identity_code: 'YW0001',
          identity_kind: 'salesperson',
          group_name: '一组',
          permissions: [],
          can_view_cost: false,
        }),
      },
      start: (page) => page.onShow(),
      refresh: (page) => page.onPullDownRefresh(),
      assert: (page) => assert.equal(page.data.identityCode, 'YW0001'),
    },
  ]

  for (const scenario of scenarios) {
    resetWxState()
    const session = makeSession()
    if (scenario.setup) scenario.setup(session)
    let hold = true
    const gate = deferred()
    const wrapped = {}
    for (const [name, fn] of Object.entries(scenario.api)) {
      wrapped[name] = async (...args) => {
        if (hold) {
          hold = false
          return gate.promise
        }
        return fn(...args)
      }
    }
    const { api } = makeApi(wrapped)
    const page = loadPage(scenario.rel, { api, session })

    scenario.start(page)
    await flush()
    assert.equal(page.data.skeletonState, 'loading', `${scenario.name} 首屏应显示骨架`)
    t.mock.timers.tick(8000)
    await flush()
    assert.equal(page.data.timedOut, true, `${scenario.name} 8s 超时应切 E6`)
    assert.equal(page.data.loading, false, `${scenario.name} 超时后 loading 应复位`)

    const refresh = scenario.refresh(page)
    await flush()
    assert.equal(page.data.timedOut, false, `${scenario.name} 下拉后应清超时态`)
    assert.equal(page.data.skeletonState, 'loading', `${scenario.name} 超时后下拉应重启骨架`)
    await refresh
    await flush()
    scenario.assert(page)
    tickSkeletonExit(t)
    assert.equal(page.data.skeletonState, 'done', `${scenario.name} 恢复后骨架应退场`)
    assert.equal(page.data.loading, false, `${scenario.name} 恢复后 loading 应复位`)
  }
})

// ---------- 返工：失败分支不翻内容态 / 迟到响应 / 主包购物车 / 首页补齐 ----------

test('notifications：首次加载失败保持 E6（300ms 后不翻内容），重试重新进入骨架', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let calls = 0
  const { api } = makeApi({
    fetchNotifications: async () => {
      calls += 1
      if (calls === 1) throw new Error('网络异常')
      return {
        items: [
          {
            notification_id: 1,
            node: 'order_submitted',
            title: '订单已提交',
            body: '订单已提交',
            status: 'sent',
            order_id: 1,
            is_read: false,
            read_at: null,
            created_at: '2026-12-21T02:00:00Z',
          },
        ],
        page: { page: 1, page_size: 50, total: 1, unread: 1 },
      }
    },
    fetchSubscriptionPreferences: async () => ({ items: [] }),
  })
  const page = loadPage('pages/notifications/index.ts', { api, session })

  page.onLoad()
  await flush()
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.skeletonState, 'done')

  // 300ms 后仍保持 E6（loaded 不得被 onDone 置真）
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')

  page.retry()
  await flush()
  assert.equal(page.data.skeletonState, 'loading', '重试应重新进入骨架')
  assert.equal(page.data.errorMessage, '')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
})

test('salesman/home：首次加载失败保持 E6（300ms 后不翻内容），重试重新进入骨架', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let mode = 'fail'
  const { api } = makeApi({
    fetchMe: async () => {
      if (mode === 'fail') throw new Error('网络异常')
      return {
        user_id: 1,
        identity_id: 1,
        identity_code: 'YW0001',
        identity_kind: 'salesperson',
        group_name: '一组',
        permissions: [],
        can_view_cost: false,
      }
    },
  })
  const page = loadPage('packages/salesman/pages/home/index.ts', { api, session })

  page.onShow()
  await flush()
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.skeletonState, 'done')

  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '网络异常')

  mode = 'ok'
  page.retryLoad()
  await flush()
  assert.equal(page.data.skeletonState, 'loading', '重试应重新进入骨架')
  assert.equal(page.data.errorMessage, '')
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.identityCode, 'YW0001')
})

test('aftersale/home：8s 超时后迟到响应不再落地，下拉后重新拉取', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let calls = 0
  const { api } = makeApi({
    fetchMyAfterSales: async () => {
      calls += 1
      if (calls === 1) return first.promise
      return { items: [makeAfterSale({ after_sale_no: 'AS-2' })], page: { page: 1, page_size: 10, total: 1 } }
    },
  })
  const page = loadPage('packages/aftersale/pages/home/index.ts', { api, session })

  page.onLoad({})
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)

  first.resolve({ items: [makeAfterSale({ after_sale_no: 'AS-LATE' })], page: { page: 1, page_size: 10, total: 1 } })
  await flush()
  assert.equal(page.data.items.length, 0, '超时后迟到响应不得落地')
  assert.equal(page.data.timedOut, true)

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].after_sale_no, 'AS-2')
})

test('customers：超时钩子不置 loaded；下拉重试重新进入骨架并恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let calls = 0
  const { api } = makeApi({
    fetchCustomers: async () => {
      calls += 1
      if (calls === 1) return first.promise
      return {
        items: [
          {
            customer_id: 1,
            company_name: '甲便利店',
            contact_name: '张三',
            phone: '13800000000',
            status: 'approved',
            level_name: 'VIP',
            payment_methods: ['cod'],
          },
        ],
        page: { page: 1, page_size: 20, total: 1 },
      }
    },
  })
  const page = loadPage('packages/salesman/pages/assist/customers/index.ts', { api, session })

  page.onLoad()
  await flush()
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.loaded, false, '超时钩子不得置 loaded')

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  assert.equal(page.data.items.length, 1)
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.loaded, true)
})

test('cart（主包）：8s 超时切 E6，下拉重试重新进入骨架并恢复', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const first = deferred()
  let calls = 0
  const { api } = makeApi({
    fetchCart: async () => {
      calls += 1
      if (calls === 1) return first.promise
      return makeCart()
    },
  })
  const page = loadPage('pages/cart/index.ts', { api, session })

  page.onShow()
  await flush()
  assert.equal(page.data.skeletonState, 'loading')
  t.mock.timers.tick(8000)
  await flush()
  assert.equal(page.data.timedOut, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.loaded, false)

  const refresh = page.onPullDownRefresh()
  await flush()
  assert.equal(page.data.timedOut, false)
  assert.equal(page.data.skeletonState, 'loading')
  await refresh
  await flush()
  assert.equal(page.data.itemCount, 1)
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.loaded, true)
})

test('order/detail：有缓存时静默刷新失败用 notice-bar（保留内容 + 重试），不整块报错', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  let fail = false
  const { api } = makeApi({
    fetchOrder: async () => {
      if (fail) throw new Error('网络异常')
      return makeOrder({ status: 'completed', customer_status: 'completed' })
    },
  })
  const page = loadPage('pages/order/detail/index.ts', { api, session })

  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.order.order_no, 'SO-1')

  fail = true
  await page.load()
  assert.equal(page.data.order.order_no, 'SO-1', '静默刷新失败保留内容')
  assert.equal(page.data.noticeMessage, '网络异常')
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.loading, false)
  const wxml = readFileSync(path.join(ROOT, 'pages/order/detail/index.wxml'), 'utf8')
  assert.ok(wxml.includes('notice-bar__action" bindtap="retry">重试'))
})

test('index：首页搜索/Banner/热销复用既有 /home-layout 与 /products 接口', async (t) => {
  setupTimers(t)
  resetWxState()
  const session = makeSession()
  const productQueries = []
  const { api } = makeApi({
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 1,
      identity_code: 'KH0001',
      identity_kind: 'customer',
      group_name: '一组',
      permissions: [],
      can_view_cost: false,
    }),
    miniLogin: async () => ({ token: 't', identity_id: 1, expires_in_seconds: 7200 }),
    fetchHomeLayout: async () => ({
      banners: [
        {
          id: 1,
          title: 'Banner A',
          image_file_id: 11,
          link_type: 'page',
          link_ref: 'member-day',
          sort_no: 1,
          status: 'enabled',
        },
      ],
      nav_items: [],
      popup_ads: [],
      pages: [],
    }),
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
    fetchProducts: async (query) => {
      productQueries.push(query)
      return {
        items: [
          {
            product_id: 1,
            name: '青屿小麦啤酒',
            code: 'P1',
            cover_url: null,
            status: 'on',
            sku_count: 1,
            price_range_cent: { min: 5000, max: 6000 },
          },
          {
            product_id: 2,
            name: '无价商品',
            code: 'P2',
            cover_url: 'https://example.com/2.png',
            status: 'on',
            sku_count: 1,
          },
        ],
        page: { page: 1, page_size: 6, total: 2 },
      }
    },
  })
  const page = loadPage('pages/index/index.ts', { api, session })

  await page.refresh()
  tickSkeletonExit(t)
  assert.equal(page.data.loggedIn, true)

  await page.loadHomeContent()
  await flush()
  assert.equal(page.data.banners.length, 1)
  assert.equal(page.data.banners[0].image_path, 'wxfile://tmp/11.png')
  assert.equal(page.data.products.length, 2)
  assert.equal(page.data.products[0].price_text, '¥50.00~60.00')
  assert.equal(page.data.products[1].price_text, '登录查看')
  assert.equal(productQueries[0].keyword, '')

  page.onKeywordInput({ detail: { value: '啤酒' } })
  page.onSearch()
  await flush()
  assert.equal(productQueries[1].keyword, '啤酒')

  page.onBannerTap({ currentTarget: { dataset: { index: 0 } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/marketing/page/index?slug=member-day')
})

// ---------- 静态验收守卫 ----------

test('S3 11 页静态：骨架/空态基类、gate 接入、状态文字不加胶囊、售后 WXML 锚点', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')

  const skeletonPages = [
    'pages/order/detail/index',
    'pages/coupon/list/index',
    'pages/marketing/home/index',
    'pages/marketing/page/index',
    'pages/notifications/index',
    'packages/salesman/pages/home/index',
    'packages/salesman/pages/assist/customers/index',
    'packages/salesman/pages/assist/cart/index',
    'packages/aftersale/pages/home/index',
    'packages/aftersale/pages/detail/index',
  ]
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
  }

  // 表单页（aftersale/create）不用骨架：进入即渲染，只保留按钮 loading
  const createWxml = read('packages/aftersale/pages/create/index.wxml')
  assert.ok(!createWxml.includes('skeleton-host'))
  assert.ok(!createWxml.includes('skeleton-line'))
  assert.ok(createWxml.includes('售后截止'))
  assert.ok(createWxml.includes('退款金额'))
  assert.ok(createWxml.includes('举证图片'))
  assert.ok(createWxml.includes('{{submitting ? \'提交中…\' : \'提交售后\'}}'))

  // 状态标签：三页只用文字色（.status-tone--*），不挂 .tag--status
  const statusPages = [
    'pages/order/detail/index.wxml',
    'packages/aftersale/pages/home/index.wxml',
    'packages/aftersale/pages/detail/index.wxml',
  ]
  for (const rel of statusPages) {
    const wxml = read(rel)
    assert.ok(!wxml.includes('tag--status'), `${rel} 不应被胶囊样式波及`)
    assert.ok(wxml.includes('status-tone--'), `${rel} 应保留 status-tone--* 文字色`)
  }
  assert.ok(read('packages/aftersale/pages/home/index.wxml').includes('售后{{item.status_text}}'))
  assert.ok(read('packages/aftersale/pages/detail/index.wxml').includes('售后{{detail.status_text}}'))

  // 消息中心不再使用微信原生 button；E7 顶部条与空态只保留一个「重新加载」动作
  const notificationsWxml = read('pages/notifications/index.wxml')
  assert.ok(!notificationsWxml.includes('<button'))
  assert.ok(notificationsWxml.includes('mini-btn'))
  for (const rel of [
    'pages/notifications/index.wxml',
    'pages/marketing/home/index.wxml',
    'pages/marketing/page/index.wxml',
  ]) {
    const wxml = read(rel)
    assert.ok(wxml.includes('<view class="notice-bar__text">网络已断开</view>'), `${rel} E7 顶部条应只保留文案`)
    assert.ok(!wxml.includes('notice-bar__action" bindtap="retry">重新加载'), `${rel} E7 顶部条不应再有第二个重新加载`)
  }

  // 券空态统一「已使用」；售后列表「申请售后」为行内右对齐次级控件
  assert.ok(read('pages/coupon/list/index.ts').includes("还没有已使用券"))
  const aftersaleHomeWxml = read('packages/aftersale/pages/home/index.wxml')
  assert.ok(aftersaleHomeWxml.includes('class="after-sale-actions"'))
  assert.ok(aftersaleHomeWxml.includes('class="after-sale-apply"'))
  assert.ok(!aftersaleHomeWxml.includes('btn btn-plain btn-small after-sale-apply'))

  // 售后 3 页测试锚点保留
  assert.ok(read('pages/order/detail/index.wxml').includes('查看售后'))
  assert.ok(read('pages/order/detail/index.wxml').includes('bindtap="goAfterSales"'))
  assert.ok(read('packages/aftersale/pages/home/index.wxml').includes('仅看该订单'))
  assert.ok(read('packages/aftersale/pages/home/index.wxml').includes('bindtap="clearOrderFilter"'))
  const detailWxml = read('packages/aftersale/pages/detail/index.wxml')
  assert.ok(detailWxml.includes('举证材料'))
  assert.ok(detailWxml.includes('bindtap="onOpenProof"'))
  assert.ok(detailWxml.includes('data-id="{{item.file_id}}"'))

  // E1 / E2 / E6 / E7 文案与主操作
  assert.ok(read('pages/coupon/list/index.wxml').includes('去下单'))
  assert.ok(read('pages/notifications/index.wxml').includes('开启订阅消息'))
  const customersWxml = read('packages/salesman/pages/assist/customers/index.wxml')
  assert.ok(customersWxml.includes('还没有客户'))
  assert.ok(customersWxml.includes('没有符合条件的客户'))
  assert.ok(customersWxml.includes('清空搜索条件'))
  assert.ok(read('packages/aftersale/pages/home/index.wxml').includes('还没有售后申请'))
  assert.ok(read('pages/order/detail/index.wxml').includes('这单不属于你的订单'))
  assert.ok(read('packages/salesman/pages/home/index.wxml').includes('当前身份不能代客下单'))
  assert.ok(read('pages/marketing/home/index.wxml').includes('内容没加载出来'))
  assert.ok(read('pages/marketing/home/index.wxml').includes('网络已断开'))

  // E2 / 订单列表筛选条：契约 GET /orders 仅有 customer_status/page/page_size，阻塞点见 S3 证据「与设计稿差异登记」

  // 首页搜索 / Banner / 热销（S3 补齐）
  const indexWxml = read('pages/index/index.wxml')
  assert.ok(indexWxml.includes('搜索商品名称或规格'))
  assert.ok(indexWxml.includes('热销推荐'))
  assert.ok(indexWxml.includes('onBannerTap'))
  assert.ok(read('pages/index/index.ts').includes('fetchProducts'))
  assert.ok(read('pages/index/index.ts').includes('fetchHomeLayout'))

  // 不新增硬编码色值（业务 wxss 无十六进制）
  for (const base of [...skeletonPages, 'packages/aftersale/pages/create/index']) {
    const wxss = read(`${base}.wxss`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxss), `${base}.wxss 不应出现硬编码十六进制色`)
  }
})
