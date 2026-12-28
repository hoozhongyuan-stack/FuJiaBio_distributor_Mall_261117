/**
 * V2-B-05 常购清单（MP-P10）与 V2-B-06 精选专题 product_grid（MP-P09）断言：
 * - API 映射：`GET /customers/me/frequent-products` 分页参数、`GET /products?ids=` 批量模式；
 * - 常购清单页面：游客零请求 E4、骨架（页头/统计/加购钮同构）/成功（价格可见/不可见
 *   「审核通过后查看」）、E1 空态、E3 403、E6/E7、8s 超时、分页加载更多与状态复位、
 *   加购与购物车角标、onShow 刷新购物车态；
 * - 首页入口从 Toast 改为跳转 `/pages/frequent/index`；
 * - 微页面 product_grid：`ref_ids` 去重保序批量解析、不存在/下架项省略不占位、
 *   窄屏列数兜底（3–6/缺失/越界降为 2 列，1 列保留）、无图占位、空配置占位、
 *   点击跳详情与快捷加购（无看价权限加购置灰）；
 * - 静态守卫：路由注册、token-only、无原生 button、无「暂无」、骨架/空态锚点。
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

// ---------- wx 桩 ----------

const wxState = {
  toast: [],
  navigateTo: [],
  switchTab: [],
  reLaunch: [],
  clipboard: [],
  stopPullDown: 0,
  storage: new Map(),
}

function resetWx() {
  wxState.toast = []
  wxState.navigateTo = []
  wxState.switchTab = []
  wxState.reLaunch = []
  wxState.clipboard = []
  wxState.stopPullDown = 0
  wxState.storage = new Map()
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  navigateTo: (options) => wxState.navigateTo.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown += 1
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

async function flush(rounds = 60) {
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
  const stub = {
    getToken: () => state.token,
    setToken: (token) => {
      state.token = token
    },
    hasToken: () => state.token !== '',
    clearToken: () => {
      state.token = ''
    },
    clearRealToken: () => {},
    clearDevMockToken: () => {},
    getDevMockToken: () => '',
    setDevMockToken: () => {},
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
    readScopedCache: () => null,
    writeScopedCache: () => {},
    clearActingScope: () => {},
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

function apiError(status, message, requestId = 'req-1') {
  const error = new Error(message)
  error.status = status
  error.request_id = requestId
  return error
}

function makeFrequent(overrides = {}) {
  return {
    product_id: 11,
    sku_id: 101,
    sku_unit_id: 1001,
    name: '青屿小麦啤酒',
    spec_text: '330ml×12',
    unit_name: '箱',
    cover_key: '501',
    min_order_qty: 2,
    order_count: 3,
    total_qty: 6,
    last_unit_price_cent: 4900,
    last_ordered_at: '2026-12-20T02:00:00Z',
    ...overrides,
  }
}

function makeCart(qty = 4) {
  return {
    cart_id: 1,
    acting_customer_id: null,
    price_visible: true,
    goods_amount_cent: 12000,
    items: [
      {
        item_id: 1,
        sku_unit_id: 1001,
        product_name: '青屿小麦啤酒',
        spec_text: '330ml×12',
        unit_name: '箱',
        factor_to_base: 12,
        qty,
        unit_price_cent: 4900,
        price_source: 'base',
        line_amount_cent: 4900 * qty,
        min_order_met: true,
        invalid_reason: null,
      },
    ],
  }
}

// ---------- API 映射 ----------

test('V2-B-05/06 API：常购清单分页参数与 /products?ids= 批量参数映射', async () => {
  const calls = []
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
    'utils/request': {
      get: async (requestPath, data) => {
        calls.push({ path: requestPath, data })
        return { items: [], page: { page: 1, page_size: 10, total: 0 }, window_days: 365 }
      },
      post: async () => ({}),
      put: async () => ({}),
      patch: async () => ({}),
      del: async () => ({}),
      upload: async () => ({}),
      downloadStoredFile: async () => '',
    },
    'utils/session': { setIdentityKind: () => {} },
  })

  await api.fetchFrequentProducts()
  await api.fetchFrequentProducts({ page: 2, page_size: 10 })
  await api.fetchProducts({ ids: [3, 1, 2] })
  await api.fetchProducts({ ids: [8], keyword: '忽略', category_id: 9, page: 2, page_size: 5 })
  await api.fetchProducts({ keyword: '水', page: 1, page_size: 6 })

  assert.deepEqual(calls[0], { path: '/customers/me/frequent-products', data: {} })
  assert.deepEqual(calls[1], { path: '/customers/me/frequent-products', data: { page: 2, page_size: 10 } })
  assert.deepEqual(calls[2], { path: '/products', data: { ids: '3,1,2' } })
  assert.deepEqual(calls[3], { path: '/products', data: { ids: '8' } }, 'ids 模式不拼接其他筛选/分页')
  assert.deepEqual(calls[4], { path: '/products', data: { keyword: '水', page: 1, page_size: 6 } })
})

// ---------- V2-B-05 常购清单页面 ----------

test('V2-B-05 常购清单：游客态零请求，展示登录出口', () => {
  resetWx()
  let called = 0
  const { page } = loadPage(
    'pages/frequent/index.ts',
    {
      fetchFrequentProducts: async () => {
        called += 1
        return { items: [], page: { page: 1, page_size: 10, total: 0 }, window_days: 365 }
      },
      downloadPublicImage: async () => '',
    },
    { token: '' },
  )
  page.onLoad()
  assert.equal(called, 0, '无 token 不得请求常购清单')
  assert.equal(page.data.guest, true)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.skeletonState, 'done')
  page.goLogin()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
  const wxml = read('pages/frequent/index.wxml')
  assert.ok(wxml.includes('登录后查看常购清单'))
  assert.ok(wxml.includes('bindtap="goLogin">立即登录'))
})

test('V2-B-05 常购清单：首屏骨架、价格可见/不可见（审核通过后查看）、图片换链、跳详情与加购', async (t) => {
  setupTimers(t)
  resetWx()
  const calls = []
  const added = []
  const { page } = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async (query) => {
      calls.push(query)
      return {
        items: [
          makeFrequent(),
          makeFrequent({
            product_id: 12,
            sku_unit_id: 1002,
            name: '审批中商品',
            cover_key: null,
            last_unit_price_cent: null,
            order_count: 1,
            total_qty: 1,
          }),
        ],
        page: { page: 1, page_size: 10, total: 2 },
        window_days: 365,
      }
    },
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
    addCartItem: async (skuUnitId, qty) => {
      added.push({ skuUnitId, qty })
      return makeCart(qty)
    },
    fetchCart: async () => makeCart(2),
  })
  page.onLoad()
  assert.ok(page.data.skeletonState !== 'done', '首屏应进入骨架')
  await flush()
  tickSkeletonExit(t)
  assert.deepEqual(calls, [{ page: 1, page_size: 10 }])
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.total, 2)
  assert.equal(page.data.windowDays, 365)
  assert.equal(page.data.finished, true)

  const [visible, hidden] = page.data.items
  assert.equal(visible.cover_url, 'wxfile://tmp/501.png')
  assert.equal(visible.price_text, '¥49.00')
  assert.equal(visible.price_visible, true)
  assert.equal(visible.last_ordered_text, '2026-12-20')
  assert.equal(hidden.cover_url, '')
  assert.equal(hidden.price_text, '审核通过后查看')
  assert.equal(hidden.price_visible, false)
  assert.equal(hidden.can_add_to_cart, true)

  page.onProductTap({ currentTarget: { dataset: { id: 11 } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/product/detail/index?productId=11')

  await page.onAdd({ currentTarget: { dataset: { skuUnitId: 1001 } } })
  assert.deepEqual(added, [{ skuUnitId: 1001, qty: 2 }])
  assert.equal(wxState.toast.at(-1).title, '已加入购物车')
  assert.equal(page.data.cartCount, 2)
  assert.equal(wxState.storage.get('b2b_cart_badge_count'), 2, '加购后联动购物车角标')

  // 不存在的 sku_unit_id 不发加购请求
  await page.onAdd({ currentTarget: { dataset: { skuUnitId: 9999 } } })
  assert.equal(added.length, 1)
})

test('V2-B-05 常购清单：onShow 刷新购物车态；E1 空态单 CTA「去下单」；E3 403', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => ({
      items: [],
      page: { page: 1, page_size: 10, total: 0 },
      window_days: 365,
    }),
    fetchCart: async () => makeCart(5),
  })
  page.onShow()
  await flush()
  assert.equal(page.data.cartCount, 5)
  assert.equal(wxState.storage.get('b2b_cart_badge_count'), 5)

  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 0)
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')

  const wxml = read('pages/frequent/index.wxml')
  assert.ok(wxml.includes('还没有常购商品'))
  assert.ok(wxml.includes('bindtap="goCategory">去下单'))

  resetWx()
  const forbidden = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      throw apiError(403, '仅客户可访问')
    },
    downloadPublicImage: async () => '',
    fetchCart: async () => makeCart(0),
  })
  forbidden.page.onLoad()
  await flush()
  assert.equal(forbidden.page.data.forbidden, true)
  assert.equal(forbidden.page.data.loaded, false)
  assert.equal(forbidden.page.data.skeletonState, 'done')
  forbidden.page.goHome()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
  assert.ok(wxml.includes('当前身份不能查看常购清单'))
})

test('V2-B-05 常购清单：E6 失败/8s 超时重试、E7 断网，已有列表静默刷新失败保留内容', async (t) => {
  setupTimers(t)
  resetWx()
  let attempt = 0
  const { page } = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      attempt += 1
      if (attempt === 1) throw apiError(500, '服务暂时不可用', 'req-500')
      return {
        items: [makeFrequent()],
        page: { page: 1, page_size: 10, total: 1 },
        window_days: 365,
      }
    },
    downloadPublicImage: async () => '',
  })
  page.onLoad()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorKind, 'failed')
  assert.equal(page.data.errorMessage, '服务暂时不可用')
  assert.equal(page.data.requestId, 'req-500')
  assert.equal(page.data.skeletonState, 'done')

  page.retry()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.errorMessage, '')

  // 已有列表时刷新失败：保留内容 + 顶部提示条
  const second = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      throw apiError(500, '刷新失败', 'req-2')
    },
    downloadPublicImage: async () => '',
  })
  await second.page.load()
  await flush()
  tickSkeletonExit(t)
  // 首次失败走 E6；再切到已加载后失败场景由下方独立页验证
  assert.equal(second.page.data.loaded, false)

  // 已加载后刷新失败
  resetWx()
  let loads = 0
  const cached = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      loads += 1
      if (loads === 1) {
        return { items: [makeFrequent()], page: { page: 1, page_size: 10, total: 1 }, window_days: 365 }
      }
      throw apiError(500, '刷新失败', 'req-3')
    },
    downloadPublicImage: async () => '',
  })
  cached.page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(cached.page.data.loaded, true)
  await cached.page.load()
  await flush()
  assert.equal(cached.page.data.loaded, true)
  assert.equal(cached.page.data.items.length, 1, '静默刷新失败不得清空列表')
  assert.equal(cached.page.data.errorMessage, '刷新失败')
  assert.equal(cached.page.data.requestId, 'req-3')

  // E7 断网
  resetWx()
  const offline = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      throw apiError(0, '网络异常，请稍后重试')
    },
    downloadPublicImage: async () => '',
  })
  offline.page.onLoad()
  await flush()
  assert.equal(offline.page.data.errorKind, 'offline')
  assert.equal(offline.page.data.loaded, false)
  assert.equal(offline.page.data.skeletonState, 'done')
  const wxml = read('pages/frequent/index.wxml')
  assert.ok(wxml.includes('网络已断开'))
  assert.ok(wxml.includes('内容没加载出来'))

  // 8s 超时切 E6
  resetWx()
  let resolveHang
  const hanging = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: () => new Promise((resolve) => { resolveHang = resolve }),
    downloadPublicImage: async () => '',
  })
  hanging.page.onLoad()
  await flush(5)
  t.mock.timers.tick(8000)
  await flush(5)
  assert.equal(hanging.page.data.timedOut, true)
  assert.equal(hanging.page.data.loading, false)
  assert.equal(resolveHang !== undefined, true)
})

test('V2-B-05 常购清单：分页加载更多、去重、结束态与加载失败提示', async (t) => {
  setupTimers(t)
  resetWx()
  const pages = []
  const { page } = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async (query) => {
      pages.push(query.page)
      if (query.page === 1) {
        return {
          items: [
            makeFrequent({ sku_unit_id: 1 }),
            makeFrequent({ sku_unit_id: 2 }),
          ],
          page: { page: 1, page_size: 10, total: 3 },
          window_days: 365,
        }
      }
      return {
        items: [
          makeFrequent({ sku_unit_id: 2 }),
          makeFrequent({ sku_unit_id: 3 }),
        ],
        page: { page: 2, page_size: 10, total: 3 },
        window_days: 365,
      }
    },
    downloadPublicImage: async () => '',
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.finished, false)
  page.onReachBottom()
  await flush()
  assert.deepEqual(pages, [1, 2])
  assert.deepEqual(page.data.items.map((item) => item.sku_unit_id), [1, 2, 3], '重复行去重')
  assert.equal(page.data.page, 2)
  assert.equal(page.data.finished, true)
  assert.equal(page.data.loadingMore, false)

  // 已结束再触底不再请求
  page.onReachBottom()
  await flush()
  assert.deepEqual(pages, [1, 2])
})

test('V2-B-05 常购清单：分页状态复位（刷新回第 1 页、覆盖在途加载更多、首屏失败复位游标）', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'unfinished'
  let releasePage2 = null
  const calls = []
  const { page } = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async (query) => {
      calls.push(query.page)
      if (query.page === 2) {
        if (mode === 'deferred') {
          return new Promise((resolve) => {
            releasePage2 = () =>
              resolve({
                items: [makeFrequent({ sku_unit_id: 9 })],
                page: { page: 2, page_size: 10, total: 3 },
                window_days: 365,
              })
          })
        }
        return {
          items: [makeFrequent({ sku_unit_id: 3 })],
          page: { page: 2, page_size: 10, total: 3 },
          window_days: 365,
        }
      }
      if (mode === 'refreshed') {
        return {
          items: [makeFrequent({ sku_unit_id: 20 }), makeFrequent({ sku_unit_id: 21 })],
          page: { page: 1, page_size: 10, total: 2 },
          window_days: 365,
        }
      }
      return {
        items: [makeFrequent({ sku_unit_id: 1 }), makeFrequent({ sku_unit_id: 2 })],
        page: { page: 1, page_size: 10, total: 3 },
        window_days: 365,
      }
    },
    downloadPublicImage: async () => '',
  })
  page.onLoad()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.finished, false)

  // 加载更多在途时刷新：旧响应被忽略，分页游标/结束态/loadingMore 复位
  mode = 'deferred'
  page.onReachBottom()
  await flush(5)
  assert.equal(page.data.loadingMore, true)
  mode = 'refreshed'
  await page.load()
  await flush()
  assert.equal(page.data.page, 1, '刷新成功回到第 1 页')
  assert.equal(page.data.total, 2)
  assert.equal(page.data.finished, true)
  assert.equal(page.data.loadingMore, false, '刷新复位 loadingMore')
  assert.deepEqual(page.data.items.map((item) => item.sku_unit_id), [20, 21])
  assert.equal(releasePage2 !== null, true)
  releasePage2()
  await flush()
  assert.deepEqual(
    page.data.items.map((item) => item.sku_unit_id),
    [20, 21],
    '在途加载更多过期响应不得写入',
  )
  const callsBefore = calls.length
  page.onReachBottom()
  await flush()
  assert.equal(calls.length, callsBefore, '复位结束态后触底不再请求')

  // 首屏失败：分页游标复位为第 1 页 / total=0 / finished=true / loadingMore=false
  resetWx()
  const failed = loadPage('pages/frequent/index.ts', {
    fetchFrequentProducts: async () => {
      throw apiError(500, '失败')
    },
    downloadPublicImage: async () => '',
  })
  failed.page.onLoad()
  await flush()
  assert.equal(failed.page.data.page, 1)
  assert.equal(failed.page.data.total, 0)
  assert.equal(failed.page.data.finished, true)
  assert.equal(failed.page.data.loadingMore, false)
})

// ---------- V2-B-06 精选专题 product_grid ----------

const marketing = loadTsModule(path.join(ROOT, 'utils/marketing.ts'))

function makeGridComponent(overrides = {}) {
  return {
    component_type: 'product_grid',
    sort_no: 1,
    title: '精选专题',
    config: { columns: 2 },
    ref_ids: [3, 1, 999],
    ...overrides,
  }
}

function makeSummary(overrides = {}) {
  return {
    product_id: 1,
    name: '青屿小麦啤酒',
    code: 'P001',
    cover_url: '101',
    status: 'on',
    sku_count: 1,
    sku_unit_id: 1001,
    sku_id: 101,
    unit_name: '箱',
    spec_text: '330ml×12',
    min_order_qty: 2,
    can_add_to_cart: true,
    price_range_cent: { min: 4900, max: 4900 },
    ...overrides,
  }
}

test('V2-B-06 纯逻辑：product_grid ref_ids 去重保序/超限整理，手机窄屏 columns 兜底（1 保留、3–6/缺失/越界降为 2）', () => {
  const blocks = marketing.buildRenderBlocks([
    {
      component_type: 'product_grid',
      sort_no: 2,
      title: '网格',
      config: { columns: 3 },
      ref_ids: [5, 5, 0, -1, 1.5, '7', 8],
    },
    { component_type: 'product_grid', sort_no: 3, title: '单列', config: { columns: 1 }, ref_ids: [1] },
    { component_type: 'product_grid', sort_no: 4, title: '六列', config: { columns: 6 }, ref_ids: [1] },
    { component_type: 'product_grid', sort_no: 5, title: '兜底', config: {}, ref_ids: [1] },
    { component_type: 'product_grid', sort_no: 6, title: '越界', config: { columns: 9 }, ref_ids: [1] },
    { component_type: 'category_grid', sort_no: 1, title: '类目', config: { columns: 9 }, ref_ids: [1] },
    { component_type: 'coupon_grid', sort_no: 7, title: '券', config: { columns: 2 }, ref_ids: [2] },
  ])
  const grid = blocks.find((block) => block.sort_no === 2)
  assert.deepEqual(grid.product_ids, [5, 8])
  assert.equal(grid.columns, 2, '3 列在手机窄屏降级为 2 列')
  assert.deepEqual(grid.products, [])
  const bySort = (sortNo) => blocks.find((block) => block.sort_no === sortNo)
  assert.equal(bySort(3).columns, 1, '显式 1 列保留')
  assert.equal(bySort(4).columns, 2, '6 列降级为 2 列')
  assert.equal(bySort(5).columns, 2, 'columns 缺失兜底 2 列')
  assert.equal(bySort(6).columns, 2, 'columns 越界降级为 2 列')
  assert.equal(bySort(1).columns, null)
  assert.deepEqual(bySort(1).product_ids, [])
  assert.deepEqual(bySort(7).product_ids, [])

  const tooMany = marketing.buildRenderBlocks([
    makeGridComponent({ ref_ids: Array.from({ length: 130 }, (_, index) => index + 1) }),
  ])
  assert.equal(tooMany[0].product_ids.length, 100, 'ref_ids 超过 100 截断，避免触发 /products?ids= 422')
})

test('V2-B-06 纯逻辑：批量解析按块内顺序回填、缺失项省略不占位、已登录无价格权限显示「审核通过后查看」', async () => {
  const blocks = marketing.buildRenderBlocks([
    makeGridComponent({ sort_no: 1, ref_ids: [3, 1, 999, 2] }),
    { component_type: 'rich_text', sort_no: 2, title: '说明', config: { text: '专题说明' }, ref_ids: [] },
    makeGridComponent({ sort_no: 3, ref_ids: [4, 3] }),
    makeGridComponent({ sort_no: 4, ref_ids: [] }),
  ])
  const requests = []
  const resolved = await marketing.resolveProductGrids(blocks, async (ids) => {
    requests.push(ids)
    return [
      makeSummary({ product_id: 3, name: '果汁', price_range_cent: undefined, sku_unit_id: undefined, can_add_to_cart: false }),
      makeSummary({ product_id: 1 }),
      makeSummary({ product_id: 4, name: '矿泉水', cover_url: null, min_order_qty: undefined }),
      makeSummary({ product_id: 5, name: '不应出现的额外项' }),
    ]
  })
  assert.deepEqual(requests, [[3, 1, 999, 2, 4]], '跨块合并去重后一次批量请求')
  const grids = resolved.filter((block) => block.component_type === 'product_grid')
  assert.deepEqual(grids[0].products.map((item) => item.product_id), [3, 1], '999/2 缺失省略且不占位')
  assert.equal(grids[0].products[0].price_text, '审核通过后查看')
  assert.equal(grids[0].products[0].price_visible, false)
  assert.equal(grids[0].products[0].can_add_to_cart, false)
  assert.equal(grids[0].products[1].price_text, '¥49.00')
  assert.equal(grids[0].products[1].price_visible, true)
  assert.deepEqual(grids[1].products.map((item) => item.product_id), [4, 3])
  assert.equal(grids[1].products[0].cover_url, null)
  assert.equal(grids[1].products[0].min_order_qty, 1)
  assert.deepEqual(grids[2].products, [], '空 ref_ids 保留块但无商品')
  assert.deepEqual(resolved.find((block) => block.component_type === 'rich_text').products, [])
})

test('V2-B-06 纯逻辑：跨块超过 100 个 id 分批请求；封面换链失败/非数字走空串占位', async () => {
  const idsA = Array.from({ length: 100 }, (_, index) => index + 1)
  const idsB = Array.from({ length: 20 }, (_, index) => index + 101)
  const blocks = marketing.buildRenderBlocks([
    makeGridComponent({ sort_no: 1, ref_ids: idsA }),
    makeGridComponent({ sort_no: 2, ref_ids: idsB }),
  ])
  const batches = []
  const resolved = await marketing.resolveProductGrids(blocks, async (chunk) => {
    batches.push(chunk)
    return chunk.map((id) => makeSummary({ product_id: id, cover_url: id === 1 ? 'abc' : id === 2 ? '202' : null }))
  })
  assert.deepEqual(batches.map((chunk) => chunk.length), [100, 20])
  assert.equal(resolved[0].products.length, 100)
  assert.equal(resolved[1].products.length, 20)

  const hydrated = await marketing.hydrateProductGridImages(
    resolved,
    async (fileId) => {
      if (fileId === 202) throw new Error('download failed')
      return `wxfile://tmp/${fileId}.png`
    },
    true,
  )
  assert.equal(hydrated[0].products[0].cover_path, '', '非数字封面键不请求')
  assert.equal(hydrated[0].products[1].cover_path, '', '下载失败降级为空串占位')
  assert.equal(hydrated[0].products[2].cover_path, '', '无封面为空串')

  const withImage = marketing.buildRenderBlocks([makeGridComponent({ ref_ids: [2] })])
  const resolvedOne = await marketing.resolveProductGrids(withImage, async () => [makeSummary({ product_id: 2, cover_url: '202' })])
  const hydratedOne = await marketing.hydrateProductGridImages(resolvedOne, async (fileId) => `wxfile://tmp/${fileId}.png`)
  assert.equal(hydratedOne[0].products[0].cover_path, 'wxfile://tmp/202.png')
})

test('V2-B-06 微页面：product_grid 批量解析渲染、空配置占位、点击跳详情与快捷加购', async () => {
  resetWx()
  const productRequests = []
  const added = []
  const { page } = loadPage('pages/marketing/page/index.ts', {
    fetchPublishedPage: async () => ({
      page_id: 1,
      slug: 'featured',
      title: '精选专题',
      version_id: 2,
      version_no: 1,
      published_at: '2026-12-20T00:00:00Z',
      components: [
        makeGridComponent({ sort_no: 1, title: '当季精选', config: { columns: 3 }, ref_ids: [3, 1, 999] }),
        makeGridComponent({ sort_no: 2, title: '已下架专区', config: {}, ref_ids: [888] }),
        { component_type: 'rich_text', sort_no: 3, title: '说明', config: { text: '专题说明' }, ref_ids: [] },
      ],
    }),
    fetchProducts: async (query) => {
      productRequests.push(query)
      return {
        items: [
          makeSummary({
            product_id: 3,
            name: '审批中果汁',
            spec_text: '1L×6',
            sku_unit_id: 1003,
            min_order_qty: 1,
            price_range_cent: undefined,
            cover_url: null,
            can_add_to_cart: true,
          }),
          makeSummary({
            product_id: 1,
            name: '青屿小麦啤酒',
            cover_url: '101',
            sku_unit_id: 1001,
            min_order_qty: 2,
          }),
        ],
        page: { page: 1, page_size: 3, total: 2 },
      }
    },
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
    addCartItem: async (skuUnitId, qty) => {
      added.push({ skuUnitId, qty })
      return makeCart(qty)
    },
  })
  page.onLoad({ slug: 'featured' })
  await flush()
  assert.deepEqual(productRequests, [{ ids: [3, 1, 999, 888] }], '跨块合并去重一次 /products?ids=')
  assert.equal(page.data.degraded, false)
  assert.equal(page.data.title, '精选专题')
  const blocks = page.data.blocks
  assert.equal(blocks.length, 3)
  assert.equal(blocks[0].component_type, 'product_grid')
  assert.equal(blocks[0].columns, 2, '配置 3 列在手机窄屏降级为 2 列')
  assert.deepEqual(blocks[0].products.map((item) => item.product_id), [3, 1], '不存在项省略不占位')
  assert.equal(blocks[0].products[0].price_text, '审核通过后查看')
  assert.equal(blocks[0].products[0].price_visible, false)
  assert.equal(blocks[0].products[0].can_add_to_cart, true, '后端仍返回可售，但前端因无看价权限置灰')
  assert.equal(blocks[0].products[0].cover_path, '')
  assert.equal(blocks[0].products[1].cover_path, 'wxfile://tmp/101.png')
  assert.equal(blocks[0].products[1].price_visible, true)
  assert.deepEqual(blocks[1].products, [], '全部不存在/下架时保留空块由页面显示占位')
  assert.equal(blocks[1].columns, 2, 'columns 缺失兜底 2 列')
  assert.equal(blocks[2].text, '专题说明')

  page.onProductTap({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/product/detail/index?productId=1')

  // 无看价权限（price_visible=false）：加购置灰，点击只提示且不发加购请求
  await page.onAddProduct({ currentTarget: { dataset: { id: 3 } } })
  await flush()
  assert.equal(added.length, 0)
  assert.equal(wxState.toast.at(-1).title, '审核通过后可查看采购价')

  await page.onAddProduct({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  assert.deepEqual(added, [{ skuUnitId: 1001, qty: 2 }])
  assert.equal(wxState.toast.at(-1).title, '已加入购物车')

  // 商品网格失败走 E6 可重试
  resetWx()
  const failing = loadPage('pages/marketing/page/index.ts', {
    fetchPublishedPage: async () => ({
      page_id: 1,
      slug: 'featured',
      title: '精选专题',
      version_id: 2,
      version_no: 1,
      published_at: null,
      components: [makeGridComponent({ ref_ids: [1] })],
    }),
    fetchProducts: async () => {
      throw apiError(500, '商品解析失败', 'req-grid')
    },
    downloadPublicImage: async () => '',
  })
  failing.page.onLoad({ slug: 'featured' })
  await flush()
  assert.equal(failing.page.data.degraded, true)
  assert.equal(failing.page.data.errorKind, 'failed')
  assert.equal(failing.page.data.errorMessage, '商品解析失败')
  assert.equal(failing.page.data.requestId, 'req-grid')
})

test('V2-B-06 微页面：product_grid 游客短路零请求（含 /products?ids=）', async () => {
  resetWx()
  let pageCalls = 0
  let productCalls = 0
  const { page } = loadPage(
    'pages/marketing/page/index.ts',
    {
      fetchPublishedPage: async () => {
        pageCalls += 1
        return { page_id: 1, slug: 'featured', title: '精选', version_id: 1, version_no: 1, published_at: null, components: [] }
      },
      fetchProducts: async () => {
        productCalls += 1
        return { items: [], page: { page: 1, page_size: 1, total: 0 } }
      },
      downloadPublicImage: async () => '',
    },
    { token: '' },
  )
  page.onLoad({ slug: 'featured' })
  await flush()
  assert.equal(pageCalls, 0)
  assert.equal(productCalls, 0)
  assert.equal(page.data.guest, true)
})

// ---------- 首页入口与静态守卫 ----------

test('V2-B-05 首页入口：常购清单由 Toast 改为跳转 /pages/frequent/index', async () => {
  resetWx()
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
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
    downloadPublicImage: async () => '',
  })
  assert.equal(page.onComingSoon, undefined, '旧 Toast 处理器应移除')
  page.goFrequent()
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/frequent/index')
  const indexWxml = read('pages/index/index.wxml')
  assert.ok(indexWxml.includes('bindtap="goFrequent"'))
  assert.ok(!indexWxml.includes('onComingSoon'))
  const indexTs = read('pages/index/index.ts')
  assert.ok(indexTs.includes("url: '/pages/frequent/index'"))
})

test('V2-B-05/06 静态：路由注册、页面锚点、token-only、无原生 button 与「暂无」', () => {
  const appJson = JSON.parse(read('app.json'))
  assert.ok(appJson.pages.includes('pages/frequent/index'), 'app.json 缺少 pages/frequent/index')
  assert.ok(read('pages/frequent/index.json').includes('常购清单'))

  const frequentWxml = read('pages/frequent/index.wxml')
  const frequentWxss = read('pages/frequent/index.wxss')
  const frequentTs = read('pages/frequent/index.ts')
  assert.ok(frequentWxml.includes('reduceMotion'))
  assert.ok(frequentWxml.includes('skeleton-host--loading'))
  assert.ok(frequentWxml.includes('skeleton-host--exiting'))
  assert.ok(frequentWxml.includes('内容没加载出来'))
  assert.ok(frequentWxml.includes('网络已断开'))
  assert.ok(frequentWxml.includes('当前身份不能查看常购清单'))
  assert.ok(frequentWxml.includes('还没有常购商品'))
  assert.ok(frequentWxml.includes('登录后查看常购清单'))
  assert.ok(frequentWxml.includes('去下单'))
  assert.ok(frequentWxml.includes('skeleton skeleton--block sk-cover'))
  // 骨架与真实首屏同构：页头/统计行/购物车入口 + 两行统计/价格+加购钮
  const skeletonStart = frequentWxml.indexOf('<!-- 首屏骨架')
  const skeletonEnd = frequentWxml.indexOf('<!-- E6：', skeletonStart)
  assert.ok(skeletonStart >= 0 && skeletonEnd > skeletonStart)
  const skeletonBlock = frequentWxml.slice(skeletonStart, skeletonEnd)
  for (const anchor of ['frequent-head', 'sk-stat', 'sk-cart', 'sk-name', 'sk-spec', 'sk-meta', 'sk-add', 'frequent-foot']) {
    assert.ok(skeletonBlock.includes(anchor), `常购首屏骨架缺少同构锚点 ${anchor}`)
  }
  assert.ok(frequentWxml.includes('frequent-meta'))
  assert.ok(frequentWxml.includes('frequent-add'))
  assert.ok(frequentWxss.includes('.sk-add'))
  assert.ok(frequentWxss.includes('.sk-cart-wrap'))
  assert.ok(frequentWxss.includes('.sk-meta'))
  assert.ok(frequentWxss.includes('height: calc(var(--font-body-line-height) + var(--font-body-line-height))'))
  assert.ok(frequentWxss.includes('.frequent-head'))
  assert.ok(frequentWxss.includes('min-height: var(--layout-tap-target-min)'))
  assert.ok(frequentWxss.includes('height: 56rpx'))
  assert.ok(!frequentWxml.includes('<button'))
  assert.ok(!frequentWxml.includes('暂无'))
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(frequentWxml), '常购 WXML 不得硬编码十六进制色')
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(frequentWxss), '常购 WXSS 不得硬编码十六进制色')
  assert.ok(frequentTs.includes('skeletonGateFor'))
  assert.ok(frequentTs.includes('getReduceMotion'))
  assert.ok(frequentTs.includes('setCartBadge'))
  assert.ok(frequentTs.includes('fetchFrequentProducts'))
  assert.ok(frequentTs.includes('price_text') && frequentTs.includes("'审核通过后查看'"))
  assert.ok(frequentTs.includes('resolvePublicFileImage'))
  assert.ok(frequentTs.includes('loadingMore: false'))
  assert.ok(frequentTs.includes('patch.page = 1'))
  assert.ok(frequentWxss.includes('.frequent-add::after'))

  const pageWxml = read('pages/marketing/page/index.wxml')
  const pageWxss = read('pages/marketing/page/index.wxss')
  const pageTs = read('pages/marketing/page/index.ts')
  assert.ok(pageWxml.includes("item.component_type === 'product_grid'"))
  assert.ok(pageWxml.includes('item.products.length > 0'))
  assert.ok(pageWxml.includes('精选商品准备中'))
  assert.ok(pageWxml.includes('repeat({{item.columns || 2}}, minmax(0, 1fr))'))
  assert.ok(pageWxml.includes('product-cover-wrap'))
  assert.ok(pageWxml.includes('product.cover_path'))
  assert.ok(!pageWxml.includes('product.cover_url'), '不得裸绑商品 file_id')
  assert.ok(pageWxml.includes("!product.price_visible || addingProductId !== 0 ? 'product-add--disabled' : ''"))
  assert.ok(pageWxml.includes('catchtap="onAddProduct"'))
  assert.ok(pageWxml.includes('bindtap="onProductTap"'))
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(pageWxml), '微页面 WXML 不得硬编码十六进制色')
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(pageWxss), '微页面 WXSS 不得硬编码十六进制色')
  assert.ok(pageWxss.includes('padding-top: 100%'), '封面使用 1:1 固定画幅')
  assert.ok(pageWxss.includes('white-space: nowrap'), '价格强制单行')
  assert.ok(pageWxss.includes('.product-add::after'))
  assert.ok(!pageWxss.includes('height: 200rpx'), '商品封面不得再用固定高度导致窄卡极端裁切')
  assert.ok(pageTs.includes('resolveProductGrids'))
  assert.ok(pageTs.includes('hydrateProductGridImages'))
  assert.ok(pageTs.includes('fetchProducts({ ids })'))
  assert.ok(pageTs.includes('/pages/product/detail/index?productId='))
  assert.ok(pageTs.includes('setCartBadge'))
  assert.ok(pageTs.includes('审核通过后可查看采购价'))

  // 契约边界：/pages/{slug} 的读取类型仍只含 config/ref_ids，不新增价格/库存字段
  const apiSource = read('utils/api.ts')
  const publishedPageBlock = apiSource.slice(
    apiSource.indexOf('export interface PublishedComponent'),
    apiSource.indexOf('export interface PublishedPage'),
  )
  assert.ok(publishedPageBlock.includes('config: Record<string, unknown>'))
  assert.ok(publishedPageBlock.includes('ref_ids: number[]'))
  assert.ok(!/price|stock/i.test(publishedPageBlock), 'PublishedComponent 不得新增价格/库存字段')
})
