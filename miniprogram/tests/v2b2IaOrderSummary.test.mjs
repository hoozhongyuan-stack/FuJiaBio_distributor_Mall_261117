/**
 * V2-B-04 IA 收敛（C-22 / D7 选目标 IA）与 V2-B-07 订单卡口径（D5 选 A）断言：
 * - 首页保留搜索/Banner/公告/4 主快捷/角色卡，移除与「我的」重复的活动/消息/我的券/我的售后入口；
 * - 「我的」页功能区收敛为单一列表，承接活动首页/消息中心等入口，路由无死链、Tab 用 switchTab；
 * - 身份显隐沿用现状权限模型（客户/游客/业务员/配送员）；
 * - 订单卡保持「款/件」摘要，不展开 items 明细行（D5 选 A）。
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

// ---------- wx / 页面桩 ----------

const wxState = {
  toast: [],
  navigateTo: [],
  switchTab: [],
  reLaunch: [],
  redirectTo: [],
  clipboard: [],
  storage: new Map(),
}

function resetWx() {
  wxState.toast = []
  wxState.navigateTo = []
  wxState.switchTab = []
  wxState.reLaunch = []
  wxState.redirectTo = []
  wxState.clipboard = []
  wxState.storage = new Map()
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  navigateTo: (options) => wxState.navigateTo.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  redirectTo: (options) => wxState.redirectTo.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {},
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

const requestStub = {
  describeError: (error) => ({
    message: error && error.message ? error.message : String(error),
    request_id: error && error.request_id ? error.request_id : '',
  }),
  isApiError: (error) => Boolean(error && typeof error.status === 'number'),
  isSessionTerminated: () => false,
  newIdempotencyKey: () => 'key-1',
}

function makeSession(overrides = {}) {
  const state = { token: 'token-1', kind: 'customer', acting: null, ...overrides }
  const cache = new Map()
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
    clearDevMockToken: () => {},
    getDevMockToken: () => '',
    setDevMockToken: () => {},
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
    getActingCustomerProfile: () => null,
    setActingCustomerProfile: () => {},
    readScopedCache: (name) => (cache.has(name) ? cache.get(name) : null),
    writeScopedCache: (name, value) => {
      cache.set(name, value)
    },
    clearActingScope: () => {
      state.acting = null
      cache.clear()
    },
  }
  return { stub, state }
}

function loadPage(relPath, apiOverrides = {}, sessionOverrides = {}) {
  const session = makeSession(sessionOverrides)
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), {
    'utils/api': apiOverrides,
    'utils/request': requestStub,
    'utils/session': session.stub,
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return { page, sessionState: session.state }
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

function makeOrderSummary(overrides = {}) {
  return {
    order_no: 'SO-20261221-0001',
    status: 'pending',
    customer_status: 'completed',
    channel: 'self',
    warehouse_name: '中心仓',
    company_name: '甲便利店',
    goods_amount_cent: 6000,
    discount_cent: 0,
    payable_cent: 6000,
    paid_cent: 6000,
    refunded_cent: 0,
    cod_overdue: false,
    payment_method: 'online',
    placed_at: '2026-12-21T02:00:00Z',
    item_kind_count: 2,
    total_qty: 3,
    ...overrides,
  }
}

function appRoutes() {
  const appJson = JSON.parse(read('app.json'))
  const routes = new Set(appJson.pages)
  for (const pkg of appJson.subPackages || []) {
    for (const page of pkg.pages) routes.add(`${pkg.root}/${page}`)
  }
  const tabRoutes = new Set(appJson.tabBar.list.map((item) => item.pagePath))
  return { routes, tabRoutes }
}

function routePath(url) {
  const withoutQuery = url.split('?')[0]
  return withoutQuery.replace(/^\//, '')
}

// ---------- V2-B-04 静态结构 ----------

test('V2-B-04 静态：首页保留 4 主快捷 + 角色卡，移除与「我的」重复入口', () => {
  const indexWxml = read('pages/index/index.wxml')
  const indexTs = read('pages/index/index.ts')

  // 搜索 / Banner / 公告 / 4 个主快捷均保留
  assert.ok(indexWxml.includes('搜索商品名称或规格'))
  assert.ok(indexWxml.includes('onBannerTap'))
  assert.ok(indexWxml.includes('onNoticeTap'))
  const shortcutsBlock = indexWxml.slice(
    indexWxml.indexOf('<!-- 4 个主快捷入口'),
    indexWxml.indexOf('<!-- 角色工作台入口卡'),
  )
  for (const label of ['快速订货', '领券中心', '常购清单', '我的订单']) {
    assert.ok(shortcutsBlock.includes(label), `首页主快捷缺少「${label}」`)
  }
  assert.equal((shortcutsBlock.match(/class="entry"/g) || []).length, 4, '首页只保留 4 个主快捷')

  // 与「我的」重复的二级入口移除，处理器同步清理
  for (const label of ['活动首页', '消息中心', '我的券', '我的售后']) {
    assert.ok(!indexWxml.includes(label), `首页不应再出现「${label}」入口`)
  }
  for (const handler of ['goMarketing', 'goNotifications', 'goCoupons', 'goAfterSales']) {
    assert.ok(!indexWxml.includes(`bindtap="${handler}"`), `首页不应再绑定 ${handler}`)
    assert.ok(!indexTs.includes(`  ${handler}()`), `首页不应保留已迁移的 ${handler}`)
  }

  // 角色工作台入口卡：条件与入口文案保留，仅角色可见
  const roleBlock = indexWxml.slice(indexWxml.indexOf('<!-- 角色工作台入口卡'))
  assert.ok(roleBlock.includes('wx:if="{{isSalesman || canAssist || isCourier}}"'))
  assert.ok(roleBlock.includes('wx:if="{{isSalesman}}"'))
  assert.ok(roleBlock.includes('wx:elif="{{canAssist}}"'))
  assert.ok(roleBlock.includes('wx:if="{{isCourier}}"'))
  for (const label of ['业务员工作台', '代客下单', '配送员工作台']) {
    assert.ok(roleBlock.includes(label), `角色卡缺少「${label}」`)
  }
  assert.equal((roleBlock.match(/class="secondary-entry"/g) || []).length, 3)

  // 首屏骨架与 4 主快捷格位同构
  const skeletonBlock = indexWxml.slice(indexWxml.indexOf('首屏骨架'), indexWxml.indexOf('wx:elif="{{!loggedIn}}"'))
  assert.ok(skeletonBlock.includes('wx:for="{{[1, 2, 3, 4]}}"'))
  assert.ok(indexWxml.includes('skeleton-host--loading'))
  assert.ok(indexWxml.includes('skeleton-host--exiting'))
})

test('V2-B-04 静态：「我的」页功能区收敛为单一列表并承接迁移入口', () => {
  const profileWxml = read('pages/profile/index.wxml')

  // 订单 4 格不动
  for (const label of ['待付款', '待发货', '配送中', '已完成']) {
    assert.ok(profileWxml.includes(label), `我的订单卡缺少「${label}」`)
  }
  assert.equal((profileWxml.match(/class="order-shortcut"/g) || []).length, 4)

  // 单一功能区卡片：8 个入口行，采购类入口保持 approved 门控
  const entries = [
    ['优惠券/领券中心', 'goCoupons'],
    ['收货地址', 'goAddressList'],
    ['我的发票', 'goInvoice'],
    ['我的售后', 'goAfterSales'],
    ['活动首页', 'goMarketing'],
    ['消息中心', 'goNotifications'],
    ['联系客服', 'onServiceTap'],
    ['注册协议与隐私协议', 'openAgreement'],
  ]
  for (const [label, handler] of entries) {
    assert.ok(profileWxml.includes(label), `我的页缺少「${label}」入口`)
    assert.ok(profileWxml.includes(`bindtap="${handler}"`), `我的页缺少 ${handler} 绑定`)
  }
  const moreBlock = profileWxml.slice(
    profileWxml.indexOf('<view class="card-title">更多功能</view>'),
    profileWxml.indexOf('<view class="logout"'),
  )
  assert.equal((moreBlock.match(/class="row-line entry-row"/g) || []).length, entries.length)
  assert.equal((profileWxml.match(/<view class="card-title">更多功能<\/view>/g) || []).length, 1)

  // 工作台身份引导卡：我的订单卡之后、更多功能之前；已审核且非代客展示，提交客服引导
  const workbenchStart = profileWxml.indexOf('wx:if="{{approved && !acting}}"')
  assert.ok(workbenchStart > profileWxml.indexOf('我的订单卡'), '工作台引导卡应在我的订单卡之后')
  assert.ok(workbenchStart < profileWxml.indexOf('更多功能'), '工作台引导卡应在更多功能卡之前')
  const workbenchBlock = profileWxml.slice(
    profileWxml.lastIndexOf('<view class="card"', workbenchStart),
    profileWxml.indexOf('</view>\n\n    <!-- 功能区', workbenchStart),
  )
  assert.ok(workbenchBlock.includes('申请 / 切换工作台身份'), '工作台引导卡文案缺失')
  assert.ok(workbenchBlock.includes('bindtap="onWorkbenchEntryTap"'), '工作台引导卡需走身份申请引导')
  assert.ok(!workbenchBlock.includes('bindtap="goSalesman"'), '引导卡不再直接跳业务员工作台')
  assert.ok(!workbenchBlock.includes('bindtap="goDelivery"'), '引导卡不再直接跳配送员工作台')
  // 403 兜底仍保留对应工作台入口
  assert.ok(profileWxml.includes("forbiddenKind === 'salesperson'"))
  assert.ok(profileWxml.includes('bindtap="goSalesman"'))
  assert.ok(profileWxml.includes("forbiddenKind === 'courier'"))
  assert.ok(profileWxml.includes('bindtap="goDelivery"'))

  // D7 唯一归属：分类入口只保留 TabBar / 首页「快速订货」，我的页不再保留第三入口
  assert.ok(!profileWxml.includes('去分类选购'), '我的页不应保留「去分类选购」行')
  assert.ok(!profileWxml.includes('bindtap="goCategory"'), '我的页不应再绑定 goCategory')

  const approvedBlock = profileWxml.slice(
    profileWxml.indexOf('<block wx:if="{{approved}}">'),
    profileWxml.indexOf('</block>', profileWxml.indexOf('<block wx:if="{{approved}}">')),
  )
  for (const label of ['优惠券/领券中心', '收货地址', '我的发票', '我的售后']) {
    assert.ok(approvedBlock.includes(label), `采购类入口「${label}」应在 approved 门控内`)
  }
  for (const label of ['活动首页', '消息中心', '联系客服', '注册协议与隐私协议']) {
    assert.ok(!approvedBlock.includes(label), `「${label}」不应被 approved 门控隐藏`)
  }
  assert.ok(profileWxml.includes('sk-avatar'))
  assert.ok(profileWxml.includes('skeleton-host--loading'))
  assert.ok(profileWxml.includes('skeleton-host--exiting'))
})

// ---------- V2-B-04 跳转与权限模型 ----------

test('V2-B-04 路由：首页与我的入口无死链，Tab 页用 switchTab', () => {
  resetWx()
  const { routes, tabRoutes } = appRoutes()
  const indexPage = loadPage('pages/index/index.ts').page

  // 首页 4 主快捷 + 角色工作台
  indexPage.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
  indexPage.goCouponCenter()
  indexPage.goOrders()
  indexPage.goFrequent()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/frequent/index')
  indexPage.goSalesman()
  indexPage.goDelivery()
  for (const call of wxState.navigateTo) {
    assert.ok(routes.has(routePath(call.url)), `首页路由未注册：${call.url}`)
  }
  for (const call of wxState.switchTab) {
    assert.ok(tabRoutes.has(routePath(call.url)), `首页 switchTab 目标不是 Tab 页：${call.url}`)
  }
  assert.equal(indexPage.goMarketing, undefined)
  assert.equal(indexPage.goNotifications, undefined)
  assert.equal(indexPage.goCoupons, undefined)
  assert.equal(indexPage.goAfterSales, undefined)

  // 我的页功能区：普通页 navigateTo；分类入口已按 D7 收敛（处理器同步删除）
  resetWx()
  const profilePage = loadPage('pages/profile/index.ts').page
  profilePage.goOrders()
  profilePage.goCoupons()
  profilePage.goAddressList()
  profilePage.goInvoice()
  profilePage.goAfterSales()
  profilePage.goMarketing()
  profilePage.goNotifications()
  for (const call of wxState.navigateTo) {
    assert.ok(routes.has(routePath(call.url)), `我的页路由未注册：${call.url}`)
  }
  assert.deepEqual(wxState.navigateTo.map((item) => routePath(item.url)), [
    'pages/order/list/index',
    'pages/coupon/list/index',
    'pages/address/list/index',
    'pages/invoice/list/index',
    'packages/aftersale/pages/home/index',
    'pages/marketing/home/index',
    'pages/notifications/index',
  ])
  assert.equal(profilePage.goCategory, undefined, '我的页已删除 goCategory 处理器')
  assert.equal(wxState.switchTab.length, 0, '我的页功能区不再有分类 Tab 跳转')

  // goLogin 的 Tab 语义：回首页使用 switchTab
  profilePage.goLogin()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
  assert.ok(tabRoutes.has(routePath(wxState.switchTab.at(-1).url)))
})

test('V2-B-04 身份模型：角色卡按身份显隐，游客 E4 不回归', async (t) => {
  setupTimers(t)
  const cases = [
    { kind: 'customer', flags: { isSalesman: false, canAssist: false, isCourier: false } },
    { kind: 'salesperson', flags: { isSalesman: true, canAssist: true, isCourier: false } },
    { kind: 'staff', flags: { isSalesman: false, canAssist: true, isCourier: false } },
    { kind: 'courier', flags: { isSalesman: false, canAssist: false, isCourier: true } },
  ]
  for (const item of cases) {
    resetWx()
    const { page } = loadPage(
      'pages/index/index.ts',
      {
        fetchMe: async () => ({
          user_id: 1,
          identity_id: 1,
          identity_code: `${item.kind}-code`,
          identity_kind: item.kind,
          group_name: '一组',
          permissions: [],
          can_view_cost: false,
        }),
      },
      { token: 'token-1', kind: item.kind },
    )
    await page.refresh()
    tickSkeletonExit(t)
    assert.equal(page.data.loggedIn, true)
    assert.deepEqual(
      {
        isSalesman: page.data.isSalesman,
        canAssist: page.data.canAssist,
        isCourier: page.data.isCourier,
      },
      item.flags,
      `${item.kind} 角色显隐模型应与现状一致`,
    )
  }

  resetWx()
  const guest = loadPage('pages/index/index.ts', {}, { token: '' }).page
  await guest.refresh()
  assert.equal(guest.data.loggedIn, false)
  const indexWxml = read('pages/index/index.wxml')
  assert.ok(indexWxml.includes('wx:elif="{{!loggedIn}}"'))
  assert.ok(indexWxml.includes('bindtap="onLoginGuide"'))
  assert.ok(indexWxml.includes('立即登录'))
})

// ---------- V2-B-07 订单卡口径（D5 选 A） ----------

test('V2-B-07 静态：订单卡保持款/件摘要，不展开 items 明细行', () => {
  const wxml = read('pages/order/list/index.wxml')
  const tsSource = read('pages/order/list/index.ts')

  assert.ok(wxml.includes('class="muted order-summary" wx:if="{{item.summary_text}}"'))
  assert.ok(wxml.includes('{{item.summary_text}}'))
  for (const field of ['product_name', 'spec_text', 'unit_name', 'line_amount_cent', 'item.order_item_id']) {
    assert.ok(!wxml.includes(field), `D5 选 A：订单列表不应渲染明细字段 ${field}`)
  }
  assert.ok(!wxml.includes('展开'), 'D5 选 A：不提供明细折叠/展开')
  assert.ok(!wxml.includes('order-items'), 'D5 选 A：不新增商品明细区块')
  assert.ok(tsSource.includes('保持「N 款 · M 件」摘要'))
  const toRowSource = tsSource.slice(tsSource.indexOf('function toRow'), tsSource.indexOf('function emptyStates'))
  assert.ok(toRowSource.includes('summary.item_kind_count'))
  assert.ok(toRowSource.includes('summary.total_qty'))
  assert.ok(!toRowSource.includes('summary.items'), 'toRow 不应读取 items 明细')
})

test('V2-B-07 行为：有 items 时仍输出款/件摘要，缺字段时回退为空摘要', async (t) => {
  setupTimers(t)
  resetWx()
  const orders = [
    makeOrderSummary({
      order_no: 'SO-MULTI',
      item_kind_count: 2,
      total_qty: 3,
      items: [
        { order_item_id: 1, product_name: '青屿小麦啤酒', spec_text: '330ml', unit_name: '箱', qty: 2, unit_price_cent: 2500, line_amount_cent: 5000 },
        { order_item_id: 2, product_name: '天然山泉水', spec_text: '550ml', unit_name: '瓶', qty: 1, unit_price_cent: 1000, line_amount_cent: 1000 },
      ],
    }),
    makeOrderSummary({ order_no: 'SO-SINGLE', item_kind_count: 1, total_qty: 2 }),
    makeOrderSummary({ order_no: 'SO-EMPTY', item_kind_count: undefined, total_qty: 0, items: [] }),
  ]
  const { page } = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({
      items: orders,
      page: { page: 1, page_size: 10, total: orders.length },
    }),
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)

  assert.equal(page.data.items.length, 3)
  assert.equal(page.data.items[0].summary_text, '2 款 · 3 件')
  assert.equal(page.data.items[1].summary_text, '1 款 · 2 件')
  assert.equal(page.data.items[2].summary_text, '')
  for (const row of page.data.items) {
    assert.ok(!('items' in row), '订单卡视图模型不应携带 items 明细')
  }
  assert.ok(!JSON.stringify(page.data.items).includes('青屿小麦啤酒'), '订单卡不包含商品名明细')
})
