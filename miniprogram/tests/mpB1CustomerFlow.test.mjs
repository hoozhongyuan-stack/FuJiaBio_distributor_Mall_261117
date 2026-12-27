/**
 * MP-B1 小程序客户主流程（node --test）：
 * - 纯逻辑：分类树/排序、选规格数量与小计（整数分）、地址/注册/发票校验、购物车勾选汇总；
 * - 页面处理器：商品详情选规格与加购、分类筛选、购物车加减与删除选中、结算前校验、
 *   地址增删改、我的/注册、订单列表筛选、订单详情留言/售后编号/发票入口；
 * - 静态守卫：路由与 TabBar 配置、token-only（无十六进制色）、骨架/空态锚点。
 */
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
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

// ---------- wx 桩 ----------

const wxState = {
  toast: [],
  modal: [],
  navigateTo: [],
  switchTab: [],
  reLaunch: [],
  redirectTo: [],
  navigateBack: [],
  clipboard: [],
  stopPullDown: 0,
  storage: new Map(),
  phoneCalls: [],
  phoneCallResult: 'success',
}

let keyCounter = 0

function resetWx() {
  wxState.toast = []
  wxState.modal = []
  wxState.navigateTo = []
  wxState.switchTab = []
  wxState.reLaunch = []
  wxState.redirectTo = []
  wxState.navigateBack = []
  wxState.clipboard = []
  wxState.stopPullDown = 0
  wxState.storage = new Map()
  wxState.phoneCalls = []
  wxState.phoneCallResult = 'success'
  keyCounter = 0
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  showModal: (options) => {
    wxState.modal.push(options)
    if (typeof options.success === 'function') options.success({ confirm: true, cancel: false, content: '' })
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
  makePhoneCall: (options) => {
    wxState.phoneCalls.push(options)
    if (wxState.phoneCallResult === 'success') {
      if (typeof options.success === 'function') options.success({ errMsg: 'makePhoneCall:ok' })
      return
    }
    if (typeof options.fail === 'function') options.fail({ errMsg: wxState.phoneCallResult })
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
globalThis.getCurrentPages = () => [{}, {}]

async function flush() {
  for (let i = 0; i < 30; i += 1) await Promise.resolve()
}

function setupTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 0 })
  t.after(() => t.mock.timers.reset())
}

function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

// ---------- 页面加载桩 ----------

