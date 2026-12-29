/**
 * 小程序导航闭环与签收/拒收页状态（fix/mp-nav-states）。
 *
 * 覆盖：
 * 1) 「我的」已审核且非代客展示业务员/配送员工作台入口，代客时隐藏；
 * 2) 业务员/配送员工作台补「返回商城」「退出登录」（清理真实/开发期令牌并回首页）；提成页 E3 回工作台；
 * 3) 签收/拒收页加载态、加载完成前不可提交，403/404 独立无权限/不存在态及返回工作台出口。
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
const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')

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
  navigateBack: (options) => wxState.navigateBack.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  getCurrentPages: () => [{}, {}],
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
}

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

function deferred() {
  let resolve
  let reject
  const promise = new Promise((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeRequestStub() {
  return {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: error && error.request_id ? error.request_id : '',
    }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
    isSessionTerminated: () => false,
    newIdempotencyKey: (prefix) => `${prefix}-key-1`,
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

function makeSession(overrides = {}) {
  const cache = new Map()
  const state = {
    token: 'token-1',
    kind: 'customer',
    acting: null,
    cleared: 0,
    devMockCleared: 0,
    actingCleared: 0,
    ...overrides,
  }
  const stub = {
    getToken: () => state.token,
    setToken: (token) => {
      state.token = token
    },
    hasToken: () => state.token !== '',
    clearToken: () => {
      state.cleared += 1
      state.token = ''
    },
    clearRealToken: () => {
      state.token = ''
    },
    getDevMockToken: () => '',
    setDevMockToken: () => {},
    clearDevMockToken: () => {
      state.devMockCleared += 1
    },
    getIdentityKind: () => state.kind,
    setIdentityKind: (kind) => {
      state.kind = kind
    },
    clearIdentityKind: () => {},
    getActingCustomerId: () => state.acting,
    setActingCustomerId: (id) => {
      state.acting = id
    },
    getActingCustomerProfile: () => null,
    setActingCustomerProfile: () => {},
    readScopedCache: (name) => (cache.has(name) ? cache.get(name) : null),
    writeScopedCache: (name, value) => {
      cache.set(name, value)
    },
    clearActingScope: () => {
      state.actingCleared += 1
      state.acting = null
      cache.clear()
    },
  }
  return { stub, state }
}

function loadPage(relPath, { api = {}, session = makeSession(), extraStubs = {} } = {}) {
  const { api: proxied, calls } = makeApi(api)
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), {
    'utils/api': proxied,
    'utils/request': makeRequestStub(),
    'utils/session': session.stub,
    ...extraStubs,
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return { page, calls, sessionState: session.state }
}

function apiError(status, message) {
  return { status, message, request_id: `req-${status}` }
}

function makeProfile(overrides = {}) {
  return {
    customer_id: 1,
    company_name: '甲便利店',
    store_short_name: '',
    contact_name: '张三',
    phone: '13800138000',
    status: 'approved',
    reject_reason: null,
    level_name: 'VIP 客户',
    credit_limit_cent: null,
    credit_used_cent: null,
    discount_bps: 950,
    payment_methods: ['cod'],
    ...overrides,
  }
}

function makeMe(kind) {
  return {
    user_id: 1,
    identity_id: 2,
    identity_code: kind === 'courier' ? 'PS0001' : 'YW0001',
    identity_kind: kind,
    group_name: '一组',
    permissions: [],
    can_view_cost: false,
  }
}

async function settle(t) {
  await flush()
  tickSkeletonExit(t)
  await flush()
}

// ---------- 1. 个人中心工作台入口 ----------

test('我的：已审核且非代客展示业务员/配送员工作台入口，代客时隐藏', async (t) => {
  setupTimers(t)
  resetWx()
  const approved = loadPage('pages/profile/index.ts', {
    api: { fetchCustomerProfile: async () => makeProfile() },
    session: makeSession({ kind: 'customer', acting: null }),
  })
  approved.page.onShow()
  await settle(t)
  assert.equal(approved.page.data.approved, true)
  assert.equal(approved.page.data.acting, false, '非代客时工作台入口可见')

  approved.page.goSalesman()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/home/index')
  approved.page.goDelivery()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/delivery/pages/home/index')

  resetWx()
  const acting = loadPage('pages/profile/index.ts', {
    api: { fetchCustomerProfile: async () => makeProfile() },
    session: makeSession({ kind: 'customer', acting: 7 }),
  })
  acting.page.onShow()
  await settle(t)
  assert.equal(acting.page.data.acting, true, '代客状态下工作台入口隐藏')

  const profileWxml = read('pages/profile/index.wxml')
  assert.ok(profileWxml.includes('wx:if="{{approved && !acting}}"'), '入口显隐条件为已审核且非代客')
  const indexWxml = read('pages/index/index.wxml')
  assert.ok(indexWxml.includes('配送员工作台'), '首页角色卡统一为配送员工作台')
  assert.ok(!indexWxml.includes('>配送工作台<'), '首页不再保留旧文案配送工作台')
  assert.ok(profileWxml.includes('配送员工作台'), '我的页入口统一为配送员工作台')
  assert.ok(!profileWxml.includes('>配送工作台<'), '我的页不再保留旧文案配送工作台')
})

// ---------- 2. 工作台导航闭环 ----------

function assertLogoutBehavior(relPath, kind, exitHandler, exitUrl) {
  resetWx()
  const confirmed = loadPage(relPath, {
    api: { fetchMe: async () => makeMe(kind) },
    session: makeSession({ kind, acting: 7 }),
  })
  assert.equal(typeof confirmed.page[exitHandler], 'function')
  confirmed.page[exitHandler]()
  assert.equal(wxState.reLaunch.at(-1).url, exitUrl)

  confirmed.page.onLogout()
  assert.equal(wxState.modal.at(-1).title, '退出登录')
  assert.equal(confirmed.sessionState.cleared, 1, '退出应清理真实令牌')
  assert.equal(confirmed.sessionState.devMockCleared, 1, '退出应清理开发期 Mock 令牌')
  assert.equal(confirmed.sessionState.actingCleared, 1, '退出应清理代客范围')
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')

  resetWx()
  wxState.modalConfirm = false
  const cancelled = loadPage(relPath, {
    api: { fetchMe: async () => makeMe(kind) },
    session: makeSession({ kind, acting: 7 }),
  })
  cancelled.page.onLogout()
  assert.equal(cancelled.sessionState.cleared, 0, '取消二次确认不得清理会话')
  assert.equal(wxState.reLaunch.length, 0, '取消二次确认不得跳转')

  const wxml = read(`${relPath.replace(/\.ts$/, '.wxml')}`)
  assert.ok(wxml.includes('返回商城'), `${relPath} 缺少返回商城入口`)
  assert.ok(wxml.includes(`bindtap="${exitHandler}"`), `${relPath} 返回商城未绑定 ${exitHandler}`)
  assert.ok(wxml.includes('退出登录'), `${relPath} 缺少退出登录入口`)
  assert.ok(wxml.includes('bindtap="onLogout"'), `${relPath} 退出登录未绑定 onLogout`)
}

test('业务员工作台：返回商城与退出登录（二次确认、清理双令牌）', () => {
  assertLogoutBehavior('packages/salesman/pages/home/index.ts', 'salesperson', 'goIndex', '/pages/index/index')
})

test('配送员工作台：返回商城与退出登录（二次确认、清理双令牌）', () => {
  assertLogoutBehavior('packages/delivery/pages/home/index.ts', 'courier', 'goBack', '/pages/index/index')
})

test('提成页 E3：回到工作台（reLaunch 业务员工作台），不再回首页', () => {
  resetWx()
  const { page } = loadPage('packages/salesman/pages/commission/index.ts', {
    api: { fetchSalesmanCommission: async () => ({ month: '2026-12', items: [], reversals: [], total_cent: 0, accrual_cent: 0, reversal_cent: 0 }) },
    session: makeSession({ kind: 'salesperson' }),
  })
  page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/salesman/pages/home/index')
  const wxml = read('packages/salesman/pages/commission/index.wxml')
  assert.ok(wxml.includes('bindtap="goWorkbench"'))
  assert.ok(wxml.includes('回到工作台'))
  assert.ok(!wxml.includes('回到首页'))
})

// ---------- 3. 签收/拒收页状态 ----------

function makeCourierDetail(overrides = {}) {
  return {
    task_no: 'SH20261215001',
    order_no: 'XS20261215001',
    status: 'delivering',
    allowed_actions: ['sign'],
    receiver: '张三',
    receivable_cent: 0,
    courier_fee_cent: 800,
    items: [
      {
        order_item_id: 11,
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 4,
        image_path: '',
      },
    ],
    ...overrides,
  }
}

const previewStub = async () => ({
  task_no: 'SH20261215001',
  order_no: 'XS20261215001',
  receivable_cent: 0,
  recovery_candidates: [],
  billable_qty: [{ order_item_id: 11, qty: 4 }],
  courier_fee_cent: 800,
})

test('签收页：加载完成前显示加载态且不可提交；403/404 独立无权限/不存在态可返回工作台', async (t) => {
  setupTimers(t)
  resetWx()
  const pendingDetail = deferred()
  const submitted = []
  const sign = loadPage('packages/delivery/pages/sign/index.ts', {
    api: {
      fetchCourierTask: () => pendingDetail.promise,
      fetchSignPreview: previewStub,
      signTask: async (...args) => {
        submitted.push(args)
        return {}
      },
    },
  })
  sign.page.onLoad({ task_no: 'SH20261215001' })
  assert.equal(sign.page.data.loading, true, '首屏进入加载态')
  assert.equal(sign.page.data.detailLoaded, false)
  await sign.page.onSubmit()
  assert.equal(submitted.length, 0, '加载完成前不得提交签收')

  pendingDetail.resolve(makeCourierDetail())
  await flush()
  assert.equal(sign.page.data.loading, false)
  assert.equal(sign.page.data.detailLoaded, true)
  assert.equal(sign.page.data.items.length, 1)

  resetWx()
  const forbidden = loadPage('packages/delivery/pages/sign/index.ts', {
    api: { fetchCourierTask: async () => { throw apiError(403, '无权访问该任务') } },
  })
  forbidden.page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(forbidden.page.data.noAccessKind, 'forbidden')
  assert.equal(forbidden.page.data.loadError, '', '403 不应落通用 E6')
  assert.equal(forbidden.page.data.detailLoaded, false)
  forbidden.page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/delivery/pages/home/index')

  resetWx()
  const notFound = loadPage('packages/delivery/pages/sign/index.ts', {
    api: { fetchCourierTask: async () => { throw apiError(404, '任务不存在') } },
  })
  notFound.page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(notFound.page.data.noAccessKind, 'not_found')
  assert.equal(notFound.page.data.loadError, '', '404 不应落通用 E6')
  assert.equal(notFound.page.data.errorKind, '')
  notFound.page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/delivery/pages/home/index')

  resetWx()
  const failed = loadPage('packages/delivery/pages/sign/index.ts', {
    api: { fetchCourierTask: async () => { throw apiError(500, '服务暂时不可用') } },
  })
  failed.page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(failed.page.data.noAccessKind, '')
  assert.equal(failed.page.data.loadError, '服务暂时不可用', '其他错误仍走 E6')
  assert.equal(failed.page.data.errorKind, 'failed')

  const wxml = read('packages/delivery/pages/sign/index.wxml')
  assert.ok(wxml.includes('loading-state'), '签收页需加载态')
  assert.ok(wxml.includes("noAccessKind === 'forbidden'"), '签收页需 403 无权限态')
  assert.ok(wxml.includes("noAccessKind === 'not_found'"), '签收页需 404 不存在态')
  assert.ok(wxml.includes('bindtap="goWorkbench"'))
  assert.ok(wxml.includes('返回工作台'))
  assert.ok(wxml.includes('wx:elif="{{detailLoaded}}"'), '表单仅在加载完成后渲染')
  assert.ok(wxml.includes('loading || !detailLoaded'), '加载完成前禁用提交')
  assert.ok(!wxml.includes('skeleton-host'), '表单页不铺骨架')
})

test('拒收页：加载完成前表单不可见不可提交；403/404 独立态可返回工作台', async (t) => {
  setupTimers(t)
  resetWx()
  const pendingDetail = deferred()
  const rejected = []
  const reject = loadPage('packages/delivery/pages/reject/index.ts', {
    api: {
      fetchCourierTask: () => pendingDetail.promise,
      rejectTask: async (...args) => {
        rejected.push(args)
        return { task: { status: 'pending_delivery' }, return_inbound_no: null }
      },
    },
  })
  reject.page.onLoad({ task_no: 'SH20261215001' })
  assert.equal(reject.page.data.loading, true, '首屏进入加载态')
  assert.equal(reject.page.data.detailLoaded, false)
  reject.page.onIssueType({ currentTarget: { dataset: { type: '货物破损' } } })
  reject.page.onReasonInput({ detail: { value: '外箱破损' } })
  await reject.page.onSubmit()
  assert.equal(rejected.length, 0, '加载完成前不得提交拒收登记')

  pendingDetail.resolve(makeCourierDetail({ allowed_actions: ['reject'] }))
  await flush()
  assert.equal(reject.page.data.loading, false)
  assert.equal(reject.page.data.detailLoaded, true)
  assert.equal(reject.page.data.taskStatusText, '配送中')

  resetWx()
  const forbidden = loadPage('packages/delivery/pages/reject/index.ts', {
    api: { fetchCourierTask: async () => { throw apiError(403, '无权访问该任务') } },
  })
  forbidden.page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(forbidden.page.data.noAccessKind, 'forbidden')
  assert.equal(forbidden.page.data.loadError, '', '403 不应落通用 E6')
  forbidden.page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/delivery/pages/home/index')

  resetWx()
  const notFound = loadPage('packages/delivery/pages/reject/index.ts', {
    api: { fetchCourierTask: async () => { throw apiError(404, '任务不存在') } },
  })
  notFound.page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(notFound.page.data.noAccessKind, 'not_found')
  assert.equal(notFound.page.data.loadError, '', '404 不应落通用 E6')
  notFound.page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/delivery/pages/home/index')

  const wxml = read('packages/delivery/pages/reject/index.wxml')
  assert.ok(wxml.includes('loading-state'), '拒收页需加载态')
  assert.ok(wxml.includes("noAccessKind === 'forbidden'"), '拒收页需 403 无权限态')
  assert.ok(wxml.includes("noAccessKind === 'not_found'"), '拒收页需 404 不存在态')
  assert.ok(wxml.includes('bindtap="goWorkbench"'))
  assert.ok(wxml.includes('返回工作台'))
  assert.ok(wxml.includes('wx:elif="{{detailLoaded}}"'), '表单仅在加载完成后渲染')
  assert.ok(wxml.includes('submitting || loading || !detailLoaded'), '加载完成前禁用提交')
  assert.ok(!wxml.includes('skeleton-host'), '表单页不铺骨架')
})
