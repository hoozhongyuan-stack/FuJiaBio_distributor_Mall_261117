/**
 * 业务员端 P2 五项收口 + 安全评审 B-1 返工（node --test）：
 * 1) MP-M20 结束代客入口（购物车/结算页/工作台）；
 * 2) customer-picker 可搜索分页选择页 + 拜访/跟进指定客户详情水合；
 * 3) B-1 选择结果只存 customer_id（会话指纹/来源页/短时效），消费后 canonical 水合；
 * 4) 订单列表 403/404 专用态与返回兜底；
 * 5) 注册页登录卡次级出口/中性文案 + invite_token 预检与 422 邀请卡；
 * 6) 静态守卫。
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
  modalConfirm: true,
  navigateTo: [],
  switchTab: [],
  reLaunch: [],
  redirectTo: [],
  navigateBack: [],
  navigateBackFail: false,
  clipboard: [],
  stopPullDown: 0,
  storage: new Map(),
  navBarTitles: [],
  keySeq: 0,
}

function resetWx() {
  wxState.toast = []
  wxState.modal = []
  wxState.modalConfirm = true
  wxState.navigateTo = []
  wxState.switchTab = []
  wxState.reLaunch = []
  wxState.redirectTo = []
  wxState.navigateBack = []
  wxState.navigateBackFail = false
  wxState.clipboard = []
  wxState.stopPullDown = 0
  wxState.storage = new Map()
  wxState.navBarTitles = []
  wxState.keySeq = 0
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  showModal: (options) => {
    wxState.modal.push(options)
    if (typeof options.success === 'function') {
      options.success({ confirm: wxState.modalConfirm, cancel: !wxState.modalConfirm, content: '' })
    }
  },
  navigateTo: (options) => wxState.navigateTo.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  redirectTo: (options) => wxState.redirectTo.push(options),
  navigateBack: (options) => {
    wxState.navigateBack.push(options)
    if (wxState.navigateBackFail && options && typeof options.fail === 'function') {
      options.fail()
    } else if (options && typeof options.success === 'function') {
      options.success()
    }
  },
  setClipboardData: (options) => wxState.clipboard.push(options),
  setNavigationBarTitle: (options) => wxState.navBarTitles.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  getStorageSync: (key) => (wxState.storage.has(key) ? wxState.storage.get(key) : ''),
  setStorageSync: (key, value) => {
    wxState.storage.set(key, value)
  },
  removeStorageSync: (key) => {
    wxState.storage.delete(key)
  },
  getStorageInfoSync: () => ({ keys: [...wxState.storage.keys()] }),
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: '', reduceMotion: false } })
globalThis.getCurrentPages = () => [{}, {}]

async function flush(rounds = 40) {
  for (let i = 0; i < rounds; i += 1) await Promise.resolve()
}

function setupTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 0 })
  t.after(() => t.mock.timers.reset())
}

function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

function makeSession(overrides = {}) {
  const cache = new Map()
  const state = { token: 'token-1', kind: 'salesperson', acting: null, profile: null, ...overrides }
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
    getIdentityKind: () => state.kind,
    setIdentityKind: (kind) => {
      state.kind = kind
    },
    clearIdentityKind: () => {
      state.kind = ''
    },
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
    newIdempotencyKey: (prefix) => {
      wxState.keySeq += 1
      return `${prefix}-key-${wxState.keySeq}`
    },
  }
}

function makeApi(overrides = {}) {
  const calls = {}
  const api = new Proxy(overrides, {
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
  return { api, calls }
}

function loadPage(relPath, apiOverrides = {}, sessionOverrides = {}) {
  const session = makeSession(sessionOverrides)
  const { api, calls } = makeApi(apiOverrides)
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), {
    'utils/api': api,
    'utils/request': makeRequestStub(),
    'utils/session': session.stub,
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return { page, calls, sessionState: session.state, sessionStub: session.stub, cache: session.cache }
}

function pickerHelperFor(sessionStub) {
  return loadTsModule(path.join(ROOT, 'utils/customer.ts'), {
    'utils/session': sessionStub,
  })
}

function apiError(status, message, extra = {}) {
  return { status, message, request_id: `req-${status}`, ...extra }
}

function makeCustomerSummary(overrides = {}) {
  return {
    customer_id: 5,
    identity_code: 'KH0005',
    company_name: '甲便利店',
    store_short_name: '甲店',
    group_name: '南山组',
    contact_name: '张三',
    phone: '13800138000',
    status: 'approved',
    level_id: 1,
    level_name: 'VIP 客户',
    salesperson_id: 2,
    payment_methods: ['cod'],
    reject_reason: null,
    first_approved_at: '2026-01-02T00:00:00Z',
    reviewed_by: null,
    reviewed_by_name: null,
    reviewed_at: null,
    created_at: '2026-01-01T00:00:00Z',
    ...overrides,
  }
}

function makeCustomerDetail(overrides = {}) {
  return {
    ...makeCustomerSummary(),
    addresses: [
      {
        address_id: 31,
        receiver: '张三',
        phone: '13800138000',
        province: '广东省',
        city: '深圳市',
        district: '南山区',
        detail: '科技南路 16 号',
        area_id: null,
        is_default: true,
      },
    ],
    ownership_changes: [],
    ...overrides,
  }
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

// ---------- 1. MP-M20 结束代客 ----------

test('MP-M20 结束代客：购物车/工作台直接清理并 reLaunch 工作台，结算页二次确认且提交中禁用', () => {
  resetWx()
  const profile = { customer_id: 7, company_name: '甲便利店', contact_name: '张三', phone: '13800138000' }

  const cart = loadPage('packages/salesman/pages/assist/cart/index.ts', {}, { acting: 7, profile })
  cart.page.onEndActing()
  assert.equal(cart.sessionState.acting, null)
  assert.equal(cart.sessionState.profile, null)
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index')
  const cartWxml = readFileSync(path.join(ROOT, 'packages/salesman/pages/assist/cart/index.wxml'), 'utf8')
  assert.ok(cartWxml.includes('wx:if="{{actingCustomerId > 0}}"'), '无代客时隐藏结束代客')

  resetWx()
  const home = loadPage('packages/salesman/pages/home/index.ts', {}, { acting: 7, profile })
  home.page.onEndActing()
  assert.equal(home.sessionState.acting, null)
  assert.equal(home.sessionState.profile, null)
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index')

  resetWx()
  const checkout = loadPage('pages/checkout/index.ts', {}, { acting: 7, profile })
  wxState.modalConfirm = false
  checkout.page.onEndActing()
  assert.equal(wxState.modal.at(-1).title, '结束代客')
  assert.equal(checkout.sessionState.acting, 7, '取消二次确认不得清理代客')
  assert.equal(wxState.reLaunch.length, 0)

  checkout.page.setData({ submitting: true })
  checkout.page.onEndActing()
  assert.equal(wxState.modal.length, 1, '提交中不得弹出结束代客确认')
  assert.equal(checkout.sessionState.acting, 7, '提交中不得清理代客')
  assert.equal(wxState.reLaunch.length, 0)
  const checkoutWxml = readFileSync(path.join(ROOT, 'pages/checkout/index.wxml'), 'utf8')
  assert.ok(checkoutWxml.includes('acting-end--disabled'))

  checkout.page.setData({ submitting: false })
  wxState.modalConfirm = true
  checkout.page.onEndActing()
  assert.equal(checkout.sessionState.acting, null)
  assert.equal(checkout.sessionState.profile, null)
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index')

  for (const rel of [
    'packages/salesman/pages/assist/cart/index.wxml',
    'packages/salesman/pages/home/index.wxml',
    'pages/checkout/index.wxml',
  ]) {
    const wxml = readFileSync(path.join(ROOT, rel), 'utf8')
    assert.ok(wxml.includes('结束代客'), `${rel} 缺结束代客入口`)
    assert.ok(wxml.includes('bindtap="onEndActing"'), `${rel} 缺结束代客 handler`)
  }
})

// ---------- 2. B-1 选择结果持久化与消费 ----------

test('B-1 会话清理：setToken 变更/clearToken/身份切换清掉选择键', () => {
  resetWx()
  const session = loadTsModule(path.join(ROOT, 'utils/session.ts'))
  const customer = loadTsModule(path.join(ROOT, 'utils/customer.ts'), {
    'utils/session': session,
  })
  session.setToken('token-a')
  session.setIdentityKind('salesperson')
  customer.writeCustomerPickerSelection(5, 'visit')
  assert.ok(wxState.storage.has('b2b_customer_picker_selection'))
  session.setToken('token-b')
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, '令牌变更应清选择键')

  customer.writeCustomerPickerSelection(5, 'visit')
  session.setIdentityKind('customer')
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, '身份切换应清选择键')

  customer.writeCustomerPickerSelection(5, 'visit')
  session.clearToken()
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, '退出登录应清选择键')
})

test('B-1 选择结果不落 PII；篡改/非法 id/过期/来源或会话不匹配均不生效', async () => {
  resetWx()
  const session = makeSession({ token: 'token-A', kind: 'salesperson' })
  const helper = pickerHelperFor(session.stub)
  helper.writeCustomerPickerSelection(5, 'visit')
  const stored = wxState.storage.get('b2b_customer_picker_selection')
  assert.deepEqual(Object.keys(stored).sort(), ['context', 'customer_id', 'exp', 'source'])
  assert.equal(stored.customer_id, 5)
  assert.equal(stored.source, 'visit')
  assert.equal(typeof stored.exp, 'number')
  assert.ok(stored.exp > Date.now())
  assert.equal('company_name' in stored, false)
  assert.equal('phone' in stored, false)
  assert.equal('contact_name' in stored, false)

  // 非法 customer_id（0/负数/非安全整数）不生效且清除
  for (const badId of [0, -1, 1.5, '5', 9007199254740992]) {
    helper.writeCustomerPickerSelection(5, 'visit')
    const record = wxState.storage.get('b2b_customer_picker_selection')
    record.customer_id = badId
    wxState.storage.set('b2b_customer_picker_selection', record)
    assert.equal(helper.takeCustomerPickerSelection('visit'), null)
    assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false)
  }

  // 过期 / 来源不匹配 / 会话不匹配 均清除不使用
  helper.writeCustomerPickerSelection(5, 'visit')
  wxState.storage.get('b2b_customer_picker_selection').exp = -1
  assert.equal(helper.takeCustomerPickerSelection('visit'), null)
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false)

  helper.writeCustomerPickerSelection(5, 'visit')
  assert.equal(helper.takeCustomerPickerSelection('follow-up'), null)
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false)

  helper.writeCustomerPickerSelection(5, 'visit')
  const otherSession = makeSession({ token: 'token-B', kind: 'salesperson' })
  const otherHelper = pickerHelperFor(otherSession.stub)
  assert.equal(otherHelper.takeCustomerPickerSelection('visit'), null)
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false)
})

test('B-1 A 选客户未消费→换 B 账号：拜访/跟进均不展示 A 的 PII', async () => {
  for (const [rel, source, extraApi] of [
    [
      'packages/salesman/pages/visit/index.ts',
      'visit',
      { fetchSalesVisits: async () => ({ items: [] }) },
    ],
    [
      'packages/salesman/pages/follow-up/index.ts',
      'follow-up',
      { fetchSalesFollowUps: async () => ({ items: [] }) },
    ],
  ]) {
    resetWx()
    const sessionA = makeSession({ token: 'token-A', kind: 'salesperson' })
    pickerHelperFor(sessionA.stub).writeCustomerPickerSelection(5, source)
    assert.ok(wxState.storage.has('b2b_customer_picker_selection'))

    let detailCalls = 0
    const pageB = loadPage(
      rel,
      {
        fetchCustomerDetail: async () => {
          detailCalls += 1
          return makeCustomerDetail({ customer_id: 5, company_name: '甲便利店', contact_name: '张三', phone: '13800138000' })
        },
        ...extraApi,
      },
      { token: 'token-B', kind: 'salesperson' },
    )
    pageB.page.onLoad({})
    await flush()
    pageB.page.onShow()
    await flush()
    assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, `${rel} 不匹配选择键应清除`)
    assert.equal(detailCalls, 0, `${rel} 不匹配会话不得触发详情水合`)
    assert.equal(pageB.page.data.selectedCustomerId, 0)
    assert.equal(pageB.page.data.selectedLabel, '')
    assert.equal(pageB.page.data.selectedContact, '')
    assert.ok(!JSON.stringify(pageB.page.data).includes('甲便利店'), `${rel} 不得展示 A 的 PII`)
  }
})

test('B-1 篡改 storage 的标签不生效：消费后只认服务端详情 canonical 字段', async () => {
  resetWx()
  const session = makeSession({ token: 'token-1', kind: 'salesperson' })
  const helper = pickerHelperFor(session.stub)
  const { page } = loadPage(
    'packages/salesman/pages/visit/index.ts',
    {
      fetchCustomerDetail: async (id) =>
        makeCustomerDetail({
          customer_id: id,
          company_name: '服务端客户',
          contact_name: '李四',
          phone: '13900139000',
        }),
      fetchSalesVisits: async () => ({ items: [] }),
    },
    { token: 'token-1', kind: 'salesperson' },
  )
  page.onLoad({})
  await flush()
  helper.writeCustomerPickerSelection(8, 'visit')
  const record = wxState.storage.get('b2b_customer_picker_selection')
  record.company_name = '伪造公司'
  record.contact_name = '伪造联系人'
  record.phone = '00000000000'
  wxState.storage.set('b2b_customer_picker_selection', record)
  page.onShow()
  await flush()
  assert.equal(page.data.selectedCustomerId, 8)
  assert.equal(page.data.selectedLabel, '服务端客户')
  assert.equal(page.data.selectedContact, '李四 · 13900139000')
  assert.ok(!JSON.stringify(page.data).includes('伪造'))
})

test('B-1 onShow 先消费选择再处理 loading 守卫：水合在途返回时不会滞留到下次 onShow', async () => {
  resetWx()
  const session = makeSession({ token: 'token-1', kind: 'salesperson' })
  const helper = pickerHelperFor(session.stub)
  const first = deferred()
  const { page } = loadPage(
    'packages/salesman/pages/visit/index.ts',
    {
      fetchCustomerDetail: async (id) => {
        if (id === 5) return first.promise
        return makeCustomerDetail({ customer_id: 6, company_name: '乙超市' })
      },
      fetchSalesVisits: async () => ({ items: [] }),
    },
    { token: 'token-1', kind: 'salesperson' },
  )
  page.onLoad({ customer_id: '5' })
  assert.equal(page.data.loading, true)
  helper.writeCustomerPickerSelection(6, 'visit')
  page.onShow()
  await flush()
  assert.equal(page.data.selectedCustomerId, 6)
  assert.equal(page.data.selectedLabel, '乙超市')
  assert.equal(page.data.loading, false)
  first.resolve(makeCustomerDetail({ customer_id: 5, company_name: '旧客户' }))
  await flush()
  assert.equal(page.data.selectedCustomerId, 6, '迟到的旧详情响应不得覆盖新选择')
  assert.equal(page.data.selectedLabel, '乙超市')
})

test('拜访/跟进：指定客户用详情接口水合，404/越界明确报错且不回退；load 重置 historyLoading', async (t) => {
  setupTimers(t)
  for (const [rel, source, extraApi] of [
    [
      'packages/salesman/pages/visit/index.ts',
      'visit',
      { fetchSalesVisits: async () => ({ items: [] }) },
    ],
    [
      'packages/salesman/pages/follow-up/index.ts',
      'follow-up',
      { fetchSalesFollowUps: async () => ({ items: [] }) },
    ],
  ]) {
    resetWx()
    let detailCalls = 0
    let listCalls = 0
    const ok = loadPage(rel, {
      fetchCustomerDetail: async (customerId) => {
        detailCalls += 1
        return makeCustomerDetail({ customer_id: customerId })
      },
      fetchCustomers: async () => {
        listCalls += 1
        throw new Error('不应再拉取 page_size:100 客户列表')
      },
      ...extraApi,
    })
    ok.page.onLoad({ customer_id: '5' })
    await flush()
    assert.equal(detailCalls, 1, `${rel} 指定客户应走详情接口水合`)
    assert.equal(listCalls, 0, `${rel} 不得拉取客户列表兜底`)
    assert.equal(ok.page.data.selectedCustomerId, 5)
    assert.equal(ok.page.data.selectedLabel, '甲便利店')
    ok.page.goCustomerPicker()
    assert.equal(
      wxState.navigateTo.at(-1).url,
      `/packages/salesman/pages/customer-picker/index?selected_id=5&source=${source}`,
    )

    resetWx()
    const missing = loadPage(rel, {
      fetchCustomerDetail: async () => {
        throw apiError(404, '客户不存在')
      },
      fetchCustomers: async () => {
        listCalls += 1
        return { items: [makeCustomerSummary({ customer_id: 99 })], page: { page: 1, page_size: 100, total: 1 } }
      },
      ...extraApi,
    })
    missing.page.onLoad({ customer_id: '404' })
    await flush()
    assert.equal(missing.page.data.selectedCustomerId, 0, `${rel} 找不到指定客户不得退回第一个客户`)
    assert.equal(missing.page.data.selectedLabel, '')
    assert.match(missing.page.data.customerError, /不存在|客户范围/)
    assert.equal(listCalls, 0)

    resetWx()
    const forbidden = loadPage(rel, {
      fetchCustomerDetail: async () => {
        throw apiError(403, '仅业务员')
      },
      ...extraApi,
    })
    forbidden.page.onLoad({ customer_id: '5' })
    await flush()
    assert.equal(forbidden.page.data.forbidden, true)
    assert.equal(forbidden.page.data.selectedCustomerId, 0)

    // load 重置 historyLoading
    resetWx()
    const resetHistory = loadPage(rel, {
      fetchCustomerDetail: async () => {
        throw apiError(404, '客户不存在')
      },
      ...extraApi,
    })
    resetHistory.page.setData({ historyLoading: true })
    await resetHistory.page.load(404)
    assert.equal(resetHistory.page.data.historyLoading, false, `${rel} load 应重置 historyLoading`)
  }
})

// ---------- 3. customer-picker 行为 ----------

test('customer-picker：已提交关键词驱动分页，输入未搜索不混用新词', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  const { page } = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async (query) => {
      queries.push(query)
      if (query.page === 2) {
        return {
          items: [makeCustomerSummary({ customer_id: 21, company_name: '第21个' })],
          page: { page: 2, page_size: 20, total: 21 },
        }
      }
      return {
        items: Array.from({ length: 20 }, (_, index) =>
          makeCustomerSummary({ customer_id: index + 1, company_name: `客户${index + 1}` }),
        ),
        page: { page: 1, page_size: 20, total: 21 },
      }
    },
  })
  page.onLoad({ source: 'visit' })
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(queries[0], { keyword: '', page: 1, page_size: 20 })

  // 输入框改动但未搜索：上拉必须继续用已提交关键词 ''
  page.onKeywordInput({ detail: { value: '乙' } })
  page.onReachBottom()
  await flush()
  assert.equal(queries.at(-1).keyword, '', '未搜索的新词不得混入分页')
  assert.equal(queries.at(-1).page, 2)

  page.onSearch()
  await flush()
  assert.equal(queries.at(-1).keyword, '乙')
  assert.equal(queries.at(-1).page, 1)
})

test('customer-picker：在途搜索不被静默丢弃，迟到的旧搜索结果不覆盖新搜索', async (t) => {
  setupTimers(t)
  resetWx()
  const requests = new Map()
  const queries = []
  const { page } = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async (query) => {
      queries.push(query)
      const d = deferred()
      requests.set(`${query.keyword}:${query.page}`, d)
      return d.promise
    },
  })
  page.onLoad({ source: 'visit' })
  await flush()
  page.onKeywordInput({ detail: { value: '甲' } })
  page.onSearch()
  await flush()
  assert.equal(queries.length, 2, '在途时再次搜索必须发出新请求')
  assert.equal(queries[1].keyword, '甲')

  page.onKeywordInput({ detail: { value: '乙' } })
  page.onSearch()
  await flush()
  assert.equal(queries.length, 3)
  assert.equal(queries[2].keyword, '乙')

  requests.get('甲:1').resolve({
    items: [makeCustomerSummary({ customer_id: 1, company_name: '甲结果' })],
    page: { page: 1, page_size: 20, total: 1 },
  })
  requests.get('乙:1').resolve({
    items: [makeCustomerSummary({ customer_id: 2, company_name: '乙结果' })],
    page: { page: 1, page_size: 20, total: 1 },
  })
  requests.get(':1').resolve({
    items: [makeCustomerSummary({ customer_id: 3, company_name: '初始结果' })],
    page: { page: 1, page_size: 20, total: 1 },
  })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].company_name, '乙结果', '只认最后一次搜索响应')
  assert.equal(page.data.loading, false)
})

test('customer-picker：选择导航锁；navigateBack 失败清键并回退工作台；成功路径保留键待消费', async (t) => {
  setupTimers(t)
  const mount = async () => {
    const { page, sessionStub } = loadPage('packages/salesman/pages/customer-picker/index.ts', {
      fetchCustomers: async () => ({
        items: [makeCustomerSummary({ customer_id: 6, company_name: '乙超市' })],
        page: { page: 1, page_size: 20, total: 1 },
      }),
    })
    page.onLoad({ selected_id: '9007199254740992', source: 'visit' })
    await flush()
    tickSkeletonExit(t)
    return { page, sessionStub }
  }

  resetWx()
  const success = await mount()
  assert.equal(success.page.data.selectedId, 0, '非法 selected_id 不生效')
  success.page.onSelect({ currentTarget: { dataset: { id: 6 } } })
  success.page.onSelect({ currentTarget: { dataset: { id: 6 } } })
  assert.equal(wxState.navigateBack.length, 1, '导航锁：连点只回退一页')
  assert.equal(success.page.data.selecting, true)
  const stored = wxState.storage.get('b2b_customer_picker_selection')
  assert.equal(stored.customer_id, 6)
  assert.equal(stored.source, 'visit')
  assert.deepEqual(Object.keys(stored).sort(), ['context', 'customer_id', 'exp', 'source'])
  assert.equal(wxState.redirectTo.length, 0)
  assert.equal(success.page.data.selectedId, 6)

  resetWx()
  wxState.navigateBackFail = true
  const failed = await mount()
  failed.page.onSelect({ currentTarget: { dataset: { id: 6 } } })
  assert.equal(wxState.navigateBack.length, 1)
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, 'navigateBack 失败不得留键')
  assert.equal(wxState.redirectTo.at(-1).url, '/packages/salesman/pages/home/index')

  resetWx()
  const noSource = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async () => ({
      items: [makeCustomerSummary({ customer_id: 6 })],
      page: { page: 1, page_size: 20, total: 1 },
    }),
  })
  noSource.page.onLoad({ selected_id: '6' })
  await flush()
  tickSkeletonExit(t)
  noSource.page.onSelect({ currentTarget: { dataset: { id: 6 } } })
  assert.equal(wxState.navigateBack.length, 0, '缺少来源页不得回传')
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false)
})

// ---------- 4. 订单列表 403/404 专用态 ----------

test('订单列表：403/404 专用态、按钮文案与返回行为一致、navigateBack 成功/失败路径', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = '403'
  const { page } = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => {
      if (mode === '403') throw apiError(403, '没有权限执行该操作')
      if (mode === '404') throw apiError(404, '数据不存在')
      return { items: [], page: { page: 1, page_size: 10, total: 0 } }
    },
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.errorKind, 'forbidden')
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.requestId, 'req-403')
  assert.equal(page.data.backLabel, '返回上一页')

  // navigateBack 成功路径：不触发首页兜底
  wxState.navigateBackFail = false
  page.goBack()
  assert.equal(wxState.navigateBack.length, 1)
  assert.equal(wxState.reLaunch.length, 0)

  // navigateBack 失败兜底
  wxState.navigateBackFail = true
  page.goBack()
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')

  mode = '404'
  page.retry()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.errorKind, 'notFound')
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.requestId, 'req-404')

  // 无页面栈：按钮文案改为「回到首页」，点击直接 reLaunch 不调用 navigateBack
  const originalGetCurrentPages = globalThis.getCurrentPages
  globalThis.getCurrentPages = () => [{}]
  try {
    resetWx()
    const noStack = loadPage('pages/order/list/index.ts', {
      fetchOrders: async () => {
        throw apiError(403, '没有权限执行该操作')
      },
    })
    noStack.page.onLoad()
    await flush()
    tickSkeletonExit(t)
    assert.equal(noStack.page.data.backLabel, '回到首页')
    noStack.page.goBack()
    assert.equal(wxState.navigateBack.length, 0)
    assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')
  } finally {
    globalThis.getCurrentPages = originalGetCurrentPages
  }

  const wxml = readFileSync(path.join(ROOT, 'pages/order/list/index.wxml'), 'utf8')
  assert.ok(wxml.includes("errorKind === 'forbidden'"))
  assert.ok(wxml.includes("errorKind === 'notFound'"))
  assert.ok(wxml.includes('{{backLabel}}'))
  assert.ok(wxml.includes('订单列表不存在或暂不可用'))
  assert.ok(wxml.includes('bindtap="goBack"'))
  const homeWxml = readFileSync(path.join(ROOT, 'packages/salesman/pages/home/index.wxml'), 'utf8')
  assert.ok(homeWxml.includes('bindtap="goOrders"'), '工作台保留「我的订单」入口')
})

// ---------- 5. P-INV-7 / P-INV-8 注册页 ----------

test('P-INV-7 注册页登录卡：中性文案 + 先逛逛/回首页次级出口', async () => {
  resetWx()
  const { page } = loadPage('pages/register/index.ts', {}, { token: '' })
  page.onLoad()
  await flush()
  assert.equal(page.data.state, 'login')
  const wxml = readFileSync(path.join(ROOT, 'pages/register/index.wxml'), 'utf8')
  const loginStart = wxml.indexOf("wx:elif=\"{{state === 'login'}}\"")
  const loginEnd = wxml.indexOf('<!-- 非客户身份 403 -->')
  const loginCard = wxml.slice(loginStart, loginEnd)
  assert.ok(loginCard.includes('先逛逛'))
  assert.ok(loginCard.includes('回首页'))
  assert.ok(loginCard.includes('bindtap="goCategory"'))
  assert.ok(loginCard.includes('bindtap="goIndex"'))
  assert.ok(!loginCard.includes('采购资格'))
  assert.ok(!loginCard.includes('采购价'))
  assert.ok(!loginCard.includes('库存'))
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
  page.goIndex()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
})

test('P-INV-8 invite_token 超长预检直接拦截；清除邀请信息后可继续提交', async () => {
  resetWx()
  const submitted = []
  const longToken = 'x'.repeat(129)
  const { page } = loadPage('pages/register/index.ts', {
    resolveInvite: async () => {
      throw new Error('超长 token 不应调用 resolve')
    },
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      return { customer_id: 9, status: 'pending' }
    },
  })
  page.onLoad({ invite_token: longToken })
  await flush()
  assert.equal(page.data.state, 'form')
  assert.equal(page.data.inviteToken, longToken)
  assert.match(page.data.inviteError, /128/)
  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  page.onToggleInviteConfirm()
  await page.onSubmit()
  assert.equal(submitted.length, 0, '超长 invite_token 必须提交前直接拦截')
  assert.match(page.data.inviteError, /128/)
  assert.equal(page.data.submitting, false)

  page.onClearInviteAndContinue()
  assert.equal(page.data.inviteToken, '')
  assert.equal(page.data.inviteError, '')
  assert.equal('invite_token' in page.data.fieldErrors, false)
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  assert.equal('invite_token' in submitted[0], false)
})

test('P-INV-8 后端 422 invite_token 落到邀请卡、取消确认态并提供清除继续', async () => {
  resetWx()
  const submitted = []
  let first = true
  const { page } = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      if (first) {
        first = false
        throw apiError(422, '参数校验失败', {
          details: [{ field: 'invite_token', reason: '邀请 token 不能超过 128 字符' }],
        })
      }
      return { customer_id: 9, status: 'pending' }
    },
  })
  page.onLoad({ invite_token: 'inv-token-1' })
  await flush()
  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  page.onToggleInviteConfirm()
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  assert.equal(page.data.inviteToken, 'inv-token-1', '422 后保留邀请信息等待用户处理')
  assert.equal(page.data.inviteError, '邀请信息：邀请 token 不能超过 128 字符')
  assert.equal(page.data.fieldErrors.invite_token, '邀请 token 不能超过 128 字符')
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.inviteConfirmed, false, '422 后应取消邀请确认，避免直接重提重复错误')
  const wxml = readFileSync(path.join(ROOT, 'pages/register/index.wxml'), 'utf8')
  assert.ok(wxml.includes('bindtap="onClearInviteAndContinue"'))
  assert.ok(wxml.includes('清除邀请信息并继续'))

  page.onClearInviteAndContinue()
  assert.equal(page.data.inviteToken, '')
  assert.equal(page.data.inviteError, '')
  await page.onSubmit()
  assert.equal(submitted.length, 2)
  assert.equal('invite_token' in submitted[1], false)
  assert.equal(page.data.state, 'pending')
})

test('B-2：resolve 成功但 attributable=false 时，注册页显示中性提示且不阻断提交', async () => {
  resetWx()
  const submitted = []
  const { page } = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
      attributable: false,
      attribution_blocked_reason: 'inactive_salesperson',
    }),
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      return { customer_id: 9, status: 'pending', attribution_applied: false }
    },
  })
  page.onLoad({ invite_token: 'inv-inactive-1' })
  await flush()
  // 中性提示已设置，且不展示具体停用原因（inactive_salesperson 不出现在文案里）
  assert.match(page.data.attributionNeutralHint, /当前不可归因/)
  assert.ok(!page.data.attributionNeutralHint.includes('inactive_salesperson'))
  // 不阻断提交：可正常带邀请提交
  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  page.onToggleInviteConfirm()
  await page.onSubmit()
  assert.equal(submitted.length, 1, '不可归因邀请仍可带邀请提交')
  assert.equal(submitted[0].invite_token, 'inv-inactive-1')
  // attribution_applied=false 且中性提示非空时，Toast 为「申请已提交，邀请来源当前不可归因」（不得带「已记录」）
  assert.equal(wxState.toast.at(-1).title, '申请已提交，邀请来源当前不可归因')
  assert.ok(!wxState.toast.at(-1).title.includes('已记录'))
  const wxml = readFileSync(path.join(ROOT, 'pages/register/index.wxml'), 'utf8')
  assert.ok(wxml.includes('attributionNeutralHint'), '注册页渲染中性提示槽位')
  // 设计阻塞1：attributionNeutralHint 非空时勾选行不得仍写「由邀请业务员跟进」，须中性文案
  assert.ok(
    wxml.includes('我确认使用该邀请注册（来源业务员可能不会自动跟进）'),
    'attributionNeutralHint 非空时勾选行须用中性文案，不写「由邀请业务员跟进」',
  )
  const agreeTernary = wxml.match(/attributionNeutralHint \? '我确认使用该邀请注册[^']*' : '我确认通过该邀请注册，提交后由邀请业务员跟进'/)
  assert.ok(agreeTernary, '勾选行须按 attributionNeutralHint 三元切换中性/正常文案')
})

test('B-SEC-1 幂等重试：resolve 正常(hint 空)但提交 state_not_eligible(attribution_applied=false) → 按「申请已提交」成功走，不提示归属未生效', async () => {
  resetWx()
  const submitted = []
  const { page } = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
      attributable: true,
      attribution_blocked_reason: null,
    }),
    fetchCustomerProfile: async () => ({ customer_id: 9, status: 'pending' }),
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      // 超时幂等重试第二次：库内既有归属已生效，后续提交走 state_not_eligible → attribution_applied=false
      return { customer_id: 9, status: 'pending', attribution_applied: false }
    },
  })
  page.onLoad({ invite_token: 'inv-idem-1' })
  await flush()
  // resolve 正常 → 中性提示为空（attributable=true 不设 hint）
  assert.equal(page.data.attributionNeutralHint, '', 'attributable=true 时中性提示应为空')
  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  page.onToggleInviteConfirm()
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  // hint 空 + attribution_applied=false = state_not_eligible 幂等重试：按「申请已提交」成功走，不得提示归属未生效
  assert.equal(wxState.toast.at(-1).title, '申请已提交', 'state_not_eligible 幂等重试应按申请成功走')
  assert.ok(!wxState.toast.at(-1).title.includes('归属未生效'), '不得提示归属未生效')
})

test('静态守卫：customer-picker 路由注册、fieldLabel(invite_token) 中文、无原生 button/硬编码色', () => {
  const appJson = JSON.parse(readFileSync(path.join(ROOT, 'app.json'), 'utf8'))
  const salesman = appJson.subPackages.find((item) => item.root === 'packages/salesman')
  assert.ok(salesman.pages.includes('pages/customer-picker/index'))
  const customer = loadTsModule(path.join(ROOT, 'utils/customer.ts'))
  assert.equal(customer.fieldLabel('invite_token'), '邀请信息')
  for (const rel of [
    'packages/salesman/pages/customer-picker/index.wxml',
    'packages/salesman/pages/customer-picker/index.wxss',
  ]) {
    const text = readFileSync(path.join(ROOT, rel), 'utf8')
    assert.ok(!text.includes('<button'))
    assert.ok(!text.includes('暂无'))
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(text))
  }
})

// ---------- 6. D1/D10 返工最小页面用例 ----------

test('D1 订单列表：staff=1 导航栏切标题「名下客户订单」；代客态叠加客户标记；非 staff 不改标题', async (t) => {
  setupTimers(t)
  resetWx()
  // 非代客：标题 = 名下客户订单
  const plain = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
  })
  plain.page.onLoad({ staff: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(plain.page.data.staffEntry, true)
  assert.deepEqual(wxState.navBarTitles.map((o) => o.title), ['名下客户订单'])

  // 代客态：标题 = 代客订单 · 公司名
  resetWx()
  const acting = loadPage(
    'pages/order/list/index.ts',
    { fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }) },
    { profile: { company_name: '甲便利店' } },
  )
  acting.page.onLoad({ staff: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(wxState.navBarTitles.map((o) => o.title), ['代客订单 · 甲便利店'])

  // 非 staff 入口：不设导航标题
  resetWx()
  const customerEntry = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
  })
  customerEntry.page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(customerEntry.page.data.staffEntry, false)
  assert.equal(wxState.navBarTitles.length, 0, '客户入口不覆盖导航栏标题')

  // B-SEC-1：普通客户手动带 ?staff=1 不改变任何标题/兜底目的地（identity_kind 非 salesperson）
  resetWx()
  const forcedStaff = loadPage(
    'pages/order/list/index.ts',
    { fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }) },
    { kind: 'customer' },
  )
  forcedStaff.page.onLoad({ staff: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(forcedStaff.page.data.staffEntry, false, '普通客户带 staff=1 不生效')
  assert.equal(wxState.navBarTitles.length, 0, '普通客户带 staff=1 不覆盖导航栏标题')

  // 页内不再渲染同文案 header
  const wxml = readFileSync(path.join(ROOT, 'pages/order/list/index.wxml'), 'utf8')
  assert.ok(!wxml.includes('list-page-header'), '页内不再有双标题 header')
})

test('D1 订单列表：staff 入口无栈兜底回工作台，与 picker 兜底统一；客户入口回客户首页', async (t) => {
  setupTimers(t)
  resetWx()
  const originalGetCurrentPages = globalThis.getCurrentPages
  globalThis.getCurrentPages = () => [{}] // 无栈
  try {
    const staffPage = loadPage('pages/order/list/index.ts', {
      fetchOrders: async () => {
        throw apiError(403, '没有权限')
      },
    })
    staffPage.page.onLoad({ staff: '1' })
    await flush()
    tickSkeletonExit(t)
    assert.equal(staffPage.page.data.backLabel, '回到工作台')
    staffPage.page.goBack()
    assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index', 'staff 入口无栈兜底回工作台')

    resetWx()
    globalThis.getCurrentPages = () => [{}]
    const customerPage = loadPage('pages/order/list/index.ts', {
      fetchOrders: async () => {
        throw apiError(403, '没有权限')
      },
    })
    customerPage.page.onLoad()
    await flush()
    tickSkeletonExit(t)
    customerPage.page.goBack()
    assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index', '客户入口无栈兜底回客户首页')
  } finally {
    globalThis.getCurrentPages = originalGetCurrentPages
  }
})

test('D1 订单列表：业务员空态 WXML 三元文案 + goEmptyAction reLaunch 工作台 + 业务员无栈 403/404 描述三态', async (t) => {
  // 1) 静态 WXML：空态标题/说明/按钮三元 + 403/404 描述三态
  const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
  const wxml = readFileSync(path.join(ROOT, 'pages/order/list/index.wxml'), 'utf8')
  assert.ok(wxml.includes("staffEntry ? '名下客户还没有订单'"), '空态标题 staffEntry 三元须含业务员口径「名下客户还没有订单」')
  assert.ok(wxml.includes("staffEntry ? '客户下单后，进度会显示在这里'"), '空态说明 staffEntry 三元须含业务员口径「客户下单后…」')
  assert.ok(wxml.includes("staffEntry ? '回到工作台' : '去下单'"), '空态按钮 staffEntry 三元须切「回到工作台」/「去下单」')
  // 403 描述三态：业务员无栈「请回到工作台或切换账号后重试」
  assert.ok(wxml.includes("'该账号没有查看订单的权限，请回到工作台或切换账号后重试'"), '403 描述须含业务员无栈「回到工作台」口径')
  // 404 描述三态：业务员无栈「请回到工作台后重试」
  assert.ok(wxml.includes("'未找到可查看的订单列表（可能已失效或暂不可用），请回到工作台后重试'"), '404 描述须含业务员无栈「回到工作台」口径')
  // 客户无栈原文案仍在
  assert.ok(wxml.includes("'该账号没有查看订单的权限，请回到首页或切换账号后重试'"), '403 客户无栈「回到首页」文案须保留')
  assert.ok(wxml.includes("'未找到可查看的订单列表（可能已失效或暂不可用），请回到首页后重试'"), '404 客户无栈「回到首页」文案须保留')

  // 2) goEmptyAction：staffEntry 走 reLaunch 工作台，否则 goIndex(switchTab)
  setupTimers(t)
  resetWx()
  const staffEmpty = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
  })
  staffEmpty.page.onLoad({ staff: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(staffEmpty.page.data.staffEntry, true, 'staff=1 入口应 staffEntry=true')
  staffEmpty.page.goEmptyAction()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index', 'goEmptyAction 在 staffEntry 时须 reLaunch 工作台')

  resetWx()
  const customerEmpty = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
  })
  customerEmpty.page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(customerEmpty.page.data.staffEntry, false, '客户入口应 staffEntry=false')
  customerEmpty.page.goEmptyAction()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index', 'goEmptyAction 在客户入口须 switchTab 去下单')

  // 3) 业务员无栈 403/404：errorKind 落到 forbidden/notFound 分支
  resetWx()
  const originalGetCurrentPages = globalThis.getCurrentPages
  globalThis.getCurrentPages = () => [{}] // 无栈
  try {
    const fobiddenPage = loadPage('pages/order/list/index.ts', {
      fetchOrders: async () => { throw apiError(403, '没有权限') },
    })
    fobiddenPage.page.onLoad({ staff: '1' })
    await flush()
    tickSkeletonExit(t)
    assert.equal(fobiddenPage.page.data.errorKind, 'forbidden', '403 应落 errorKind=forbidden')
    assert.equal(fobiddenPage.page.data.backLabel, '回到工作台', '业务员无栈 403 backLabel 应=回到工作台')

    resetWx()
    const notFoundPage = loadPage('pages/order/list/index.ts', {
      fetchOrders: async () => { throw apiError(404, '订单列表不存在') },
    })
    notFoundPage.page.onLoad({ staff: '1' })
    await flush()
    tickSkeletonExit(t)
    assert.equal(notFoundPage.page.data.errorKind, 'notFound', '404 应落 errorKind=notFound')
    assert.equal(notFoundPage.page.data.backLabel, '回到工作台', '业务员无栈 404 backLabel 应=回到工作台')
  } finally {
    globalThis.getCurrentPages = originalGetCurrentPages
  }
})

test('P-SAL-P2-6 customer-picker：搜索框内 clearKeyword 清空关键词并复位结果/分页（finished 复位）', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  let pending
  const { page } = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async (query) => {
      queries.push(query)
      if (pending) return pending.promise
      return {
        items: [makeCustomerSummary({ customer_id: 1, company_name: '甲' })],
        page: { page: query.page, page_size: 20, total: 1 },
      }
    },
  })
  page.onLoad({ source: 'visit' })
  await flush()
  tickSkeletonExit(t)

  // 搜索一个词 → 提交关键词
  page.onKeywordInput({ detail: { value: '甲' } })
  page.onSearch()
  await flush()
  assert.equal(page.data.committedKeyword, '甲')
  assert.equal(page.data.keywordActive, true)
  assert.equal(queries.at(-1).keyword, '甲')

  // 模拟已到末页 finished
  page.setData({ finished: true })

  // 挂起下一次请求，捕获 reset 起始瞬间的 finished 状态
  pending = deferred()
  page.clearKeyword()
  await flush()
  assert.equal(page.data.keyword, '')
  assert.equal(page.data.committedKeyword, '')
  assert.equal(page.data.keywordActive, false)
  assert.equal(queries.at(-1).keyword, '')
  assert.equal(queries.at(-1).page, 1, '清空后 reset 起始页')
  assert.equal(page.data.finished, false, 'reset 起始 finished 随之复位（在响应返回前）')
  assert.equal(page.data.loading, true, 'reset 期间处于 loading')

  // 响应落地后 finished 由结果决定（单条结果 → 末页）
  pending.resolve({
    items: [makeCustomerSummary({ customer_id: 1, company_name: '甲' })],
    page: { page: 1, page_size: 20, total: 1 },
  })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loading, false)

  // P-SAL-P2-7：搜索 reset 失败时 finished 仍复位为 false，翻页不被末页态挡住。
  page.setData({ finished: true })
  const failPage = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async () => {
      throw new Error('network down')
    },
  })
  failPage.page.onLoad({ source: 'visit' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(failPage.page.data.finished, false, 'reset 失败 finished 仍复位，不挡翻页')
  assert.ok(failPage.page.data.errorMessage !== '', '失败应显示错误')
})

test('体验补丁：拜访/跟进 loading 期间主按钮 btn-disabled（JS 守卫保留）', async (t) => {
  setupTimers(t)
  resetWx()
  for (const rel of ['packages/salesman/pages/visit/index.wxml', 'packages/salesman/pages/follow-up/index.wxml']) {
    const wxml = readFileSync(path.join(ROOT, rel), 'utf8')
    assert.ok(wxml.includes('submitting || loading ? \'btn-disabled\''), `${rel} loading 期间主按钮禁用态`)
    assert.ok(wxml.includes('客户信息加载中'), `${rel} loading 期间按钮文案`)
  }
  // JS 守卫仍保留：loading 时 onSubmit 直接返回
  const visit = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomerDetail: async () => makeCustomerDetail(),
  })
  visit.page.setData({ loading: true, selectedCustomerId: 1 })
  await visit.page.onSubmit()
  assert.equal(visit.page.data.submitting, false, 'loading 期间 JS 守卫阻止提交')

  const follow = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchCustomerDetail: async () => makeCustomerDetail(),
  })
  follow.page.setData({ loading: true, selectedCustomerId: 1 })
  await follow.page.onSubmit()
  assert.equal(follow.page.data.submitting, false, 'loading 期间 JS 守卫阻止提交')
})

test('体验补丁：订单列表 403/404 描述随 backLabel 切换（无栈引导回首页）', () => {
  const wxml = readFileSync(path.join(ROOT, 'pages/order/list/index.wxml'), 'utf8')
  const forbiddenBlock = wxml.slice(wxml.indexOf("errorKind === 'forbidden'"), wxml.indexOf("errorKind === 'notFound'"))
  assert.ok(forbiddenBlock.includes('该账号没有查看订单的权限，请回到首页或切换账号后重试'), '403 无栈描述引导回首页')
  assert.ok(forbiddenBlock.includes('该账号没有查看订单的权限，可返回或切换账号后重试'), '403 有栈描述')
  const notFoundStart = wxml.indexOf("errorKind === 'notFound'")
  const notFoundBlock = wxml.slice(notFoundStart, notFoundStart + 800)
  assert.ok(notFoundBlock.includes('请回到首页后重试'), '404 无栈描述引导回首页')
  assert.ok(notFoundBlock.includes('请返回后重试'), '404 有栈描述')
})