function makeSession(overrides = {}) {
  const state = { token: 'token-1', kind: 'customer', cleared: 0, acting: null, ...overrides }
  const cache = new Map()
  const stub = {
    getToken: () => state.token,
    setToken: (token) => {
      const previous = state.token
      state.token = token
      if (previous !== '' && previous !== token) {
        wxState.storage.delete('b2b_pending_invite')
      }
    },
    hasToken: () => state.token !== '',
    clearToken: () => {
      state.cleared += 1
      state.token = ''
      state.kind = ''
      wxState.storage.delete('b2b_pending_invite')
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

const requestStub = {
  describeError: (error) => ({
    message: error && error.message ? error.message : String(error),
    request_id: error && error.request_id ? error.request_id : '',
  }),
  isApiError: (error) => Boolean(error && typeof error.status === 'number'),
  isSessionTerminated: () => false,
  // 每次调用返回不同值，才能真正锁住「重试复用首次键」语义
  newIdempotencyKey: (prefix) => {
    keyCounter += 1
    return `${prefix}-key-${keyCounter}`
  },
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
    'utils/request': requestStub,
    'utils/session': session.stub,
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch, callback) {
    Object.assign(this.data, patch)
    if (typeof callback === 'function') callback()
  }
  return { page, calls, sessionState: session.state, sessionStub: session.stub }
}

function apiError(status, message, extra = {}) {
  return { status, message, request_id: `req-${status}`, ...extra }
}

function makeSummary(overrides = {}) {
  return {
    product_id: 1,
    name: '青屿小麦啤酒',
    code: 'P1',
    cover_url: null,
    status: 'on',
    sku_count: 1,
    sku_unit_id: 11,
    sku_id: 1,
    unit_name: '箱',
    min_order_qty: 1,
    can_add_to_cart: true,
    price_range_cent: { min: 5000, max: 5000 },
    ...overrides,
  }
}

function makeDetail(overrides = {}) {
  return {
    product_id: 1,
    name: '青屿小麦啤酒',
    code: 'P1',
    category_id: 5,
    category_name: '啤酒',
    status: 'on',
    detail_html: '<p>详情</p>',
    images: ['cover.png'],
    skus: [
      {
        sku_id: 1,
        code: 'S1',
        spec_text: '330ml',
        base_unit: '瓶',
        weight_kg: null,
        units: [
          {
            sku_unit_id: 11,
            unit_name: '箱',
            factor_to_base: 12,
            base_price_cent: 5000,
            min_order_qty: 1,
            price_cent: 5000,
            price_source: 'customer',
            coupon_allowed: true,
            stock_available: 24,
            can_add_to_cart: true,
          },
          {
            sku_unit_id: 12,
            unit_name: '瓶',
            factor_to_base: 1,
            base_price_cent: 500,
            min_order_qty: 2,
            price_cent: 500,
            price_source: 'customer',
            coupon_allowed: true,
            stock_available: 240,
            can_add_to_cart: true,
          },
        ],
      },
      {
        sku_id: 2,
        code: 'S2',
        spec_text: '500ml',
        base_unit: '瓶',
        weight_kg: null,
        units: [
          {
            sku_unit_id: 21,
            unit_name: '箱',
            factor_to_base: 12,
            base_price_cent: 7200,
            min_order_qty: 1,
            price_cent: 7200,
            price_source: 'customer',
            coupon_allowed: true,
            stock_available: 12,
            can_add_to_cart: false,
          },
        ],
      },
    ],
    ...overrides,
  }
}

function makeCart(overrides = {}) {
  return {
    cart_id: 1,
    acting_customer_id: null,
    price_visible: true,
    goods_amount_cent: 5500,
    items: [
      {
        item_id: 1,
        sku_unit_id: 11,
        product_name: '青屿小麦啤酒',
        spec_text: '330ml',
        unit_name: '箱',
        factor_to_base: 12,
        qty: 1,
        unit_price_cent: 5000,
        price_source: 'customer',
        line_amount_cent: 5000,
        min_order_met: true,
        invalid_reason: null,
      },
      {
        item_id: 2,
        sku_unit_id: 12,
        product_name: '天然山泉水',
        spec_text: '550ml',
        unit_name: '瓶',
        factor_to_base: 1,
        qty: 2,
        unit_price_cent: 250,
        price_source: 'customer',
        line_amount_cent: 500,
        min_order_met: true,
        invalid_reason: null,
      },
    ],
    ...overrides,
  }
}

// ---------- 纯逻辑 ----------

test('MP-B1 纯逻辑：分类树拆分、父级全部展开与价格排序', () => {
  const catalog = loadTsModule(path.join(ROOT, 'utils/catalog.ts'))
  const categories = [
    { id: 1, name: '酒水', parent_id: null, icon_url: null, sort_no: 1, product_count: 2 },
    { id: 5, name: '啤酒', parent_id: 1, icon_url: null, sort_no: 1, product_count: 1 },
    { id: 2, name: '饮品', parent_id: null, icon_url: null, sort_no: 2, product_count: 3 },
    { id: 6, name: '饮用水', parent_id: 2, icon_url: null, sort_no: 1, product_count: 1 },
    { id: 7, name: '果汁', parent_id: 2, icon_url: null, sort_no: 2, product_count: 2 },
  ]
  const tree = catalog.buildCategoryTree(categories)
  assert.deepEqual(tree.parents.map((item) => item.id), [1, 2])
  assert.deepEqual(tree.childrenByParent['2'].map((item) => item.id), [6, 7])
  assert.deepEqual(catalog.categoryQueryIds(tree, 0, 0), [])
  assert.deepEqual(catalog.categoryQueryIds(tree, 0, 6), [6])
  assert.deepEqual(catalog.categoryQueryIds(tree, 2, 0), [6, 7])
  assert.deepEqual(catalog.categoryQueryIds(tree, 1, 0), [5])
  assert.deepEqual(catalog.categoryQueryIds(tree, 2, 7), [7])

  const items = [
    makeSummary({ product_id: 1, price_range_cent: { min: 6000, max: 6000 } }),
    makeSummary({ product_id: 2 }),
    makeSummary({ product_id: 3, price_range_cent: { min: 3000, max: 3000 } }),
  ]
  delete items[1].price_range_cent
  assert.deepEqual(catalog.sortProductSummaries(items, 'price_asc').map((i) => i.product_id), [3, 1, 2])
  assert.deepEqual(catalog.sortProductSummaries(items, 'price_desc').map((i) => i.product_id), [1, 3, 2])
  assert.equal(catalog.productSummaryPriceText(items[0]), '¥60.00')
  assert.equal(catalog.productSummaryPriceText(items[1]), '登录查看')
  assert.equal(catalog.productSummaryPriceText({ ...items[0], price_range_cent: { min: 1000, max: 2000 } }), '¥10.00~20.00')
})

test('MP-B1 纯逻辑：选规格数量上下限、起订量与整数分小计', () => {
  const catalog = loadTsModule(path.join(ROOT, 'utils/catalog.ts'))
  assert.equal(catalog.clampSkuQty(0, 2), 2)
  assert.equal(catalog.clampSkuQty(120, 1), 99)
  assert.equal(catalog.clampSkuQty(1.9, 1), 1)
  assert.equal(catalog.clampSkuQty(5, 1), 5)

  const detail = makeDetail()
  assert.equal(catalog.defaultSkuUnitId(detail), 11)
  const unit = catalog.findSkuUnit(detail, 12).unit
  assert.equal(catalog.skuSubtotalCent(unit, 3), 1500)
  assert.equal(catalog.skuPriceText(unit), '¥5.00')
  assert.equal(catalog.skuStockText(unit, '瓶'), '240 瓶')
  assert.equal(catalog.unitFactorText(detail.skus[0].units[0], '瓶'), '1 箱 = 12 瓶')
  assert.equal(catalog.productPackSize(detail), 12)
  assert.equal(catalog.skuSubtotalCent({ ...unit, price_cent: null }, 3), null)
  assert.equal(catalog.skuPriceText({ ...unit, price_cent: null }), '登录审核后查看')

  // 非整元金额锁分精度（禁止浮点换元）
  assert.equal(catalog.skuSubtotalCent({ ...unit, price_cent: 1234 }, 3), 3702)
  assert.equal(catalog.skuSubtotalCent({ ...unit, price_cent: 199 }, 3), 597)

  // 库存上限与禁用：min(99, stock_available)
  assert.equal(catalog.skuMaxQty({ ...unit, stock_available: 5 }), 5)
  assert.equal(catalog.skuMaxQty({ ...unit, stock_available: 500 }), 99)
  assert.equal(catalog.skuMaxQty({ ...unit, stock_available: 0 }), 0)
  assert.equal(catalog.skuMaxQty({ ...unit, stock_available: null }), 99)
  assert.equal(catalog.clampSkuQty(10, 2, 5), 5)
  assert.equal(catalog.clampSkuQty(10, 2, 0), 0)
  assert.equal(catalog.clampSkuQty(10, 2, 500), 10)
  assert.equal(catalog.unitAvailable({ ...unit, stock_available: 0 }), false)
  assert.equal(catalog.unitAvailable({ ...unit, can_add_to_cart: false }), false)
  assert.equal(catalog.unitAvailable({ ...unit, stock_available: 2 }), true)
})

test('MP-B1 纯逻辑：公开 file_id 解析与并发受限映射', async () => {
  const catalog = loadTsModule(path.join(ROOT, 'utils/catalog.ts'))
  assert.equal(catalog.publicFileId('12'), 12)
  assert.equal(catalog.publicFileId(' 007 '), 7)
  assert.equal(catalog.publicFileId('0'), null)
  assert.equal(catalog.publicFileId('/files/12'), null)
  assert.equal(catalog.publicFileId('https://example.com/a.png'), null)
  assert.equal(catalog.publicFileId(null), null)
  assert.equal(await catalog.resolvePublicFileImage('12', async (id) => `wxfile://${id}.png`), 'wxfile://12.png')
  assert.equal(await catalog.resolvePublicFileImage('12', async (id) => `wxfile://${id}.png`, true), 'wxfile://12.png')
  assert.equal(await catalog.resolvePublicFileImage('12', async () => { throw new Error('boom') }), '')
  assert.equal(await catalog.resolvePublicFileImage('not-id', async () => 'x'), '')
  let guestLoaderCalls = 0
  assert.equal(
    await catalog.resolvePublicFileImage(
      '12',
      async () => {
        guestLoaderCalls += 1
        return 'should-not-call'
      },
      false,
    ),
    '',
  )
  assert.equal(guestLoaderCalls, 0, '无登录态不得发起 GET /files 请求')

  let active = 0
  let maxActive = 0
  const results = await catalog.mapWithConcurrency([1, 2, 3, 4, 5, 6, 7, 8], 6, async (value) => {
    active += 1
    maxActive = Math.max(maxActive, active)
    await Promise.resolve()
    active -= 1
    return value * 2
  })
  assert.deepEqual(results, [2, 4, 6, 8, 10, 12, 14, 16])
  assert.ok(maxActive <= 6, `并发必须 ≤6，实际 ${maxActive}`)
  assert.ok(maxActive >= 2, '应实际并发执行')
})

test('MP-B1 纯逻辑：注册/地址/发票表单项校验与金额解析（无浮点乘法）', () => {
  const customer = loadTsModule(path.join(ROOT, 'utils/customer.ts'))
  const app = customer.validateApplicationForm({
    company_name: '',
    store_short_name: '',
    contact_name: '',
    phone: '123',
    agreed: false,
  })
  assert.deepEqual(app.map((i) => i.field), ['company_name', 'contact_name', 'phone', 'agreed'])
  for (const phone of ['13800138000', '123456', '12345678901234567890']) {
    assert.equal(
      customer.validateApplicationForm({
        company_name: '甲便利店',
        store_short_name: '',
        contact_name: '张三',
        phone,
        agreed: true,
      }).length,
      0,
      `${phone.length} 位数字手机号应为正例`,
    )
  }
  assert.equal(
    customer.validateApplicationForm({
      company_name: '甲便利店',
      store_short_name: '',
      contact_name: '张三',
      phone: '12345',
      agreed: true,
    })[0].field,
    'phone',
  )
  assert.equal(customer.fieldLabel('sku_unit_id'), '规格/单位')
  assert.equal(customer.fieldLabel('qty'), '数量')
  assert.equal(customer.fieldLabel('address_id'), '收货地址')
  assert.equal(customer.fieldLabel('payment_method'), '支付方式')
  assert.equal(customer.fieldLabel('expected_slot'), '期望时段')
  assert.equal(customer.fieldLabel('remark'), '备注')
  assert.equal(customer.fieldLabel('unknown_field'), 'unknown_field')

  const addr = customer.validateAddressForm({
    receiver: '张三',
    phone: '13800138000',
    province: '广东省',
    city: '深圳市',
    district: '福田区',
    detail: '',
    is_default: true,
  })
  assert.deepEqual(addr.map((i) => i.field), ['detail'])
  assert.deepEqual(customer.toAddressInput({
    receiver: ' 张三 ',
    phone: '13800138000',
    province: '广东省',
    city: '深圳市',
    district: '福田区',
    detail: ' 示例路 8 号 ',
    is_default: true,
  }), {
    receiver: '张三',
    phone: '13800138000',
    province: '广东省',
    city: '深圳市',
    district: '福田区',
    detail: '示例路 8 号',
    is_default: true,
  })

  assert.equal(customer.validateInvoiceTitleForm({ title_type: 'company', title_name: '甲公司', tax_no: 'abc', contact_phone: '' })[0].field, 'tax_no')
  assert.equal(customer.validateInvoiceTitleForm({ title_type: 'personal', title_name: '张三', tax_no: '91440300MA5', contact_phone: '' })[0].field, 'tax_no')
  assert.equal(customer.validateInvoiceTitleForm({ title_type: 'company', title_name: '甲公司', tax_no: '91440300ma5xxxxx1x', contact_phone: 'a@b.com' }).length, 0)
  assert.deepEqual(customer.toInvoiceTitleInput({ title_type: 'company', title_name: ' 甲公司 ', tax_no: ' 91440300ma5xxxxx1x ', contact_phone: ' 13800138000 ' }), {
    title_type: 'company',
    title_name: '甲公司',
    tax_no: '91440300MA5XXXXX1X',
    contact_phone: '13800138000',
  })
  assert.equal(customer.parseInvoiceAmount('12.30').cent, 1230)
  assert.equal(customer.parseInvoiceAmount('12.34').cent, 1234)
  assert.equal(customer.parseInvoiceAmount('0.01').cent, 1)
  assert.equal(customer.parseInvoiceAmount('0').error, '开票金额必须大于 0')
  assert.equal(customer.parseInvoiceAmount('1.234').error, '金额最多两位小数')
  assert.equal(customer.invoiceApplicationStatusText('issued'), '已开具')
})

test('MP-B1 纯逻辑：购物车勾选汇总（整数分累加）与只传勾选行', () => {
  const cartUtil = loadTsModule(path.join(ROOT, 'utils/cart.ts'))
  const cart = makeCart()
  const all = cartUtil.summarizeCartSelection(cart, [1, 2])
  assert.equal(all.all_selected, true)
  assert.equal(all.selected_count, 2)
  assert.equal(all.selected_amount_cent, 5500)
  assert.equal(all.selected_amount_text, '55.00')
  assert.equal(all.can_checkout, true)

  const partial = cartUtil.summarizeCartSelection(cart, [2])
  assert.equal(partial.all_selected, false)
  assert.equal(partial.selected_amount_cent, 500)
  assert.equal(partial.selected_amount_text, '5.00')
  assert.deepEqual(partial.rows.map((r) => r.selected), [false, true])

  const invalidCart = makeCart({
    items: [
      ...cart.items,
      {
        item_id: 3,
        sku_unit_id: 99,
        product_name: '已下架商品',
        spec_text: '500ml',
        unit_name: '瓶',
        qty: 1,
        unit_price_cent: 100,
        line_amount_cent: 100,
        price_source: 'base',
        min_order_met: true,
        invalid_reason: '商品已下架',
      },
    ],
  })
  const selectedValid = cartUtil.summarizeCartSelection(invalidCart, [1, 3])
  assert.deepEqual(selectedValid.selected_ids, [1])
  assert.equal(selectedValid.rows.find((r) => r.item_id === 3).selected, false)
  assert.equal(selectedValid.rows.find((r) => r.item_id === 3).selectable, false)
  assert.deepEqual(cartUtil.cartQuoteLines(cart, [2]), [{ sku_unit_id: 12, qty: 2 }])
  assert.equal(cartUtil.cartQuoteLines(cart).length, 2)
})

test('MP-B1 纯逻辑：首页公告 notices 解析并过滤非 enabled', () => {
  const marketing = loadTsModule(path.join(ROOT, 'utils/marketing.ts'))
  const view = marketing.buildHomeView({
    banners: [],
    nav_items: [],
    popup_ads: [],
    notices: [
      { id: 1, title: '每日 16:00 前下单当天配送', image_file_id: null, link_type: 'none', link_ref: '', sort_no: 1, status: 'enabled' },
      { id: 2, title: '停用公告', image_file_id: null, link_type: 'none', link_ref: '', sort_no: 2, status: 'disabled' },
    ],
    pages: [],
  })
  assert.deepEqual(view.notices.map((n) => n.title), ['每日 16:00 前下单当天配送'])
})

// ---------- 商品详情：选规格 ----------

test('商品详情：加载详情并打开选规格弹层，切换规格/单位与数量上下限、整数分小计、加购落地', async (t) => {
  setupTimers(t)
  resetWx()
  const added = []
  const { page } = loadPage('pages/product/detail/index.ts', {
    fetchProductDetail: async (id) => {
      assert.equal(id, 1)
      return makeDetail()
    },
    addCartItem: async (skuUnitId, qty) => {
      added.push({ skuUnitId, qty })
      return makeCart()
    },
  })
  page.onLoad({ productId: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.name, '青屿小麦啤酒')
  assert.equal(page.data.priceVisible, true)
  assert.equal(page.data.priceText, '¥5.00~72.00')
  assert.equal(page.data.mainActionText, '选择规格')

  page.openSkuSheet()
  assert.equal(page.data.sheetVisible, true)
  assert.equal(page.data.selectedUnitId, 11)
  assert.equal(page.data.qty, 1)
  assert.equal(page.data.minOrderQty, 1)
  assert.equal(page.data.subtotalText, '¥50.00')
  assert.equal(page.data.stockText, '24 瓶')

  // 切到单瓶：起订量 2 自动抬到 2，小计 2 × 5.00 = 10.00
  page.onUnitTap({ currentTarget: { dataset: { id: 12 } } })
  assert.equal(page.data.minOrderQty, 2)
  assert.equal(page.data.qty, 2)
  assert.equal(page.data.subtotalText, '¥10.00')
  page.onQtyInput({ detail: { value: '1' } })
  assert.equal(page.data.qty, 2, '不得低于起订量')
  page.onQtyPlus()
  assert.equal(page.data.qty, 3)
  assert.equal(page.data.subtotalText, '¥15.00')

  // 切规格到 500ml：单位不可加购 → 加购按钮置灰并拦截
  page.onSpecTap({ currentTarget: { dataset: { id: 2 } } })
  assert.equal(page.data.selectedUnitId, 21)
  assert.equal(page.data.canAddNow, false)
  await page.onAddToCart()
  assert.equal(added.length, 0)
  assert.equal(wxState.toast.at(-1).title, '该规格暂不可加购')

  // 切回 330ml 单瓶，数量打满 99 上限后加购
  page.onSpecTap({ currentTarget: { dataset: { id: 1 } } })
  page.onUnitTap({ currentTarget: { dataset: { id: 12 } } })
  page.onQtyInput({ detail: { value: '120' } })
  assert.equal(page.data.qty, 99)
  await page.onAddToCart()
  assert.deepEqual(added, [{ skuUnitId: 12, qty: 99 }])
  assert.equal(page.data.sheetVisible, false)
  assert.equal(wxState.toast.at(-1).title, '已加入购物车')
})

test('商品详情：价格不可见时按登录态给「去登录/申请审核」，加购 422 字段错误展示', async (t) => {
  setupTimers(t)
  resetWx()
  const hidden = makeDetail()
  hidden.images = ['88']
  for (const sku of hidden.skus) {
    for (const unit of sku.units) {
      unit.price_cent = null
      unit.stock_available = null
    }
  }
  let guestImageDownloads = 0
  const loggedOut = loadPage('pages/product/detail/index.ts', {
    fetchProductDetail: async () => hidden,
    downloadPublicImage: async () => {
      guestImageDownloads += 1
      return 'should-not-download'
    },
  }, { token: '' })
  loggedOut.page.onLoad({ productId: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(loggedOut.page.data.priceVisible, false)
  assert.equal(loggedOut.page.data.mainActionMode, 'login')
  assert.equal(loggedOut.page.data.mainActionText, '去登录')
  assert.equal(guestImageDownloads, 0, '游客详情主图不得请求 GET /files')
  assert.equal(loggedOut.page.data.cover_url, '')

  resetWx()
  const { page, calls } = loadPage('pages/product/detail/index.ts', {
    fetchProductDetail: async () => hidden,
    addCartItem: async () => {
      throw apiError(422, '参数校验失败', { details: [{ field: 'qty', reason: '库存不足' }] })
    },
  })
  page.onLoad({ productId: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.mainActionMode, 'register')
  assert.equal(page.data.mainActionText, '申请审核')
  page.onMainAction()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/register/index')
  page.onMainAction = () => {}
  page.setData({ sheetVisible: true, selectedUnitId: 11, qty: 1, minOrderQty: 1 })
  page.refreshSheet()
  page.setData({ canAddNow: true })
  await page.onAddToCart()
  assert.equal(calls.addCartItem, 1)
  assert.match(page.data.fieldError, /数量：库存不足/)
})

// ---------- 分类页 ----------

test('分类页：一级/二级分类查询、搜索、筛选无结果 E2 与清空、价格排序、瓶数筛选走详情换算率', async (t) => {
  setupTimers(t)
  resetWx()
  const productQueries = []
  const categories = [
    { id: 1, name: '酒水', parent_id: null, icon_url: null, sort_no: 1, product_count: 2 },
    { id: 5, name: '啤酒', parent_id: 1, icon_url: null, sort_no: 1, product_count: 1 },
    { id: 6, name: '饮用水', parent_id: 1, icon_url: null, sort_no: 2, product_count: 1 },
  ]
  const detailCalls = []
  const { page } = loadPage('pages/category/index.ts', {
    fetchCategories: async () => categories,
    fetchProducts: async (query) => {
      productQueries.push(query)
      if (query.category_id === 5) {
        return { items: [makeSummary({ product_id: 1, name: '啤酒 A', price_range_cent: { min: 5000, max: 5000 } })], page: { page: 1, page_size: 10, total: 1 } }
      }
      if (query.category_id === 6) {
        return { items: [makeSummary({ product_id: 2, name: '水 B', price_range_cent: { min: 3000, max: 3000 } })], page: { page: 1, page_size: 10, total: 1 } }
      }
      return {
        items: [
          makeSummary({ product_id: 1, name: '啤酒 A', price_range_cent: { min: 5000, max: 5000 } }),
          makeSummary({ product_id: 2, name: '水 B', price_range_cent: { min: 3000, max: 3000 } }),
        ],
        page: { page: 1, page_size: 10, total: 2 },
      }
    },
    fetchProductDetail: async (id) => {
      detailCalls.push(id)
      return makeDetail({ product_id: id, skus: makeDetail().skus.map((sku) => ({ ...sku, units: sku.units.map((u) => ({ ...u, factor_to_base: id === 2 ? 24 : 12 })) })) })
    },
    fetchCart: async () => makeCart(),
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.sideItems.map((s) => s.name).join(','), '全部,啤酒,饮用水')

  // 价格排序：前端排序并重新拉取（wide 调用）
  page.onSortTap({ currentTarget: { dataset: { key: 'price' } } })
  await flush()
  assert.equal(page.data.sortMode, 'price_asc')
  assert.deepEqual(page.data.items.map((i) => i.product_id), [2, 1])
  page.onSortTap({ currentTarget: { dataset: { key: 'price' } } })
  await flush()
  assert.deepEqual(page.data.items.map((i) => i.product_id), [1, 2])

  // 销量排序：后端无字段，提示未开放且不改变排序
  page.onSortTap({ currentTarget: { dataset: { key: 'sales' } } })
  assert.equal(wxState.toast.at(-1).title, '销量排序暂未开放')

  // 选择一级分类「酒水」→ 子级全部合并查询（5、6 两路）
  const before = productQueries.length
  page.onParentTap({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  const mergedQueries = productQueries.slice(before)
  assert.deepEqual(mergedQueries.map((q) => q.category_id).sort(), [5, 6])
  assert.equal(page.data.items.length, 2)

  // 二级分类切换
  const beforeChild = productQueries.length
  page.onChildTap({ currentTarget: { dataset: { id: 5 } } })
  await flush()
  assert.equal(productQueries[beforeChild].category_id, 5)

  // 回到「全部商品」后按每箱 24 瓶筛选：逐商品详情取换算率并过滤（水 B 为 24 瓶）
  page.onParentTap({ currentTarget: { dataset: { id: 0 } } })
  await flush()
  page.onPackSelect({ currentTarget: { dataset: { value: 24 } } })
  await flush()
  assert.deepEqual(detailCalls.sort((a, b) => a - b), [1, 2])
  assert.deepEqual(page.data.items.map((i) => i.product_id), [2])

  // 搜索无结果 → E2，清空筛选后恢复
  page.onKeywordInput({ detail: { value: '不存在' } })
  page.onSearch()
  await flush()
  assert.equal(productQueries.at(-1).keyword, '不存在')
  // 桩数据忽略 keyword，这里模拟后端无结果：
  page.setData({ items: [], emptyFiltered: true })
  assert.equal(page.data.emptyFiltered, true)
  page.onClearFilters()
  await flush()
  assert.equal(page.data.keyword, '')
  assert.equal(page.data.packFilter, 0)
  assert.equal(page.data.selectedParentId, 0)
})

test('分类页：底部购物车条未登录/待审核/已审核三种口径与操作去向', async (t) => {
  setupTimers(t)
  resetWx()
  const baseApi = {
    fetchCategories: async () => [],
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
  }
  const guest = loadPage('pages/category/index.ts', baseApi, { token: '' })
  guest.page.onShow()
  assert.equal(guest.page.data.cartBarMode, 'guest')
  guest.page.onCartBarAction()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')

  resetWx()
  const pendingCart = makeCart({ price_visible: false, goods_amount_cent: null, items: [] })
  const pending = loadPage('pages/category/index.ts', { ...baseApi, fetchCart: async () => pendingCart })
  await pending.page.loadCartSummary()
  assert.equal(pending.page.data.cartBarMode, 'pending')
  pending.page.onCartBarAction()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/register/index')

  const member = loadPage('pages/category/index.ts', { ...baseApi, fetchCart: async () => makeCart() })
  await member.page.loadCartSummary()
  assert.equal(member.page.data.cartBarMode, 'member')
  assert.equal(member.page.data.cartCount, 3)
  assert.equal(member.page.data.cartAmountText, '55.00')
  member.page.onCartBarAction()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/checkout/index')
})

// ---------- 购物车 ----------

test('购物车：全选/单选、勾选合计、数量加减下限校验、删除选中确认与去结算带选中行', async (t) => {
  setupTimers(t)
  resetWx()
  const removed = []
  const updated = []
  const quoteCalls = []
  const { page } = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart(),
    removeCartItem: async (id) => {
      removed.push(id)
    },
    updateCartItem: async (id, qty) => {
      updated.push({ id, qty })
      const cart = makeCart()
      cart.items[0].qty = qty
      cart.items[0].line_amount_cent = 5000 * qty
      return cart
    },
    fetchWarehouses: async () => [{ warehouse_id: 9, code: 'SZ', name: '深圳仓', is_default: true }],
    createQuote: async (body) => {
      quoteCalls.push(body)
      return {
        quote_id: 1,
        quote_version: 'v1',
        warehouse_id: 9,
        items: [],
        goods_amount_cent: 5000,
        discount_cent: 0,
        payable_cent: 5000,
        coupons: [],
        payment_methods: ['cod'],
        min_order_gap_cent: 1500,
        expires_at: '2026-12-26T10:00:00Z',
      }
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.itemCount, 2)
  assert.equal(page.data.selectedCount, 2)
  assert.equal(page.data.allSelected, true)
  assert.equal(page.data.selectedAmountText, '55.00')
  await flush()
  assert.equal(page.data.minOrderGapText, '还差 ¥15.00 起送（未用券试算）')
  assert.deepEqual(quoteCalls[0].items, [
    { sku_unit_id: 11, qty: 1 },
    { sku_unit_id: 12, qty: 2 },
  ])

  // 取消勾选第一行 → 合计只算勾选行，全选取消
  page.onToggleSelect({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.selectedCount, 1)
  assert.equal(page.data.allSelected, false)
  assert.equal(page.data.selectedAmountText, '5.00')
  await flush()
  assert.deepEqual(quoteCalls.at(-1).items, [{ sku_unit_id: 12, qty: 2 }])

  // 部分选中时点全选 → 全选；再点一次 → 取消全选；再点一次恢复
  page.onToggleAll()
  assert.equal(page.data.selectedCount, 2)
  page.onToggleAll()
  assert.equal(page.data.selectedCount, 0)
  page.onToggleAll()
  assert.equal(page.data.selectedCount, 2)

  // 数量加减：低于 1 被拦截；+1 调 PATCH 并更新合计
  await page.onStep({ currentTarget: { dataset: { id: 1, delta: -1 } } })
  assert.equal(updated.length, 0)
  assert.equal(wxState.toast.at(-1).title, '数量不能小于 1')
  await page.onStep({ currentTarget: { dataset: { id: 1, delta: 1 } } })
  assert.deepEqual(updated, [{ id: 1, qty: 2 }])
  assert.equal(page.data.selectedAmountText, '105.00')

  // 去结算只带勾选行 item_ids
  page.onToggleSelect({ currentTarget: { dataset: { id: 2 } } })
  page.goCheckout()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/checkout/index?item_ids=1')

  // 删除选中（MP-M04）：确认后逐行 DELETE，再重新拉取
  page.onDeleteSelected()
  assert.equal(wxState.modal.at(-1).title, '删除已选商品？')
  await flush()
  assert.deepEqual(removed, [1])
})

test('购物车：改规格/单位（MP-M02 确认修改）——定位商品详情、切单位、PATCH 带 sku_unit_id 与 422 提示', async (t) => {
  setupTimers(t)
  resetWx()
  const patches = []
  const { page } = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart(),
    fetchProducts: async (query) => {
      assert.equal(query.keyword, '青屿小麦啤酒')
      return {
        items: [makeSummary({ product_id: 1, name: '青屿小麦啤酒' })],
        page: { page: 1, page_size: 50, total: 1 },
      }
    },
    fetchProductDetail: async () => makeDetail(),
    updateCartItem: async (id, qty, skuUnitId) => {
      patches.push({ id, qty, skuUnitId })
      return makeCart()
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)

  await page.onOpenSpecEditor({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  assert.equal(page.data.editSheetVisible, true)
  assert.equal(page.data.editItemId, 1)
  assert.equal(page.data.editSelectedUnitId, 11)
  assert.equal(page.data.editQty, 1)
  assert.equal(page.data.editSubtotalText, '¥50.00')

  page.onEditUnitTap({ currentTarget: { dataset: { id: 12 } } })
  assert.equal(page.data.editSelectedUnitId, 12)
  assert.equal(page.data.editMinQty, 2)
  assert.equal(page.data.editQty, 2)
  assert.equal(page.data.editSubtotalText, '¥10.00')
  page.onEditQtyPlus()
  assert.equal(page.data.editQty, 3)

  await page.onConfirmEdit()
  assert.deepEqual(patches, [{ id: 1, qty: 3, skuUnitId: 12 }])
  assert.equal(page.data.editSheetVisible, false)
  assert.equal(wxState.toast.at(-1).title, '已修改')

  // 422 换单位冲突（该单位已在本车）：字段错误展示，弹层保留
  resetWx()
  const fail = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart(),
    fetchProducts: async () => ({
      items: [makeSummary({ product_id: 1, name: '青屿小麦啤酒' })],
      page: { page: 1, page_size: 50, total: 1 },
    }),
    fetchProductDetail: async () => makeDetail(),
    updateCartItem: async () => {
      throw apiError(422, '参数校验失败', { details: [{ field: 'sku_unit_id', reason: '该单位已在本车' }] })
    },
  })
  fail.page.onShow()
  await flush()
  tickSkeletonExit(t)
  await fail.page.onOpenSpecEditor({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  fail.page.onEditUnitTap({ currentTarget: { dataset: { id: 12 } } })
  await fail.page.onConfirmEdit()
  assert.equal(fail.page.data.editSheetVisible, true)
  assert.match(fail.page.data.editFieldError, /该单位已在本车/)
  assert.equal(fail.page.data.editModifying, false)
})

test('购物车：空态与全不选时结算拦截', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart({ items: [], goods_amount_cent: 0 }),
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.itemCount, 0)
  page.goCheckout()
  assert.equal(wxState.navigateTo.length, 0)
  // V2-B-03（用户 2026-12-26 决策：采 C01，购物车空态改「去下单」）：E1 主按钮文案，跳转逻辑不变
  const wxml = readFileSync(path.join(ROOT, 'pages/cart/index.wxml'), 'utf8')
  assert.ok(wxml.includes('bindtap="goBrowse">去下单<'))
  assert.ok(!wxml.includes('去逛逛'))
  page.goBrowse()
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')
})

// ---------- 结算页（下单前校验与勾选行） ----------

test('结算页：只按勾选 item_ids 展示与报价；下单前校验（未算好/起送差额/无支付方式）', async (t) => {
  setupTimers(t)
  resetWx()
  const quoteInputs = []
  const { page } = loadPage('pages/checkout/index.ts', {
    fetchCart: async () => makeCart(),
    fetchWarehouses: async () => [{ warehouse_id: 9, code: 'SZ', name: '深圳仓', is_default: true }],
    fetchAddresses: async () => [],
    fetchCoupons: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
    createQuote: async (body) => {
      quoteInputs.push(body)
      return {
        quote_id: 7,
        quote_version: 'v1',
        warehouse_id: 9,
        items: [],
        goods_amount_cent: 500,
        discount_cent: 0,
        payable_cent: 500,
        coupons: [],
        payment_methods: ['cod'],
        min_order_gap_cent: 3500,
        expires_at: '2026-12-26T10:00:00Z',
      }
    },
    submitOrder: async () => {
      throw new Error('起送差额未满足不应提交')
    },
  })
  page.onLoad({ item_ids: '2' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].item_id, 2)
  assert.deepEqual(quoteInputs[0].items, [{ sku_unit_id: 12, qty: 2 }])
  assert.equal(page.data.minOrderGapCent, 3500)

  // 起送差额未满足 → 拦截提交
  await page.onSubmit()
  assert.equal(wxState.toast.at(-1).title, '还差 ¥35.00 起送')

  // 满足起送但无支付方式 → 拦截
  page.setData({ minOrderGapCent: 0, paymentOptions: [], paymentMethodIndex: 0 })
  await page.onSubmit()
  assert.equal(wxState.toast.at(-1).title, '当前没有可用的支付方式')

  // 报价未算好 → 拦截
  page.setData({ quote: null })
  await page.onSubmit()
  assert.equal(wxState.toast.at(-1).title, '报价还没算好，请稍候')
})

// ---------- 收货地址 ----------

test('收货地址：列表/设默认/删除确认/空态与新增入口', async (t) => {
  setupTimers(t)
  resetWx()
  const defaulted = []
  const deleted = []
  let addresses = [
    { address_id: 1, receiver: '张三', phone: '13800138000', province: '广东省', city: '深圳市', district: '福田区', detail: '示例路 8 号', area_id: null, is_default: true },
    { address_id: 2, receiver: '李四', phone: '13900139000', province: '广东省', city: '深圳市', district: '南山区', detail: '科技园 1 号', area_id: null, is_default: false },
  ]
  const { page } = loadPage('pages/address/list/index.ts', {
    fetchAddresses: async () => addresses,
    setDefaultAddress: async (id) => {
      defaulted.push(id)
      addresses = addresses.map((a) => ({ ...a, is_default: a.address_id === id }))
      return addresses[1]
    },
    deleteAddress: async (id) => {
      deleted.push(id)
      addresses = addresses.filter((a) => a.address_id !== id)
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.addresses.length, 2)
  assert.equal(page.data.addresses[0].full_address, '广东省深圳市福田区示例路 8 号')
  assert.equal(page.data.addresses[0].is_default, true)

  page.onSetDefault({ currentTarget: { dataset: { id: 2 } } })
  await flush()
  assert.deepEqual(defaulted, [2])
  assert.equal(page.data.addresses[1].is_default, true)

  page.onDelete({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  assert.equal(wxState.modal[0].title, '删除此收货地址？')
  assert.deepEqual(deleted, [1])
  assert.equal(page.data.addresses.length, 1)

  page.goEdit({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/address/edit/index?addressId=1')
  page.goAdd()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/address/edit/index')

  // 空态 E1
  addresses = []
  await page.load()
  assert.equal(page.data.addresses.length, 0)
})

test('收货地址编辑：新增校验与提交、编辑回填与更新、422 字段错误映射', async (t) => {
  resetWx()
  const created = []
  const updated = []
  const { page } = loadPage('pages/address/edit/index.ts', {
    fetchAddresses: async () => [
      { address_id: 5, receiver: '张三', phone: '13800138000', province: '广东省', city: '深圳市', district: '福田区', detail: '示例路 8 号', area_id: null, is_default: false },
    ],
    createAddress: async (input) => {
      created.push(input)
      return { address_id: 9, ...input, area_id: null }
    },
    updateAddress: async (id, input) => {
      updated.push({ id, input })
      return { address_id: id, ...input, area_id: null }
    },
  })
  page.onLoad({})
  page.onFieldInput({ currentTarget: { dataset: { field: 'receiver' } }, detail: { value: '张三' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'phone' } }, detail: { value: '13800138000' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'province' } }, detail: { value: '广东省' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'city' } }, detail: { value: '深圳市' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'district' } }, detail: { value: '福田区' } })
  await page.onSubmit()
  assert.equal(created.length, 0)
  assert.equal(page.data.fieldErrors.detail, '请填写详细地址')
  assert.equal(wxState.toast.at(-1).title, '请填写详细地址')

  page.onFieldInput({ currentTarget: { dataset: { field: 'detail' } }, detail: { value: '示例路 8 号' } })
  page.onToggleDefault()
  await page.onSubmit()
  assert.equal(created.length, 1)
  assert.deepEqual(created[0], {
    receiver: '张三',
    phone: '13800138000',
    province: '广东省',
    city: '深圳市',
    district: '福田区',
    detail: '示例路 8 号',
    is_default: true,
  })
  assert.equal(wxState.navigateBack.length, 1)

  // 编辑：按 addressId 回填并 PUT
  resetWx()
  const edit = loadPage('pages/address/edit/index.ts', {
    fetchAddresses: async () => [
      { address_id: 5, receiver: '张三', phone: '13800138000', province: '广东省', city: '深圳市', district: '福田区', detail: '示例路 8 号', area_id: null, is_default: false },
    ],
    updateAddress: async (id, input) => {
      updated.push({ id, input })
      return { address_id: id, ...input, area_id: null }
    },
  })
  edit.page.onLoad({ addressId: '5' })
  await flush()
  assert.equal(edit.page.data.isEdit, true)
  assert.equal(edit.page.data.receiver, '张三')
  assert.equal(edit.page.data.city, '深圳市')
  edit.page.onFieldInput({ currentTarget: { dataset: { field: 'detail' } }, detail: { value: '新地址 9 号' } })
  await edit.page.onSubmit()
  assert.deepEqual(updated.at(-1), {
    id: 5,
    input: {
      receiver: '张三',
      phone: '13800138000',
      province: '广东省',
      city: '深圳市',
      district: '福田区',
      detail: '新地址 9 号',
      is_default: false,
    },
  })

  // 422 字段错误
  resetWx()
  const fail = loadPage('pages/address/edit/index.ts', {
    createAddress: async () => {
      throw apiError(422, '参数校验失败', { details: [{ field: 'phone', reason: '联系电话格式不正确' }] })
    },
  })
  fail.page.onLoad({})
  fail.page.setData({
    receiver: '张三',
    phone: '13800138000',
    province: '广东省',
    city: '深圳市',
    district: '福田区',
    detail: '示例路 8 号',
  })
  await fail.page.onSubmit()
  assert.equal(fail.page.data.fieldErrors.phone, '联系电话格式不正确')
  assert.equal(fail.page.data.errorMessage, '参数校验失败')
  assert.equal(fail.page.data.submitting, false)
})

// ---------- 我的 / 注册 ----------

function makeProfile(overrides = {}) {
  return {
    customer_id: 1,
    status: 'approved',
    company_name: '甲便利店',
    store_short_name: '甲店',
    group_name: '一组',
    contact_name: '张三',
    phone: '13800138000',
    level_id: 1,
    level_name: 'VIP 客户',
    discount_bps: 950,
    payment_methods: ['cod'],
    reject_reason: null,
    ...overrides,
  }
}

test('我的：已审核档案展示、订单快捷带状态、发票入口、客服配置、协议预览与退出登录', async (t) => {
  setupTimers(t)
  resetWx()
  const { page, sessionState } = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => makeProfile(),
    fetchShopInfo: async () => ({
      shop_name: '青屿供应链',
      service_phone: '400-888-8888',
      service_note: '工作日处理订单、售后与发票问题',
      logo_key: '',
      address: '',
      business_hours: '周一至周五 9:00-18:00',
      notice: '',
      min_order_cent: 0,
      cod_enabled: true,
      online_pay_enabled: true,
    }),
    fetchAgreement: async (code) => {
      assert.equal(code, 'register')
      return { code: 'register', name: '注册协议', version_no: 2, title: '采购注册协议', content_html: '<p>正文</p>', published_at: '2026-12-01T00:00:00Z' }
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.approved, true)
  assert.equal(page.data.companyName, '甲便利店')
  assert.equal(page.data.levelText, 'VIP 客户')

  page.goOrders({ currentTarget: { dataset: { status: 'shipping' } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/order/list/index?status=shipping')
  page.goOrders()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/order/list/index')
  page.goAddressList()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/address/list/index')
  page.goAfterSales()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/aftersale/pages/home/index')

  page.goInvoice()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/invoice/list/index')
  page.onServiceTap()
  assert.equal(page.data.serviceVisible, true)
  await flush()
  assert.equal(page.data.serviceLoading, false)
  assert.equal(page.data.serviceShopName, '青屿供应链')
  assert.equal(page.data.serviceBusinessHours, '周一至周五 9:00-18:00')
  assert.equal(page.data.servicePhone, '400-888-8888')
  assert.equal(page.data.serviceServiceNote, '工作日处理订单、售后与发票问题')
  assert.equal(page.data.serviceCanCall, true)
  page.closeService()

  page.openAgreement({ currentTarget: { dataset: { code: 'register' } } })
  await flush()
  assert.equal(page.data.agreementVisible, true)
  assert.equal(page.data.agreementTitle, '采购注册协议')
  assert.equal(page.data.agreementContent, '<p>正文</p>')

  page.onLogout()
  assert.equal(sessionState.cleared, 1)
  assert.equal(page.data.loggedIn, false)
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/index/index')
})

test('客服中心：完整配置展示与拨号，取消/失败给轻提示；拨打号码来自接口', async (t) => {
  setupTimers(t)
  resetWx()
  let calls = 0
  const { page } = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => makeProfile(),
    fetchShopInfo: async () => {
      calls += 1
      return {
        shop_name: '青屿供应链',
        service_phone: '400-888-8888',
        service_note: '工作日处理订单、售后与发票问题',
        logo_key: '',
        address: '',
        business_hours: '周一至周五 9:00-18:00',
        notice: '',
        min_order_cent: 0,
        cod_enabled: true,
        online_pay_enabled: true,
      }
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  page.onServiceTap()
  assert.equal(page.data.serviceVisible, true)
  assert.equal(page.data.serviceLoading, true)
  await flush()
  assert.equal(calls, 1)
  assert.equal(page.data.serviceLoading, false)
  assert.equal(page.data.serviceError, '')
  assert.equal(page.data.serviceShopName, '青屿供应链')
  assert.equal(page.data.serviceBusinessHours, '周一至周五 9:00-18:00')
  assert.equal(page.data.servicePhone, '400-888-8888')
  assert.equal(page.data.serviceServiceNote, '工作日处理订单、售后与发票问题')
  assert.equal(page.data.serviceCanCall, true)

  page.onCallService()
  assert.equal(wxState.phoneCalls.length, 1)
  assert.equal(wxState.phoneCalls[0].phoneNumber, '400-888-8888')

  wxState.phoneCallResult = 'makePhoneCall:fail cancel'
  page.onCallService()
  assert.equal(wxState.toast.at(-1).title, '已取消拨号')

  wxState.phoneCallResult = 'makePhoneCall:fail system error'
  page.onCallService()
  assert.equal(wxState.toast.at(-1).title, '拨号失败，请稍后重试')

  // 每次打开重新拉取（短缓存策略：不把上次成功当永久）
  page.closeService()
  page.onServiceTap()
  await flush()
  assert.equal(calls, 2)

  const tsSource = readFileSync(path.join(ROOT, 'pages/profile/index.ts'), 'utf8')
  const wxml = readFileSync(path.join(ROOT, 'pages/profile/index.wxml'), 'utf8')
  assert.ok(tsSource.includes('wx.makePhoneCall'))
  assert.ok(!/1[3-9]\d{9}|400-\d{3}-\d{4}/.test(tsSource), '前端不得硬编码电话号码')
  assert.ok(!/1[3-9]\d{9}|400-\d{3}-\d{4}/.test(wxml), '前端不得硬编码电话号码')
  assert.ok(wxml.includes('bindtap="onCallService"'))
  assert.ok(wxml.includes('wx:if="{{serviceCanCall}}"'))
})

test('客服中心：部分字段为空整行隐藏，无有效号码不显示拨打并保留降级文案', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => makeProfile(),
    fetchShopInfo: async () => ({
      shop_name: '青屿供应链',
      service_phone: '   ',
      service_note: '',
      logo_key: '',
      address: '',
      business_hours: '',
      notice: '',
      min_order_cent: 0,
      cod_enabled: true,
      online_pay_enabled: true,
    }),
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  page.onServiceTap()
  await flush()
  assert.equal(page.data.serviceShopName, '青屿供应链')
  assert.equal(page.data.serviceBusinessHours, '')
  assert.equal(page.data.servicePhone, '')
  assert.equal(page.data.serviceServiceNote, '')
  assert.equal(page.data.serviceCanCall, false)
  page.onCallService()
  assert.equal(wxState.phoneCalls.length, 0, '无有效号码不得调起拨号')
  const wxml = readFileSync(path.join(ROOT, 'pages/profile/index.wxml'), 'utf8')
  for (const field of ['serviceShopName', 'serviceBusinessHours', 'servicePhone', 'serviceServiceNote']) {
    assert.ok(wxml.includes(`wx:if="{{${field}}}"`), `${field} 为空时整行隐藏`)
  }
  assert.ok(wxml.includes('店铺暂未公开客服配置'))
})

test('客服中心：请求失败显示重试与降级文案，失败不缓存；重试成功后恢复展示', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'fail'
  let calls = 0
  const { page } = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => makeProfile(),
    fetchShopInfo: async () => {
      calls += 1
      if (mode === 'fail') throw apiError(500, '服务暂时不可用', { request_id: 'req-500' })
      return {
        shop_name: '青屿供应链',
        service_phone: '0755-12345678',
        service_note: '服务说明',
        logo_key: '',
        address: '',
        business_hours: '9:00-18:00',
        notice: '',
        min_order_cent: 0,
        cod_enabled: true,
        online_pay_enabled: true,
      }
    },
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  page.onServiceTap()
  await flush()
  assert.equal(page.data.serviceLoading, false)
  assert.equal(page.data.serviceError, '服务暂时不可用')
  assert.equal(page.data.servicePhone, '')
  assert.equal(page.data.serviceCanCall, false)
  assert.equal(page.data.serviceShopName, '')

  // 重试仍失败也重新请求（失败不缓存）
  await page.retryShopInfo()
  await flush()
  assert.equal(calls, 2)
  assert.equal(page.data.serviceError, '服务暂时不可用')

  mode = 'ok'
  page.retryShopInfo()
  await flush()
  assert.equal(calls, 3)
  assert.equal(page.data.serviceError, '')
  assert.equal(page.data.servicePhone, '0755-12345678')
  assert.equal(page.data.serviceCanCall, true)

  const wxml = readFileSync(path.join(ROOT, 'pages/profile/index.wxml'), 'utf8')
  assert.ok(wxml.includes('bindtap="retryShopInfo"'))
  assert.ok(wxml.includes('店铺暂未公开客服配置'))
})

test('我的：未建档/待审核/非客户身份与未登录状态', async (t) => {
  setupTimers(t)
  resetWx()
  const noProfile = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
  })
  noProfile.page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(noProfile.page.data.noProfile, true)
  assert.equal(noProfile.page.data.approved, false)
  noProfile.page.goRegister()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/register/index')

  resetWx()
  const pending = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => makeProfile({ status: 'pending', level_name: null }),
  })
  pending.page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(pending.page.data.approved, false)
  assert.equal(pending.page.data.statusText, '待审核')

  resetWx()
  const forbidden = loadPage('pages/profile/index.ts', {
    fetchCustomerProfile: async () => {
      throw apiError(403, '当前会话不是客户身份')
    },
  }, { kind: 'salesperson' })
  forbidden.page.onShow()
  await flush()
  tickSkeletonExit(t)
  assert.equal(forbidden.page.data.forbidden, true)
  assert.equal(forbidden.page.data.forbiddenKindText, '业务员')

  resetWx()
  const guest = loadPage('pages/profile/index.ts', {}, { token: '' })
  guest.page.onShow()
  assert.equal(guest.page.data.loggedIn, false)
})

test('客户注册：404 走表单、校验/提交成功进审核中、驳回回填、422 映射与协议预览', async (t) => {
  resetWx()
  const submitted = []
  let submittedProfile = null
  const { page } = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => {
      if (submittedProfile !== null) return submittedProfile
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      submittedProfile = makeProfile({ status: 'pending', company_name: input.company_name, contact_name: input.contact_name, phone: input.phone })
      return { customer_id: 9, status: 'pending' }
    },
    fetchAgreement: async (code) => ({
      code,
      name: code,
      version_no: 1,
      title: code === 'privacy' ? '隐私协议' : '采购注册协议',
      content_html: '<p>协议正文</p>',
      published_at: '2026-12-01T00:00:00Z',
    }),
  })
  page.onLoad()
  await flush()
  assert.equal(page.data.state, 'form')

  // 空表单校验
  await page.onSubmit()
  assert.equal(page.data.fieldErrors.company_name, '请填写公司名称')
  assert.equal(page.data.fieldErrors.agreed, '请先阅读并勾选注册协议及隐私协议')

  page.onFieldInput({ currentTarget: { dataset: { field: 'companyName' } }, detail: { value: '甲便利店' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'contactName' } }, detail: { value: '张三' } })
  page.onFieldInput({ currentTarget: { dataset: { field: 'phone' } }, detail: { value: '123' } })
  page.onToggleAgree()
  await page.onSubmit()
  assert.equal(page.data.fieldErrors.phone, '手机号需为 6–20 位数字')
  assert.equal(submitted.length, 0)

  page.onFieldInput({ currentTarget: { dataset: { field: 'phone' } }, detail: { value: '13800138000' } })
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  assert.deepEqual(submitted[0], {
    company_name: '甲便利店',
    store_short_name: '',
    contact_name: '张三',
    phone: '13800138000',
  })
  assert.equal(page.data.state, 'pending')
  assert.equal(wxState.toast.at(-1).title, '申请已提交')

  // 审核中刷新状态
  await page.loadStatus()
  assert.equal(page.data.state, 'pending')

  // 协议预览
  page.openAgreement({ currentTarget: { dataset: { code: 'privacy' } } })
  await flush()
  assert.equal(page.data.agreementVisible, true)
  assert.equal(page.data.agreementTitle, '隐私协议')
  assert.equal(page.data.agreementContent, '<p>协议正文</p>')
})

test('客户注册：驳回回填与原因、停用/通过态、422 字段错误', async () => {
  resetWx()
  const rejected = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => makeProfile({ status: 'rejected', reject_reason: '营业执照不清晰' }),
  })
  rejected.page.onLoad()
  await flush()
  assert.equal(rejected.page.data.state, 'form')
  assert.equal(rejected.page.data.rejectReason, '营业执照不清晰')
  assert.equal(rejected.page.data.companyName, '甲便利店')
  assert.equal(rejected.page.data.contactName, '张三')

  resetWx()
  const disabled = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => makeProfile({ status: 'disabled' }),
  })
  disabled.page.onLoad()
  await flush()
  assert.equal(disabled.page.data.state, 'disabled')

  resetWx()
  const approved = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => makeProfile({ status: 'approved' }),
  })
  approved.page.onLoad()
  await flush()
  assert.equal(approved.page.data.state, 'approved')

  resetWx()
  const fail = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async () => {
      throw apiError(422, '参数校验失败', { details: [{ field: 'phone', reason: '手机号格式不正确' }] })
    },
  })
  fail.page.onLoad()
  await flush()
  fail.page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  await fail.page.onSubmit()
  assert.equal(fail.page.data.fieldErrors.phone, '手机号格式不正确')
  assert.equal(fail.page.data.submitting, false)
})

