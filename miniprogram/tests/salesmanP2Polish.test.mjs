/**
 * 业务员端 P2 五项收口（node --test）：
 * 1) MP-M20 结束代客入口（购物车/结算页/工作台）；
 * 2) customer-picker 可搜索分页选择页 + 拜访/跟进指定客户详情水合与明确报错；
 * 3) 订单列表 403/404 专用态与返回兜底；
 * 4) 注册页登录卡次级出口/中性文案 + invite_token 长度预检与 422 邀请卡；
 * 5) 静态守卫。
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
  clipboard: [],
  stopPullDown: 0,
  storage: new Map(),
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
  wxState.clipboard = []
  wxState.stopPullDown = 0
  wxState.storage = new Map()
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
    if (options && typeof options.fail === 'function') options.fail()
  },
  setClipboardData: (options) => wxState.clipboard.push(options),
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
  return { page, calls, sessionState: session.state, cache: session.cache }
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

function makeProfile(overrides = {}) {
  return {
    customer_id: 9,
    status: 'pending',
    company_name: '甲便利店',
    store_short_name: '甲店',
    group_name: '南山组',
    contact_name: '张三',
    phone: '13800138000',
    level_id: null,
    level_name: null,
    discount_bps: null,
    payment_methods: [],
    reject_reason: null,
    ...overrides,
  }
}

// ---------- 1. MP-M20 结束代客 ----------

test('MP-M20 结束代客：购物车/工作台直接清理并 reLaunch 工作台，结算页需二次确认', () => {
  resetWx()
  const profile = { customer_id: 7, company_name: '甲便利店', contact_name: '张三', phone: '13800138000' }

  const cart = loadPage('packages/salesman/pages/assist/cart/index.ts', {}, { acting: 7, profile })
  cart.page.onEndActing()
  assert.equal(cart.sessionState.acting, null)
  assert.equal(cart.sessionState.profile, null)
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index')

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

// ---------- 2. customer-picker 与拜访/跟进客户选择 ----------

test('customer-picker：搜索/分页/选择回传与 403 专用态', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  const { page } = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async (query) => {
      queries.push(query)
      if (query.page === 2) {
        return {
          items: [makeCustomerSummary({ customer_id: 6, company_name: '乙超市' })],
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
  page.onLoad({ selected_id: '5' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 20)
  assert.equal(page.data.total, 21)
  assert.equal(page.data.selectedId, 5)
  assert.equal(page.data.finished, false)
  assert.deepEqual(queries[0], { keyword: '', page: 1, page_size: 20 })

  page.onReachBottom()
  await flush()
  assert.equal(queries[1].page, 2)
  assert.equal(page.data.items.length, 21)
  assert.equal(page.data.finished, true)

  page.onKeywordInput({ detail: { value: ' 乙 ' } })
  page.onSearch()
  await flush()
  assert.equal(queries.at(-1).keyword, '乙')
  assert.equal(queries.at(-1).page, 1)

  page.onSelect({ currentTarget: { dataset: { id: 6 } } })
  const selected = wxState.storage.get('b2b_customer_picker_selection')
  assert.equal(selected.customer_id, 6)
  assert.equal(selected.company_name, '客户6')
  assert.equal(wxState.navigateBack.length, 1)
  assert.equal(wxState.redirectTo.at(-1).url, '/packages/salesman/pages/home/index')

  resetWx()
  const forbidden = loadPage('packages/salesman/pages/customer-picker/index.ts', {
    fetchCustomers: async () => {
      throw apiError(403, '仅业务员')
    },
  })
  forbidden.page.onLoad({})
  await flush()
  assert.equal(forbidden.page.data.forbidden, true)
})

test('拜访/跟进：指定客户用详情接口水合，找不到明确报错且不退回第一个客户', async (t) => {
  setupTimers(t)
  for (const [rel, extraApi] of [
    [
      'packages/salesman/pages/visit/index.ts',
      { fetchSalesVisits: async () => ({ items: [] }) },
    ],
    [
      'packages/salesman/pages/follow-up/index.ts',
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
    assert.match(missing.page.data.customerError, /不存在|客户范围/)
    assert.equal(listCalls, 0)
  }
})

test('拜访/跟进：customer-picker 选择结果经一次性存储回填并加载历史/地址', async (t) => {
  setupTimers(t)
  resetWx()
  const visit = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomerDetail: async () => makeCustomerDetail({ customer_id: 8, company_name: '丙超市' }),
    fetchSalesVisits: async () => ({ items: [] }),
  })
  visit.page.onLoad({})
  await flush()
  assert.equal(visit.page.data.selectedCustomerId, 0, '未指定客户时不自动退回第一个客户')
  visit.page.goCustomerPicker()
  assert.equal(
    wxState.navigateTo.at(-1).url,
    '/packages/salesman/pages/customer-picker/index?selected_id=0',
  )
  wxState.storage.set('b2b_customer_picker_selection', {
    customer_id: 8,
    company_name: '丙超市',
    contact_name: '王五',
    phone: '13700137000',
  })
  visit.page.onShow()
  await flush()
  assert.equal(visit.page.data.selectedCustomerId, 8)
  assert.equal(visit.page.data.selectedLabel, '丙超市')
  assert.equal(visit.page.data.selectedAddress, '广东省深圳市南山区科技南路 16 号')
  assert.equal(wxState.storage.has('b2b_customer_picker_selection'), false, '选择结果读后即清')

  resetWx()
  const follow = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchSalesFollowUps: async (query) => ({
      items: [{ follow_up_id: 1, customer_id: query.customer_id, salesperson_id: 2, content: '历史跟进', created_at: '2026-12-26T01:00:00Z' }],
    }),
  })
  follow.page.onLoad({})
  await flush()
  assert.equal(follow.page.data.selectedCustomerId, 0)
  wxState.storage.set('b2b_customer_picker_selection', {
    customer_id: 8,
    company_name: '丙超市',
    contact_name: '王五',
    phone: '13700137000',
  })
  follow.page.onShow()
  await flush()
  assert.equal(follow.page.data.selectedCustomerId, 8)
  assert.equal(follow.page.data.history[0].content, '历史跟进')
})

// ---------- 3. 订单列表 403/404 专用态 ----------

test('订单列表：403/404 走专用态与返回兜底，重试可恢复', async (t) => {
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

  page.goBack()
  assert.equal(wxState.navigateBack.length, 1)
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')

  mode = '404'
  page.retry()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.errorKind, 'notFound')
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.requestId, 'req-404')

  mode = 'ok'
  page.retry()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.errorKind, '')
  assert.equal(page.data.items.length, 0)

  const wxml = readFileSync(path.join(ROOT, 'pages/order/list/index.wxml'), 'utf8')
  assert.ok(wxml.includes("errorKind === 'forbidden'"))
  assert.ok(wxml.includes("errorKind === 'notFound'"))
  assert.ok(wxml.includes('bindtap="goBack"'))
  const homeWxml = readFileSync(path.join(ROOT, 'packages/salesman/pages/home/index.wxml'), 'utf8')
  assert.ok(homeWxml.includes('bindtap="goOrders"'), '工作台保留「我的订单」入口')
})

// ---------- 4. P-INV-7 / P-INV-8 注册页 ----------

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

test('P-INV-8 后端 422 invite_token 落到邀请卡并提供清除继续', async () => {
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