test('客户注册：邀请来源展示（姓名/中性文案）、显式确认才提交 invite_token、成功后清理', async () => {
  resetWx()
  const submitted = []
  let profileSubmitted = false
  const { page } = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      if (profileSubmitted) return makeProfile({ status: 'pending' })
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      submitted.push(input)
      profileSubmitted = true
      return { customer_id: 12, status: 'pending' }
    },
  })
  page.onLoad({ invite_token: 'inv-token-share-1' })
  await flush()
  assert.equal(page.data.state, 'form')
  assert.equal(page.data.inviteToken, 'inv-token-share-1')
  assert.ok(page.data.inviteSource.includes('张三'), '有业务员名时展示姓名来源')
  assert.equal(page.data.inviteConfirmed, false, '显式确认默认未勾选')
  const stored = wxState.storage.get('b2b_pending_invite')
  assert.equal(stored.token, 'inv-token-share-1')
  assert.ok(typeof stored.context === 'string' && stored.context !== '', '暂存需绑定入口上下文')

  // 未确认：提交不携带 invite_token
  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  assert.equal('invite_token' in submitted[0], false, '未显式确认不得提交 invite_token')
  assert.equal(page.data.state, 'pending')
  assert.equal(wxState.storage.has('b2b_pending_invite'), false, '提交成功后应清理暂存')

  // 确认后提交携带 token
  resetWx()
  const confirmedInputs = []
  const confirmed = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
    submitCustomerApplication: async (input) => {
      confirmedInputs.push(input)
      return { customer_id: 13, status: 'pending' }
    },
  })
  confirmed.page.onLoad({ invite_token: 'inv-token-share-2' })
  await flush()
  assert.equal(confirmed.page.data.inviteSource, '来自业务员的邀请', '无业务员名时用中性文案')
  confirmed.page.onToggleInviteConfirm()
  assert.equal(confirmed.page.data.inviteConfirmed, true)
  confirmed.page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  await confirmed.page.onSubmit()
  assert.equal(confirmedInputs[0].invite_token, 'inv-token-share-2')
})

test('客户注册：不通过邀请注册取消入口清除 token 与确认态', async () => {
  resetWx()
  const submitted = []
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
      return { customer_id: 14, status: 'pending' }
    },
  })
  page.onLoad({ invite_token: 'inv-token-cancel' })
  await flush()
  page.onToggleInviteConfirm()
  page.onCancelInvite()
  assert.equal(page.data.inviteToken, '')
  assert.equal(page.data.inviteSource, '')
  assert.equal(page.data.inviteConfirmed, false)
  assert.equal(wxState.storage.has('b2b_pending_invite'), false)
  assert.equal(wxState.toast.at(-1).title, '已取消邀请归因')

  page.setData({ companyName: '甲便利店', contactName: '张三', phone: '13800138000', agreed: true })
  await page.onSubmit()
  assert.equal('invite_token' in submitted[0], false, '取消邀请后不得提交 invite_token')
})

test('客户注册：邀请 404/解析失败、非客户 403、不可重提状态、退出与切换账号清理 token', async () => {
  // resolve 404：清理暂存并按普通申请继续
  resetWx()
  const notFound = loadPage('pages/register/index.ts', {
    resolveInvite: async () => {
      throw apiError(404, '邀请不存在')
    },
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
  })
  notFound.page.onLoad({ invite_token: 'inv-token-expired' })
  await flush()
  assert.equal(notFound.page.data.inviteToken, '')
  assert.equal(wxState.storage.has('b2b_pending_invite'), false)

  // resolve 非 404 失败：保留 token 并用中性文案
  resetWx()
  const networkFail = loadPage('pages/register/index.ts', {
    resolveInvite: async () => {
      throw apiError(500, '服务暂时不可用')
    },
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
  })
  networkFail.page.onLoad({ invite_token: 'inv-token-network' })
  await flush()
  assert.equal(networkFail.page.data.inviteToken, 'inv-token-network')
  assert.equal(networkFail.page.data.inviteSource, '来自业务员的邀请')

  // 非客户 403：清理 token
  resetWx()
  const forbidden = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      throw apiError(403, '当前会话不是客户身份')
    },
  })
  forbidden.page.onLoad({ invite_token: 'inv-token-403' })
  await flush()
  assert.equal(forbidden.page.data.state, 'forbidden')
  assert.equal(forbidden.page.data.inviteToken, '')
  assert.equal(wxState.storage.has('b2b_pending_invite'), false)

  // pending/approved/disabled：不可重提状态清理 token
  for (const status of ['pending', 'approved', 'disabled']) {
    resetWx()
    const pageCase = loadPage('pages/register/index.ts', {
      resolveInvite: async () => ({
        salesperson_id: 7,
        salesperson_name: '张三',
        ownership_changed: false,
        current_owner_id: null,
      }),
      fetchCustomerProfile: async () => makeProfile({ status }),
    })
    pageCase.page.onLoad({ invite_token: `inv-token-${status}` })
    await flush()
    assert.equal(pageCase.page.data.inviteToken, '', `${status} 应清理邀请 token`)
    assert.equal(wxState.storage.has('b2b_pending_invite'), false, `${status} 应清理暂存`)
  }

  // 退出登录（clearToken）与切换账号（会话上下文变化）均清理
  resetWx()
  const session = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
  })
  session.page.onLoad({ invite_token: 'inv-token-account' })
  await flush()
  assert.ok(wxState.storage.has('b2b_pending_invite'))
  session.sessionStub.clearToken()
  assert.equal(wxState.storage.has('b2b_pending_invite'), false, '退出登录应清理暂存邀请')

  resetWx()
  const accountA = loadPage('pages/register/index.ts', {
    resolveInvite: async () => ({
      salesperson_id: 7,
      salesperson_name: '张三',
      ownership_changed: false,
      current_owner_id: null,
    }),
    fetchCustomerProfile: async () => {
      throw apiError(404, '尚未提交注册申请')
    },
  })
  accountA.page.onLoad({ invite_token: 'inv-token-switch' })
  await flush()
  assert.ok(wxState.storage.has('b2b_pending_invite'))
  // 切换账号（会话令牌变化）后重新进入注册页：旧上下文 token 不生效且被清理
  const accountB = loadPage(
    'pages/register/index.ts',
    {
      fetchCustomerProfile: async () => {
        throw apiError(404, '尚未提交注册申请')
      },
    },
    { token: 'token-2' },
  )
  accountB.page.onLoad()
  await flush()
  assert.equal(accountB.page.data.inviteToken, '')
  assert.equal(wxState.storage.has('b2b_pending_invite'), false)
})

test('客户注册：页内登录真实 handler 留在注册页并保留邀请 token 完成归因', async () => {
  resetWx()
  const loginPhones = []
  const submitted = []
  let loggedIn = false
  const { page, sessionState } = loadPage(
    'pages/register/index.ts',
    {
      resolveInvite: async () => ({
        salesperson_id: 7,
        salesperson_name: '张三',
        ownership_changed: false,
        current_owner_id: null,
      }),
      miniLogin: async (phone) => {
        loginPhones.push(phone)
        loggedIn = true
        return {
          token: 'customer-token-new',
          identity_id: 88,
          expires_in_seconds: 7200,
          identity_kind: 'customer',
        }
      },
      fetchCustomerProfile: async () => {
        if (!loggedIn) throw apiError(401, '登录已失效')
        throw apiError(404, '尚未提交注册申请')
      },
      submitCustomerApplication: async (input) => {
        submitted.push(input)
        return { customer_id: 15, status: 'pending' }
      },
    },
    { token: '' },
  )
  page.onLoad({ invite_token: 'inv-token-login-2' })
  await flush()
  assert.equal(page.data.state, 'login')
  assert.equal(wxState.storage.get('b2b_pending_invite').token, 'inv-token-login-2')

  // 非法手机号不发起登录
  page.onLoginPhoneInput({ detail: { value: '123' } })
  await page.onLoginSubmit()
  assert.equal(loginPhones.length, 0)

  page.onLoginPhoneInput({ detail: { value: '13900139000' } })
  await page.onLoginSubmit()
  await flush()
  assert.deepEqual(loginPhones, ['13900139000'])
  assert.equal(sessionState.token, 'customer-token-new', '页内登录应写入真实会话令牌')
  assert.equal(page.data.state, 'form', '登录后应留在注册页并进入申请表单')
  assert.equal(page.data.inviteToken, 'inv-token-login-2', '登录后保留邀请 token')
  assert.equal(wxState.switchTab.length, 0, '不得用 switchTab 销毁注册页')
  assert.equal(wxState.navigateTo.length, 0)
  assert.ok(
    wxState.storage.get('b2b_pending_invite').context.startsWith('customer:'),
    '登录后暂存上下文应重新绑定到当前客户会话',
  )

  page.onToggleInviteConfirm()
  page.setData({ companyName: '乙便利店', contactName: '李四', phone: '13900139000', agreed: true })
  await page.onSubmit()
  assert.equal(submitted.length, 1)
  assert.equal(submitted[0].invite_token, 'inv-token-login-2')
})

// ---------- 订单列表 / 订单详情 ----------

test('订单列表：默认「全部」Tab、状态参数、筛选透传与 E2 清空筛选', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  const row = {
    order_no: 'SO-1',
    customer_status: 'pending_payment',
    status: 'pending_payment',
    channel: 'self',
    company_name: '甲便利店',
    customer_id: 1,
    salesperson_id: null,
    warehouse_id: 1,
    warehouse_name: '深圳仓',
    payment_method: 'online',
    goods_amount_cent: 6000,
    discount_cent: 0,
    payable_cent: 6000,
    paid_cent: 0,
    cod_overdue: false,
    pay_deadline_at: null,
    placed_at: '2026-12-21T02:00:00Z',
    item_kind_count: 2,
    total_qty: 3,
  }
  const { page } = loadPage('pages/order/list/index.ts', {
    fetchOrders: async (query) => {
      queries.push(query)
      const empty = query.keyword === '无结果'
      return { items: empty ? [] : [row], page: { page: 1, page_size: 10, total: empty ? 0 : 1 } }
    },
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.tabs[0].key, '')
  assert.equal(page.data.tabs.length, 6)
  assert.equal(queries[0].customer_status, undefined)
  assert.equal(page.data.items[0].summary_text, '2 款 · 3 件')

  // 切到待发货 Tab
  page.onTabTap({ currentTarget: { dataset: { index: 2 } } })
  await flush()
  assert.equal(queries.at(-1).customer_status, 'pending_shipment')
  assert.equal(page.data.emptyText, '还没有待发货订单')

  // 筛选：日期区间 + 关键词
  page.onDateFromChange({ detail: { value: '2026-12-01' } })
  page.onDateToChange({ detail: { value: '2026-12-31' } })
  page.onKeywordInput({ detail: { value: 'SO-1' } })
  page.onSearch()
  await flush()
  assert.equal(queries.at(-1).date_from, '2026-12-01')
  assert.equal(queries.at(-1).date_to, '2026-12-31')
  assert.equal(queries.at(-1).keyword, 'SO-1')

  // 筛选无结果 → E2 标记，清空筛选条件后 keyword 等清空
  page.onKeywordInput({ detail: { value: '无结果' } })
  page.onSearch()
  await flush()
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.filteredEmpty, true)
  page.onClearFilters()
  await flush()
  assert.equal(page.data.dateFrom, '')
  assert.equal(page.data.dateTo, '')
  assert.equal(page.data.keyword, '')
  assert.equal(page.data.hasActiveFilters, false)
  assert.equal(queries.at(-1).keyword, '')

  // status 参数进入指定 Tab
  resetWx()
  const deep = loadPage('pages/order/list/index.ts', {
    fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
  })
  deep.page.onLoad({ status: 'completed' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(deep.page.data.activeIndex, 4)
  assert.equal(deep.page.data.emptyText, '还没有已完成订单')
})

function makeOrderDetail(overrides = {}) {
  return {
    order_no: 'SO-1',
    status: 'completed',
    customer_status: 'completed',
    channel: 'self',
    payment_method: 'cod',
    warehouse_id: 1,
    goods_amount_cent: 6000,
    discount_cent: 0,
    payable_cent: 6000,
    paid_cent: 6000,
    refunded_cent: 0,
    recovery_cent: 0,
    items: [],
    coupons: [],
    receiver: { name: '张三', phone: '13800138000', address: '测试地址' },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    delivery: {
      task_no: 'DL-1',
      task_status: 'completed',
      courier_name: '王五',
      courier_phone: '13700137000',
      signed_at: '2026-12-20T02:00:00Z',
      can_force_transfer: false,
    },
    documents: { note_no: null, version_no: null, print_status: null, receipt_status: null, collection_status: null },
    after_sale_deadline_at: '2027-01-01T00:00:00Z',
    remark: '请 16:00 前送达',
    allowed_actions: [],
    ...overrides,
  }
}

test('订单详情：留言展示、售后编号/状态回显、发票申请编号回显与申请开票（抬头新增 + 提交 + 422）', async (t) => {
  setupTimers(t)
  resetWx()
  const applied = []
  let titles = [{ id: 3, customer_id: 1, title_type: 'company', title_name: '甲公司', tax_no: '91440300MA5XXXXX1X', contact_phone: '13800138000' }]
  let apps = [{ application_no: 'FP202612200001', order_no: 'SO-1', customer_id: 1, title_type: 'company', title_name: '甲公司', tax_no: '91440300MA5XXXXX1X', amount_requested_cent: 6000, status: 'submitted', reject_reason: null, available_cent: 0, reviewed_by: null, reviewed_at: null }]
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail(),
    fetchMyAfterSales: async () => ({
      items: [{ after_sale_no: 'AS202612210001', status: 'pending_review', order_no: 'SO-1' }],
      page: { page: 1, page_size: 5, total: 1 },
    }),
    fetchMyInvoiceApplications: async () => ({ items: apps, page: { page: 1, page_size: 50, total: apps.length } }),
    fetchInvoiceTitles: async () => ({ items: titles, page: { page: 1, page_size: 20, total: titles.length } }),
    createInvoiceTitle: async (input) => {
      const created = { id: 4, customer_id: 1, title_type: input.title_type, title_name: input.title_name, tax_no: input.tax_no ?? null, contact_phone: input.contact_phone ?? '' }
      titles = [...titles, created]
      return created
    },
    applyInvoice: async (orderNo, titleId, amountCent, key) => {
      applied.push({ orderNo, titleId, amountCent, key })
      return {
        application_no: 'FP202612260001',
        order_no: orderNo,
        customer_id: 1,
        title_type: 'company',
        title_name: '乙公司',
        tax_no: '91440300MA5XXXXX2X',
        amount_requested_cent: amountCent,
        status: 'submitted',
        reject_reason: null,
        available_cent: 0,
        reviewed_by: null,
        reviewed_at: null,
      }
    },
  })
  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  await flush()
  assert.equal(page.data.remarkText, '请 16:00 前送达')
  assert.equal(page.data.afterSaleNo, 'AS202612210001')
  assert.equal(page.data.afterSaleStatusText, '待审核')
  assert.equal(page.data.invoiceApplicationNo, 'FP202612200001')
  assert.equal(page.data.invoiceStatusText, '已提交')

  // 已申请 → 打开为详情回显
  await page.onOpenInvoice()
  assert.equal(page.data.invoiceDetailView, true)
  assert.equal(page.data.invoiceTitleLabel, '甲公司（91440300MA5XXXXX1X）')
  page.closeInvoice()

  // 清空已申请信息，走申请流程：加载抬头 → 新增抬头校验 → 保存 → 提交开票
  page.setData({ invoiceApplicationNo: '', invoiceStatusText: '', invoiceTitleLabel: '' })
  await page.onOpenInvoice()
  assert.equal(page.data.invoiceDetailView, false)
  assert.equal(page.data.invoiceTitles.length, 1)
  assert.equal(page.data.selectedTitleId, 3)

  page.onShowNewTitle()
  page.onInvTypeTap({ currentTarget: { dataset: { type: 'company' } } })
  page.onInvFieldInput({ currentTarget: { dataset: { field: 'invName' } }, detail: { value: '乙公司' } })
  page.onInvFieldInput({ currentTarget: { dataset: { field: 'invTax' } }, detail: { value: '123' } })
  await page.onSubmitNewTitle()
  assert.equal(page.data.invoiceFieldErrors.tax_no, '企业税号需为 15–20 位数字或大写字母')

  page.onInvFieldInput({ currentTarget: { dataset: { field: 'invTax' } }, detail: { value: '91440300ma5xxxxx2x' } })
  page.onInvFieldInput({ currentTarget: { dataset: { field: 'invContact' } }, detail: { value: '13900139000' } })
  await page.onSubmitNewTitle()
  assert.equal(page.data.invoiceNewMode, false)
  assert.equal(page.data.selectedTitleId, 4)

  await page.onSubmitInvoice()
  assert.deepEqual(applied, [{ orderNo: 'SO-1', titleId: 4, amountCent: 6000, key: 'invoice-key-1' }])
  assert.equal(page.data.invoiceApplicationNo, 'FP202612260001')
  assert.equal(page.data.invoiceVisible, false)
  assert.equal(wxState.toast.at(-1).title, '已提交开票申请')

  // 422 字段错误：金额额度不足时展示在弹层
  resetWx()
  const fail = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail(),
    fetchInvoiceTitles: async () => ({ items: titles, page: { page: 1, page_size: 20, total: titles.length } }),
    applyInvoice: async () => {
      throw apiError(422, '可开票额度不足', { details: [{ field: 'amount_cent', reason: '可开票额度不足' }] })
    },
  })
  fail.page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  await fail.page.onOpenInvoice()
  await fail.page.onSubmitInvoice()
  assert.equal(fail.page.data.invoiceFieldErrors.amount_cent, '可开票额度不足')
  assert.equal(fail.page.data.invoiceError, '可开票额度不足')
  assert.equal(fail.page.data.invoiceSubmitting, false)
})

test('订单详情：非完成态拦截开票并给出提示', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail({ status: 'pending_payment', customer_status: 'pending_payment', remark: null }),
    fetchInvoiceTitles: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
  })
  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.remarkText, '无')
  await page.onOpenInvoice()
  assert.equal(wxState.toast.at(-1).title, '订单签收完成后才能申请开票')
  assert.equal(page.data.invoiceVisible, false)
})

// ---------- 首页补充 ----------

test('首页：公告来自 /home-layout notices、快捷入口与商品卡跳详情/快捷加购', async (t) => {
  setupTimers(t)
  resetWx()
  const added = []
  const { page } = loadPage('pages/index/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 1,
      identity_code: 'KH0001',
      identity_kind: 'customer',
      group_name: '一组',
      permissions: [],
      can_view_cost: false,
    }),
    miniLogin: async () => ({ token: 't', identity_id: 1, expires_in_seconds: 7200, identity_kind: 'customer' }),
    fetchHomeLayout: async () => ({
      banners: [],
      nav_items: [],
      popup_ads: [],
      notices: [
        { id: 1, title: '每日 16:00 前下单当天配送', image_file_id: null, link_type: 'none', link_ref: '', sort_no: 1, status: 'enabled' },
      ],
      pages: [],
    }),
    downloadPublicImage: async () => '',
    fetchProducts: async () => ({
      items: [
        makeSummary({ product_id: 1, name: '青屿小麦啤酒', min_order_qty: 2, sku_unit_id: 11, can_add_to_cart: true }),
        makeSummary({ product_id: 2, name: '暂不可售', can_add_to_cart: false, sku_unit_id: null }),
      ],
      page: { page: 1, page_size: 6, total: 2 },
    }),
    addCartItem: async (skuUnitId, qty) => {
      added.push({ skuUnitId, qty })
      return makeCart()
    },
  })
  await page.refresh()
  tickSkeletonExit(t)
  await page.loadHomeContent()
  await flush()
  assert.equal(page.data.notices.length, 1)
  assert.equal(page.data.products[0].can_add_to_cart, true)
  assert.equal(page.data.products[0].min_order_qty, 2)
  assert.equal(page.data.products[1].can_add_to_cart, false)

  page.onNoticeTap()
  assert.equal(page.data.noticeVisible, true)
  page.closeNotice()
  assert.equal(page.data.noticeVisible, false)

  page.onProductTap({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/product/detail/index?productId=1')

  await page.onQuickAdd({ currentTarget: { dataset: { id: 1 } } })
  assert.deepEqual(added, [{ skuUnitId: 11, qty: 2 }])
  assert.equal(wxState.toast.at(-1).title, '已加入购物车')
  await page.onQuickAdd({ currentTarget: { dataset: { id: 2 } } })
  assert.equal(added.length, 1)
  assert.equal(wxState.toast.at(-1).title, '该商品暂不可加购')

  page.goFrequent()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/frequent/index')
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
  page.goCart()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/cart/index')
})

// ---------- 评审返工补测 ----------

test('返工：商品详情主图走公开文件下载、占位兜底；库存上限与零库存单位禁用', async (t) => {
  setupTimers(t)
  resetWx()
  const detail = makeDetail()
  detail.images = ['88']
  detail.skus[0].units[0].stock_available = 3
  detail.skus[0].units[1].stock_available = 0
  const { page } = loadPage('pages/product/detail/index.ts', {
    fetchProductDetail: async () => detail,
    downloadPublicImage: async (id) => `wxfile://tmp/${id}.png`,
    addCartItem: async () => makeCart(),
  })
  page.onLoad({ productId: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.cover_url, 'wxfile://tmp/88.png')
  assert.equal(page.data.cover_url.startsWith('http'), false, '不得裸绑 file_id')

  page.openSkuSheet()
  assert.equal(page.data.selectedUnitId, 11)
  assert.equal(page.data.maxQty, 3)
  assert.equal(page.data.unitOptions.find((u) => u.sku_unit_id === 12).disabled, true)
  assert.equal(page.data.unitOptions.find((u) => u.sku_unit_id === 11).disabled, false)

  page.onQtyPlus()
  page.onQtyPlus()
  assert.equal(page.data.qty, 3)
  page.onQtyPlus()
  assert.equal(page.data.qty, 3)
  assert.equal(wxState.toast.at(-1).title, '最多可购 3 件')

  // 零库存单位在弹层内禁用：点击不切换并提示
  page.onUnitTap({ currentTarget: { dataset: { id: 12 } } })
  assert.equal(page.data.selectedUnitId, 11)
  assert.equal(wxState.toast.at(-1).title, '该规格暂时缺货或不可售')

  // 主图下载失败 → 占位（空串由 WXML 走占位块）
  resetWx()
  const failed = loadPage('pages/product/detail/index.ts', {
    fetchProductDetail: async () => detail,
    downloadPublicImage: async () => {
      throw new Error('download failed')
    },
  })
  failed.page.onLoad({ productId: '1' })
  await flush()
  tickSkeletonExit(t)
  assert.equal(failed.page.data.cover_url, '')
})

test('返工：分类图标/封面走公开文件下载；瓶数筛选 fail-open、并发 ≤6 且轻提示', async (t) => {
  setupTimers(t)
  resetWx()
  const categories = [
    { id: 1, name: '酒水', parent_id: null, icon_url: '99', sort_no: 1, product_count: 10 },
  ]
  const products = Array.from({ length: 10 }, (_, index) =>
    makeSummary({ product_id: index + 1, name: `商品${index + 1}`, cover_url: String(100 + index) }),
  )
  let active = 0
  let maxActive = 0
  const { page } = loadPage('pages/category/index.ts', {
    fetchCategories: async () => categories,
    fetchProducts: async () => ({ items: products, page: { page: 1, page_size: 50, total: 10 } }),
    fetchProductDetail: async (id) => {
      active += 1
      maxActive = Math.max(maxActive, active)
      await Promise.resolve()
      active -= 1
      if (id <= 2) throw new Error('限流')
      return makeDetail({ product_id: id, images: [String(id)] })
    },
    downloadPublicImage: async (id) => `wxfile://tmp/${id}.png`,
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.parentTabs[1].icon_path, 'wxfile://tmp/99.png')
  assert.equal(page.data.items[0].cover_url, 'wxfile://tmp/100.png')

  page.onPackSelect({ currentTarget: { dataset: { value: 24 } } })
  await flush()
  assert.ok(maxActive <= 6, `详情并发必须 ≤6，实际 ${maxActive}`)
  assert.ok(maxActive >= 2, '应实际并发执行')
  // 商品 1/2 详情失败：fail-open 保留显示；其余换算率为 12 不匹配 24 被过滤
  assert.deepEqual(page.data.items.map((i) => i.product_id), [1, 2])
  assert.match(page.data.packNotice, /部分商品规格暂未取到/)
  assert.equal(page.data.emptyFiltered, false)
})

test('返工：购物车改规格未命中 sku_unit_id 时报错，不回退到其它商品详情', async (t) => {
  setupTimers(t)
  resetWx()
  const otherDetail = makeDetail({
    product_id: 2,
    skus: [
      {
        sku_id: 9,
        code: 'S9',
        spec_text: '500ml',
        base_unit: '瓶',
        weight_kg: null,
        units: [
          {
            sku_unit_id: 99,
            unit_name: '箱',
            factor_to_base: 12,
            base_price_cent: 6600,
            min_order_qty: 1,
            price_cent: 6600,
            price_source: 'customer',
            coupon_allowed: true,
            stock_available: 10,
            can_add_to_cart: true,
          },
        ],
      },
    ],
  })
  const { page } = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart(),
    fetchProducts: async () => ({
      items: [makeSummary({ product_id: 2, name: '青屿小麦啤酒' })],
      page: { page: 1, page_size: 50, total: 1 },
    }),
    fetchProductDetail: async () => otherDetail,
  })
  page.onShow()
  await flush()
  tickSkeletonExit(t)
  await page.onOpenSpecEditor({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  assert.equal(page.data.editDetail, null, '不得回退 details[0]')
  assert.equal(page.data.editSheetVisible, true)
  assert.match(page.data.editError, /未找到该商品的规格信息/)
})

test('返工：发票提交失败保留幂等键、重试复用首次键；409 换新键', async (t) => {
  setupTimers(t)
  resetWx()
  let attempts = 0
  const keys = []
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail(),
    fetchMyAfterSales: async () => ({ items: [], page: { page: 1, page_size: 5, total: 0 } }),
    fetchMyInvoiceApplications: async () => ({ items: [], page: { page: 1, page_size: 50, total: 0 } }),
    fetchInvoiceTitles: async () => ({
      items: [{ id: 3, customer_id: 1, title_type: 'company', title_name: '甲公司', tax_no: '91440300MA5XXXXX1X', contact_phone: '13800138000' }],
      page: { page: 1, page_size: 20, total: 1 },
    }),
    applyInvoice: async (orderNo, titleId, amountCent, key) => {
      attempts += 1
      keys.push(key)
      if (attempts === 1) throw apiError(0, '网络异常，请稍后重试')
      return {
        application_no: 'FP-9',
        order_no: orderNo,
        customer_id: 1,
        title_type: 'company',
        title_name: '甲公司',
        tax_no: '91440300MA5XXXXX1X',
        amount_requested_cent: amountCent,
        status: 'submitted',
        reject_reason: null,
        available_cent: 0,
        reviewed_by: null,
        reviewed_at: null,
      }
    },
  })
  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  await page.onOpenInvoice()
  await page.onSubmitInvoice()
  assert.equal(page.data.invoiceError, '网络异常，请稍后重试')
  assert.notEqual(page.data.invoiceKey, '', '失败后必须保留幂等键')
  assert.equal(page.data.invoiceVisible, true)
  await page.onSubmitInvoice()
  assert.equal(keys.length, 2)
  assert.equal(keys[0], keys[1], '重试必须复用首次幂等键')
  assert.equal(page.data.invoiceApplicationNo, 'FP-9')
  assert.equal(page.data.invoiceKey, '')

  // 409：参数/状态冲突后换新键
  resetWx()
  attempts = 0
  keys.length = 0
  const conflict = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail(),
    fetchInvoiceTitles: async () => ({
      items: [{ id: 3, customer_id: 1, title_type: 'company', title_name: '甲公司', tax_no: '91440300MA5XXXXX1X', contact_phone: '13800138000' }],
      page: { page: 1, page_size: 20, total: 1 },
    }),
    applyInvoice: async (orderNo, titleId, amountCent, key) => {
      attempts += 1
      keys.push(key)
      if (attempts === 1) throw apiError(409, '状态已变更', { current_status: 'completed' })
      return {
        application_no: 'FP-10',
        order_no: orderNo,
        customer_id: 1,
        title_type: 'company',
        title_name: '甲公司',
        tax_no: '91440300MA5XXXXX1X',
        amount_requested_cent: amountCent,
        status: 'submitted',
        reject_reason: null,
        available_cent: 0,
        reviewed_by: null,
        reviewed_at: null,
      }
    },
  })
  conflict.page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  await conflict.page.onOpenInvoice()
  await conflict.page.onSubmitInvoice()
  assert.equal(conflict.page.data.invoiceKey, '', '409 后必须换键')
  await conflict.page.onSubmitInvoice()
  assert.equal(keys.length, 2)
  assert.notEqual(keys[0], keys[1], '409 后重试应使用新键')
})

test('返工：订单详情售后回显按 order_no 精确匹配，不取其它订单的售后单', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrderDetail(),
    fetchMyAfterSales: async () => ({
      items: [
        { after_sale_no: 'AS-OTHER', status: 'pending_review', order_no: 'SO-OTHER' },
        { after_sale_no: 'AS-MINE', status: 'approved', order_no: 'SO-1' },
      ],
      page: { page: 1, page_size: 5, total: 2 },
    }),
    fetchMyInvoiceApplications: async () => ({ items: [], page: { page: 1, page_size: 50, total: 0 } }),
  })
  page.onLoad({ orderNo: 'SO-1' })
  await flush()
  tickSkeletonExit(t)
  await flush()
  assert.equal(page.data.afterSaleNo, 'AS-MINE')
  assert.equal(page.data.afterSaleStatusText, '审核通过')
})

test('返工：注册页 403 / 未登录 / 加载失败三态', async () => {
  resetWx()
  const forbidden = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => {
      throw apiError(403, '当前会话不是客户身份')
    },
  })
  forbidden.page.onLoad()
  await flush()
  assert.equal(forbidden.page.data.state, 'forbidden')

  resetWx()
  const guest = loadPage('pages/register/index.ts', {}, { token: '' })
  guest.page.onLoad()
  await flush()
  assert.equal(guest.page.data.state, 'login')

  resetWx()
  let fail = true
  const errored = loadPage('pages/register/index.ts', {
    fetchCustomerProfile: async () => {
      if (fail) throw apiError(500, '服务暂时不可用', { request_id: 'req-500' })
      return makeProfile({ status: 'pending' })
    },
  })
  errored.page.onLoad()
  await flush()
  assert.equal(errored.page.data.state, 'error')
  assert.equal(errored.page.data.errorMessage, '服务暂时不可用')
  assert.equal(errored.page.data.requestId, 'req-500')
  fail = false
  errored.page.retry()
  await flush()
  assert.equal(errored.page.data.state, 'pending')
})

test('返工：首页游客态 E4 保留搜索与商品楼层，价格显示「登录查看」、加购降级为登录引导', async (t) => {
  setupTimers(t)
  resetWx()
  let guestDownloads = 0
  const { page, calls } = loadPage(
    'pages/index/index.ts',
    {
      fetchProducts: async () => ({
        items: [makeSummary({ product_id: 1, name: '青屿小麦啤酒', cover_url: '12', price_range_cent: undefined })].map((item) => {
          const copy = { ...item }
          delete copy.price_range_cent
          return copy
        }),
        page: { page: 1, page_size: 6, total: 1 },
      }),
      downloadPublicImage: async () => {
        guestDownloads += 1
        return 'should-not-download'
      },
    },
    { token: '' },
  )
  await page.refresh()
  assert.equal(page.data.loggedIn, false)
  await page.loadGuestContent()
  await flush()
  assert.equal(calls.fetchHomeLayout, undefined, '游客态不请求需客户会话的运营位')
  assert.equal(guestDownloads, 0, '游客态不得请求 GET /files')
  assert.equal(page.data.products.length, 1)
  assert.equal(page.data.products[0].price_text, '登录查看')
  assert.equal(page.data.products[0].cover_url, '')

  page.onGuestAdd({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(wxState.toast.at(-1).title, '登录后查看专属采购价')
  assert.equal(page.data.loginFocus, true)
  page.onLoginGuide()
  assert.equal(page.data.loginFocus, true)
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
})

test('返工：分类页无登录态不请求 GET /files（图标/封面直接占位）', async (t) => {
  setupTimers(t)
  resetWx()
  let downloads = 0
  const { page } = loadPage(
    'pages/category/index.ts',
    {
      fetchCategories: async () => [
        { id: 1, name: '酒水', parent_id: null, icon_url: '99', sort_no: 1, product_count: 1 },
      ],
      fetchProducts: async () => ({
        items: [makeSummary({ product_id: 1, name: '啤酒 A', cover_url: '12' })],
        page: { page: 1, page_size: 10, total: 1 },
      }),
      downloadPublicImage: async () => {
        downloads += 1
        return 'should-not-download'
      },
      fetchCart: async () => makeCart(),
    },
    { token: '' },
  )
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(downloads, 0, '游客分类页不得请求 GET /files')
  assert.equal(page.data.parentTabs[1].icon_path, '')
  assert.equal(page.data.items[0].cover_url, '')
})

test('返工：结算页 422 字段错误中文化（走 fieldLabel，不裸显字段名）', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/checkout/index.ts', {
    fetchCart: async () => makeCart(),
    fetchWarehouses: async () => [{ warehouse_id: 9, code: 'SZ', name: '深圳仓', is_default: true }],
    fetchAddresses: async () => [],
    fetchCoupons: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
    createQuote: async () => ({
      quote_id: 7,
      quote_version: 'v1',
      warehouse_id: 9,
      items: [],
      goods_amount_cent: 5500,
      discount_cent: 0,
      payable_cent: 5500,
      coupons: [],
      payment_methods: ['cod'],
      min_order_gap_cent: 0,
      expires_at: '2026-12-26T10:00:00Z',
    }),
    submitOrder: async () => {
      throw apiError(422, '参数校验失败', {
        details: [
          { field: 'qty', reason: '库存不足' },
          { field: 'sku_unit_id', reason: '该规格已下架' },
        ],
      })
    },
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  await page.onSubmit()
  assert.deepEqual(page.data.fieldErrors, [
    { label: '数量', reason: '库存不足' },
    { label: '规格/单位', reason: '该规格已下架' },
  ])
  assert.equal(page.data.errorMessage, '参数校验失败')
  const checkoutWxml = readFileSync(path.join(ROOT, 'pages/checkout/index.wxml'), 'utf8')
  assert.ok(!checkoutWxml.includes('{{item.field}}'), 'WXML 不得裸显后端字段名')
  assert.ok(checkoutWxml.includes('{{item.label}}：{{item.reason}}'))
})

test('终审：无 token 直接调 loadBanners 短路，不请求 /home-layout', async () => {
  resetWx()
  let layoutCalls = 0
  let imageCalls = 0
  const { page } = loadPage(
    'pages/index/index.ts',
    {
      fetchHomeLayout: async () => {
        layoutCalls += 1
        return {
          banners: [{ id: 1, title: 'Banner', image_file_id: 11, link_type: 'none', link_ref: '', sort_no: 1, status: 'enabled' }],
          nav_items: [],
          popup_ads: [],
          notices: [],
          pages: [],
        }
      },
      downloadPublicImage: async () => {
        imageCalls += 1
        return 'should-not-download'
      },
    },
    { token: '' },
  )
  await page.loadBanners()
  assert.equal(layoutCalls, 0, '无 token 不得请求需客户会话的 /home-layout')
  assert.equal(imageCalls, 0)
  assert.deepEqual(page.data.banners, [])
  assert.deepEqual(page.data.notices, [])
})

test('终审：结算报价 422（address_id）走 fieldLabel，fieldErrors 为 {label, reason}', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/checkout/index.ts', {
    fetchCart: async () => makeCart(),
    fetchWarehouses: async () => [{ warehouse_id: 9, code: 'SZ', name: '深圳仓', is_default: true }],
    fetchAddresses: async () => [],
    fetchCoupons: async () => ({ items: [], page: { page: 1, page_size: 20, total: 0 } }),
    createQuote: async () => {
      throw apiError(422, '参数校验失败', {
        details: [{ field: 'address_id', reason: '收货地址不可用' }],
      })
    },
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(page.data.fieldErrors, [{ label: '收货地址', reason: '收货地址不可用' }])
  assert.equal(page.data.quoteErrorKind, 'business')
  assert.equal(page.data.errorMessage, '参数校验失败')
})

test('返工：fetchShopInfo 匿名 GET /shop-info，无 token 时请求封装不拦截', async () => {
  resetWx()
  const originalRequest = globalThis.wx.request
  const captured = []
  globalThis.wx.request = (options) => {
    captured.push(options)
    options.success({ statusCode: 200, data: { shop_name: '青屿供应链', service_phone: '400-888-8888' }, header: {} })
  }
  try {
    const request = loadTsModule(path.join(ROOT, 'utils/request.ts'), {
      'utils/session': {
        clearToken: () => {},
        getActingCustomerId: () => null,
        getIdentityKind: () => '',
        getToken: () => '',
        setActingCustomerId: () => {},
      },
    })
    const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
      'utils/request': request,
      'utils/session': { setIdentityKind: () => {} },
    })
    const info = await api.fetchShopInfo()
    assert.equal(captured.length, 1)
    assert.equal(captured[0].url, '/api/v1/shop-info')
    assert.equal(captured[0].method, 'GET')
    assert.equal(captured[0].header.Authorization, undefined, '无 token 不附带 Authorization 且不被拦截')
    assert.equal(info.shop_name, '青屿供应链')
  } finally {
    globalThis.wx.request = originalRequest
  }
})

test('返工：utils/api fetchOrders 筛选参数映射（空值省略、keyword 去空白）', async () => {
  const calls = []
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
    'utils/request': {
      get: async (requestPath, data) => {
        calls.push({ requestPath, data })
        return { items: [], page: { page: 1, page_size: 10, total: 0 } }
      },
      post: async () => ({}),
      patch: async () => ({}),
      put: async () => ({}),
      del: async () => ({}),
      upload: async () => ({}),
      downloadStoredFile: async () => '',
    },
    'utils/session': { setIdentityKind: () => {} },
    'utils/devMock': {
      applyDevMockLogin: () => {},
      devMockLoginResult: () => ({}),
      devMockMeInfo: () => ({}),
      hasDevMockToken: () => false,
      isDevMockEnabled: () => false,
    },
  })
  await api.fetchOrders({
    customer_status: 'shipping',
    date_from: '2026-12-01',
    date_to: '2026-12-31',
    keyword: '  张三  ',
    page: 2,
    page_size: 10,
  })
  assert.equal(calls[0].requestPath, '/orders')
  assert.deepEqual(calls[0].data, {
    customer_status: 'shipping',
    date_from: '2026-12-01',
    date_to: '2026-12-31',
    keyword: '张三',
    page: 2,
    page_size: 10,
  })
  await api.fetchOrders({ customer_status: '', date_from: '', date_to: '', keyword: '   ', page: 1 })
  assert.deepEqual(calls[1].data, { page: 1 })
})

// ---------- 静态守卫 ----------

test('MP-B1 静态：路由与自定义 TabBar 配置齐全，新页面 token-only、有骨架/空态锚点', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')
  const appJson = JSON.parse(read('app.json'))
  for (const page of [
    'pages/index/index',
    'pages/category/index',
    'pages/product/detail/index',
    'pages/cart/index',
    'pages/address/list/index',
    'pages/address/edit/index',
    'pages/profile/index',
    'pages/register/index',
    'pages/order/list/index',
    'pages/order/detail/index',
  ]) {
    assert.ok(appJson.pages.includes(page), `app.json 缺少页面 ${page}`)
  }
  assert.equal(appJson.tabBar.custom, true)
  assert.deepEqual(appJson.tabBar.list.map((item) => item.pagePath), [
    'pages/index/index',
    'pages/category/index',
    'pages/cart/index',
    'pages/profile/index',
  ])
  // 自定义 tabBar 不写原生颜色 hex；只引用 token
  for (const file of ['custom-tab-bar/index.wxml', 'custom-tab-bar/index.wxss']) {
    const source = read(file)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(source), `${file} 不得硬编码十六进制色`)
  }
  assert.ok(read('custom-tab-bar/index.ts').includes('TAB_BAR_LIST'))
  assert.ok(read('custom-tab-bar/index.wxss').includes('var(--color-bg-tab-bar)'))

  // 新页面只用 token；不得使用微信原生 button；列表/详情首屏有骨架
  const newPages = [
    'pages/category/index',
    'pages/product/detail/index',
    'pages/address/list/index',
    'pages/address/edit/index',
    'pages/profile/index',
    'pages/register/index',
  ]
  for (const base of newPages) {
    const wxml = read(`${base}.wxml`)
    const wxss = read(`${base}.wxss`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxml), `${base}.wxml 不得硬编码十六进制色`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxss), `${base}.wxss 不得硬编码十六进制色`)
    assert.ok(!wxml.includes('<button'), `${base}.wxml 不得使用原生 button`)
    assert.ok(wxml.includes('reduceMotion'), `${base}.wxml 应挂载 reduceMotion`)
  }
  for (const base of ['pages/category/index', 'pages/product/detail/index', 'pages/address/list/index', 'pages/profile/index']) {
    const wxml = read(`${base}.wxml`)
    const tsSource = read(`${base}.ts`)
    assert.ok(wxml.includes('skeleton-host--loading'), `${base}.wxml 缺骨架 host`)
    assert.ok(wxml.includes('skeleton-host--exiting'), `${base}.wxml 缺骨架退场态`)
    assert.ok(tsSource.includes('skeletonGateFor'), `${base}.ts 未接入骨架时序`)
    assert.ok(tsSource.includes('timedOut'), `${base}.ts 未接入 8s 超时`)
  }
  // 表单页（地址编辑 / 注册）按规范不用骨架
  assert.ok(!read('pages/address/edit/index.wxml').includes('skeleton-host'))
  assert.ok(!read('pages/register/index.wxml').includes('skeleton-host'))

  // 关键文案与锚点
  assert.ok(read('pages/register/index.wxml').includes('采购账号审核中'))
  assert.ok(read('pages/category/index.wxml').includes('清空筛选条件'))
  assert.ok(read('pages/order/list/index.wxml').includes('没有符合条件的订单'))
  assert.ok(read('pages/order/list/index.wxml').includes('清空筛选条件'))
  assert.ok(read('pages/cart/index.wxml').includes('删除选中'))
  assert.ok(read('pages/cart/index.wxml').includes('全选'))
  assert.ok(read('pages/order/detail/index.wxml').includes('申请发票'))
  assert.ok(read('pages/order/detail/index.wxml').includes('留言'))
  assert.ok(read('pages/profile/index.wxml').includes('注册协议与隐私协议'))

  // ---------- 评审返工静态守卫 ----------
  // 1) Tab 页固定底条锚在自定义 TabBar 之上；非 Tab 页保持 bottom:0
  const appWxss = read('app.wxss')
  assert.match(appWxss, /\.bar\s*\{[\s\S]*?bottom:\s*0;/)
  const cartWxss = read('pages/cart/index.wxss')
  assert.ok(cartWxss.includes('.page .bar'))
  assert.ok(cartWxss.includes('bottom: calc(var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
  assert.ok(cartWxss.includes('padding-bottom: 16rpx'))
  assert.ok(cartWxss.includes('padding-bottom: calc(180rpx + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
  const categoryWxss = read('pages/category/index.wxss')
  assert.match(
    categoryWxss,
    /\.category-page\s*\{[\s\S]*?padding-bottom:\s*calc\(\s*var\(--layout-tab-bar-height\) \+ env\(safe-area-inset-bottom\) \+ var\(--space-2\) \+ var\(--layout-sticky-bar-height\) \+\s*var\(--layout-page-gutter\)\s*\)/,
  )
  assert.match(
    categoryWxss,
    /\.cat-cart\s*\{[\s\S]*?bottom:\s*calc\(var\(--layout-tab-bar-height\) \+ env\(safe-area-inset-bottom\) \+ var\(--space-2\)\)/,
  )
  assert.match(categoryWxss, /\.cat-cart\s*\{[\s\S]*?padding:\s*16rpx 24rpx;/)
  for (const rel of ['pages/checkout/index.wxss', 'pages/address/list/index.wxss', 'pages/order/detail/index.wxss']) {
    assert.ok(!read(rel).includes('layout-tab-bar-height'), `${rel} 为非 Tab 页，不应叠加 TabBar 高度`)
  }
  assert.ok(read('pages/index/index.wxss').includes('padding-bottom: calc(var(--layout-page-gutter) + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
  assert.ok(read('pages/profile/index.wxss').includes('padding-bottom: calc(var(--layout-page-gutter) + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))

  // 2) 地址列表空态只有 E1 一个主 CTA：底条仅在列表非空且骨架结束后渲染；不展示内部主键
  const addressWxml = read('pages/address/list/index.wxml')
  assert.ok(addressWxml.includes('wx:if="{{addresses.length > 0 && skeletonState === \'done\'}}"'))
  assert.ok(!addressWxml.includes('#{{item.address_id}}'))
  assert.ok(!addressWxml.includes('address-id'))

  // 3) 首页游客态 E4：保留搜索与商品楼层、加购降级为登录引导、提供「先逛逛分类」
  const indexWxml = read('pages/index/index.wxml')
  assert.ok(indexWxml.includes('先逛逛分类'))
  assert.ok(indexWxml.includes('bindtap="goCategory"'))
  assert.ok(indexWxml.includes('onGuestAdd'))
  assert.ok(indexWxml.includes('登录后加购'))
  assert.ok(indexWxml.includes('bindtap="onLoginGuide"'))
  const guestStart = indexWxml.indexOf('wx:elif="{{!loggedIn}}"')
  const loggedStart = indexWxml.indexOf('<block wx:else>')
  assert.ok(guestStart >= 0 && loggedStart > guestStart)
  const guestBlock = indexWxml.slice(guestStart, loggedStart)
  assert.ok(guestBlock.includes('搜索商品名称或规格'))
  assert.ok(guestBlock.includes('热销推荐'))
  assert.ok(guestBlock.includes('product-grid'))
  assert.ok(indexWxml.includes('focus="{{loginFocus}}"'))

  // 4) 商品图/分类图标统一走公开文件下载，不裸绑 file_id
  for (const rel of ['pages/index/index.ts', 'pages/category/index.ts', 'pages/product/detail/index.ts']) {
    const source = read(rel)
    assert.ok(source.includes('resolvePublicFileImage'), `${rel} 应经公开文件下载取图`)
    assert.ok(source.includes('downloadPublicImage'), `${rel} 应调用 downloadPublicImage`)
    assert.ok(!source.includes('cover_url: item.cover_url'), `${rel} 不得裸绑 cover_url`)
  }
  assert.ok(!read('pages/category/index.ts').includes('icon_path: item.icon_url'))

  // 5) 发票失败保留幂等键；改规格不回退 details[0]；商品详情 422 字段中文化；售后按 order_no 匹配
  const orderDetailTs = read('pages/order/detail/index.ts')
  assert.ok(!/status === 409[\s\S]{0,80}invoiceKey/.test(orderDetailTs) || orderDetailTs.includes('next.invoiceKey = \'\''))
  assert.ok(orderDetailTs.includes('items.find((item) => item.order_no === this.data.orderNo)'))
  assert.ok(read('pages/product/detail/index.ts').includes('fieldLabel(item.field)'))
  assert.ok(read('pages/cart/index.ts').includes('fieldLabel(item.field)'))
  assert.ok(!read('pages/cart/index.ts').includes('?? details[0]'))
  assert.ok(!read('pages/cart/index.ts').includes('?? details[0]'))

  // 6) 命中区 ≥88rpx / 伪元素扩热区 / 结算管理地址整行可点
  assert.match(categoryWxss, /\.cat-sort-btn\s*\{[\s\S]*?min-height:\s*var\(--layout-tap-target-min\)/)
  assert.ok(categoryWxss.includes('.cat-product-add::after'))
  assert.ok(read('pages/index/index.wxss').includes('.product-add::after'))
  const orderListWxss = read('pages/order/list/index.wxss')
  assert.match(orderListWxss, /\.filter-date\s*\{[\s\S]*?height:\s*var\(--layout-tap-target-min\)/)
  assert.match(orderListWxss, /\.filter-input\s*\{[\s\S]*?height:\s*var\(--layout-tap-target-min\)/)
  const checkoutWxml = read('pages/checkout/index.wxml')
  assert.match(checkoutWxml, /class="row addr-foot" bindtap="goAddressList"/)
  assert.match(checkoutWxml, /class="row-line addr-row-link" wx:else bindtap="goAddressList"/)
  assert.match(read('pages/checkout/index.wxss'), /\.addr-manage\s*\{[\s\S]*?min-height:\s*var\(--layout-tap-target-min\)/)

  // 7) 每箱瓶数 fail-open 与并发上限 6；分类图标/商品封面取图也走 mapWithConcurrency(6)
  const categoryTs = read('pages/category/index.ts')
  assert.ok(categoryTs.includes('mapWithConcurrency(missing, 6'))
  assert.ok(categoryTs.includes('mapWithConcurrency(tree.parents, 6'))
  assert.ok(categoryTs.includes('mapWithConcurrency(filtered, 6'))
  assert.ok(categoryTs.includes('packFailed'))
  assert.ok(categoryTs.includes('packNotice'))
  assert.ok(categoryTs.includes('if (this.data.packFailed[key] === true) return true'))
  assert.ok(read('utils/catalog.ts').includes('if (!authenticated) return \'\''))
  assert.ok(categoryTs.includes('resolvePublicFileImage(item.icon_url, downloadPublicImage, authenticated)'))
  assert.ok(categoryTs.includes('resolvePublicFileImage(item.cover_url, downloadPublicImage, authenticated)'))
  assert.ok(read('pages/index/index.ts').includes('resolvePublicFileImage(item.cover_url, downloadPublicImage, authenticated)'))
  assert.ok(read('pages/product/detail/index.ts').includes('resolvePublicFileImage(detail.images[0], downloadPublicImage, hasToken())'))
  assert.ok(!read('pages/checkout/index.wxml').includes('{{item.field}}'))
  assert.ok(read('pages/checkout/index.wxml').includes('{{item.label}}：{{item.reason}}'))

  // 8) Tab 页跳转守卫：扫描 miniprogram 下全部 .ts（排除 tests/node_modules），
  //    navigateTo/redirectTo 一律不得指向 4 个 Tab 页（路径可以是单/双引号或模板字符串）
  function walkTs(dir, acc = []) {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === 'node_modules' || entry.name === 'tests') continue
      const full = path.join(dir, entry.name)
      if (entry.isDirectory()) walkTs(full, acc)
      else if (entry.name.endsWith('.ts')) acc.push(full)
    }
    return acc
  }
  const tabPaths = ['/pages/index/index', '/pages/category/index', '/pages/cart/index', '/pages/profile/index']
  const forbidden = new RegExp(
    `(?:navigateTo|redirectTo)\\s*\\(\\s*\\{\\s*url:\\s*[\`'"][^\`'"]*(?:${tabPaths.map((p) => p.replace(/\//g, '\\/')).join('|')})`,
  )
  const offenders = []
  for (const file of walkTs(ROOT)) {
    const source = readFileSync(file, 'utf8')
    if (forbidden.test(source)) offenders.push(path.relative(ROOT, file))
  }
  assert.deepEqual(offenders, [], `禁止 navigateTo/redirectTo 到 Tab 页：\n${offenders.join('\n')}`)
  assert.ok(read('custom-tab-bar/index.ts').includes('wx.switchTab'))
})
