/**
 * V2-A 观感止血（素材/图标/购物车封面/专题卡对齐）断言：
 * - 素材落位：61 线性图标 + 23 空态 + 8 TabBar + 6 分类临时图标 + 8 无文字占位 PNG 均存在，
 *   运行时无 SVG，主包仅保留主包所需素材、分包专用图标随业务员/配送/售后分包放置，WXML/TS 引用路径全部可解析；
 * - TabBar：四组正常/选中 PNG 替换汉字 glyph，保留购物车角标节点，app.json tabBar 图标同步；
 * - 无汉字 glyph：空态/入口/快捷/TabBar/头像/占位图标节点不再含汉字字符；
 * - 购物车封面（B-13）：CartItem/CartRowView 补 cover_key，经 resolvePublicFileImage/downloadPublicImage 换链，
 *   无 token 短路零图片请求，禁止裸绑 cover_key；
 * - P-V2B2-10：专题卡名称固定双行、规格恒占位、foot 吸底，与常购卡对齐。
 */
import assert from 'node:assert/strict'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

const baseRequire = createRequire(import.meta.url)
const ROOT = fileURLToPath(new URL('../', import.meta.url))
const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')

const ICON_KEYS = [
  'aftersale', 'alert', 'avatar', 'bag-plus', 'banknote', 'bell', 'bottle', 'briefcase',
  'calendar', 'camera', 'cart', 'category', 'chart', 'chat', 'check', 'check-circle',
  'chevron-down', 'chevron-right', 'clipboard', 'clock', 'close', 'coins', 'copy', 'cup',
  'edit', 'file-text', 'filter', 'gift', 'headset', 'home', 'image', 'lock', 'map',
  'map-pin', 'minus', 'more', 'navigation', 'package', 'phone', 'plus', 'receipt',
  'refresh', 'repeat', 'route', 'search', 'share', 'shield', 'ticket', 'ticket-percent',
  'transfer', 'trash', 'truck', 'upload', 'user', 'user-plus', 'user-switch', 'users',
  'visit', 'wallet', 'x-circle', 'zap',
]
const EMPTY_KEYS = [
  'empty-address', 'empty-aftersale', 'empty-cart', 'empty-category', 'empty-commission',
  'empty-coupon', 'empty-customers', 'empty-delivery', 'empty-error', 'empty-filter',
  'empty-image', 'empty-invite', 'empty-invoice', 'empty-login', 'empty-message',
  'empty-network', 'empty-order', 'empty-performance', 'empty-permission', 'empty-pool',
  'empty-review', 'empty-search', 'empty-visit',
]
const TABBAR_FILES = [
  'tab-home-normal.png', 'tab-home-active.png',
  'tab-category-normal.png', 'tab-category-active.png',
  'tab-cart-normal.png', 'tab-cart-active.png',
  'tab-profile-normal.png', 'tab-profile-active.png',
]
const CATEGORY_FILES = [
  'cat-bottle-normal@3x.png', 'cat-bottle-active@3x.png',
  'cat-cup-normal@3x.png', 'cat-cup-active@3x.png',
  'cat-category-normal@3x.png', 'cat-category-active@3x.png',
]
const PLACEHOLDER_FILES = [
  'ph-product-square@3x.png', 'ph-product-card@3x.png', 'ph-product-hero@3x.png',
  'ph-banner-home@3x.png', 'ph-banner-marketing@3x.png', 'ph-notice-header@3x.png',
  'ph-map-route@3x.png', 'ph-proof@3x.png',
]

function walk(dir, acc = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === '.git') continue
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) walk(full, acc)
    else acc.push(full)
  }
  return acc
}

const ALL_FILES = walk(ROOT)
const relFiles = ALL_FILES.map((full) => path.relative(ROOT, full).replace(/\\/g, '/'))
const runtimePngs = ALL_FILES.filter((full) => full.endsWith('.png') && !full.includes(`${path.sep}tests${path.sep}`))
const pngNames = new Set(runtimePngs.map((full) => path.basename(full)))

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

const wxState = { toast: [], modal: [], storage: new Map() }

function resetWx() {
  wxState.toast = []
  wxState.modal = []
  wxState.storage = new Map()
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  showModal: (options) => wxState.modal.push(options),
  navigateTo: () => {},
  switchTab: () => {},
  reLaunch: () => {},
  setClipboardData: () => {},
  stopPullDownRefresh: () => {},
  getStorageSync: (key) => (wxState.storage.has(key) ? wxState.storage.get(key) : ''),
  setStorageSync: (key, value) => {
    wxState.storage.set(key, value)
  },
  removeStorageSync: (key) => {
    wxState.storage.delete(key)
  },
  request: () => {
    throw new Error('测试中不应发起真实网络请求')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: '', reduceMotion: false } })

async function flush(rounds = 80) {
  for (let i = 0; i < rounds; i += 1) await Promise.resolve()
}

function setupTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 0 })
  t.after(() => t.mock.timers.reset())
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
        cover_key: '501',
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
        cover_key: null,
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

// ---------- 素材落位 ----------

test('V2-A 素材：61 图标 / 23 空态 / TabBar / 分类临时图标 / 8 占位 PNG 全部存在，SVG 不进运行时', () => {
  assert.equal(ICON_KEYS.length, 61)
  assert.equal(EMPTY_KEYS.length, 23)
  for (const key of ICON_KEYS) {
    assert.ok(pngNames.has(`${key}@3x.png`), `缺少线性图标 ${key}@3x.png`)
  }
  for (const key of EMPTY_KEYS) {
    assert.ok(pngNames.has(`${key}@3x.png`), `缺少空态图标 ${key}@3x.png`)
  }
  for (const file of TABBAR_FILES) {
    assert.ok(relFiles.includes(`assets/tabbar/${file}`), `主包缺少 TabBar 图标 ${file}`)
  }
  for (const file of CATEGORY_FILES) {
    assert.ok(relFiles.includes(`assets/category/${file}`), `主包缺少分类临时图标 ${file}`)
  }
  for (const file of PLACEHOLDER_FILES) {
    assert.ok(pngNames.has(file), `缺少无文字占位 ${file}`)
  }
  const svgs = relFiles.filter((rel) => rel.endsWith('.svg') && !rel.startsWith('tests/'))
  assert.deepEqual(svgs, [], 'SVG 仅作设计源，不得进入小程序运行时')
})

test('V2-A 素材：主包只带主包所需素材，分包专用图标随业务员/配送/售后分包放置', () => {
  for (const rel of [
    'packages/salesman/assets/icons/neutral/users@3x.png',
    'packages/salesman/assets/icons/neutral/visit@3x.png',
    'packages/salesman/assets/icons/neutral/chart@3x.png',
    'packages/salesman/assets/empty/empty-visit@3x.png',
    'packages/salesman/assets/empty/empty-commission@3x.png',
    'packages/delivery/assets/icons/neutral/zap@3x.png',
    'packages/delivery/assets/icons/neutral/transfer@3x.png',
    'packages/delivery/assets/placeholder/ph-proof@3x.png',
    'packages/delivery/assets/placeholder/ph-map-route@3x.png',
    'packages/delivery/assets/empty/empty-pool@3x.png',
    'packages/aftersale/assets/empty/empty-aftersale@3x.png',
    'packages/aftersale/assets/placeholder/ph-proof@3x.png',
  ]) {
    assert.ok(relFiles.includes(rel), `分包素材缺失 ${rel}`)
  }
  // 仅分包使用的图标不应重复占用主包体积
  for (const key of ['users', 'visit', 'chat', 'user-plus', 'chart', 'zap', 'transfer', 'banknote']) {
    assert.ok(!relFiles.includes(`assets/icons/neutral/${key}@3x.png`), `${key} 属分包专用，不应放入主包`)
  }
  // 主包体积预算：素材 < 400KB、主包（不含分包/测试/node_modules）< 2MB
  let mainBytes = 0
  let assetBytes = 0
  for (const full of ALL_FILES) {
    const rel = path.relative(ROOT, full).replace(/\\/g, '/')
    if (rel.startsWith('tests/') || rel.startsWith('node_modules/') || rel.startsWith('packages/')) continue
    const size = statSync(full).size
    mainBytes += size
    if (rel.startsWith('assets/')) assetBytes += size
  }
  assert.ok(assetBytes < 400 * 1024, `主包素材 ${assetBytes} 字节超出 400KB 预算`)
  assert.ok(mainBytes < 2 * 1024 * 1024, `主包 ${mainBytes} 字节超出 2MB 上限`)
})

test('V2-A 素材：WXML/TS 中所有本地素材引用均可解析（含分类临时图标模板）', () => {
  const missing = []
  for (const rel of relFiles) {
    if (!rel.endsWith('.wxml') && !rel.endsWith('.ts')) continue
    if (rel.startsWith('tests/') || rel.startsWith('node_modules/')) continue
    const source = read(rel)
    for (const match of source.matchAll(/["'](\/(?:packages\/[a-z]+\/)?assets\/[A-Za-z0-9_./@-]+\.png)["']/g)) {
      const target = match[1].slice(1)
      if (!relFiles.includes(target)) missing.push(`${rel}: ${match[1]}`)
    }
  }
  assert.deepEqual(missing, [], `引用了不存在的素材：\n${missing.join('\n')}`)
  // 分类模板路径：三枚 × 两态 × @3x 全部齐全
  for (const icon of ['bottle', 'cup', 'category']) {
    for (const state of ['normal', 'active']) {
      assert.ok(relFiles.includes(`assets/category/cat-${icon}-${state}@3x.png`))
    }
  }
})

// ---------- TabBar ----------

test('V2-A TabBar：四组 PNG 图标替换汉字 glyph，角标节点保留，app.json 同步本地图标', () => {
  const tabbarWxml = read('custom-tab-bar/index.wxml')
  assert.ok(tabbarWxml.includes('<image'))
  assert.ok(tabbarWxml.includes('item.iconActive : item.iconNormal'))
  assert.ok(!tabbarWxml.includes('tab-glyph'))
  assert.ok(!/[一-龥]/.test(tabbarWxml), 'TabBar 不应再有汉字字形')
  assert.ok(tabbarWxml.includes('class="tab-badge num"'), '购物车角标节点必须保留')
  assert.ok(tabbarWxml.includes('index === 2 && cartCount > 0'), '角标仅第 3 项且数量 > 0 时显示')

  const tabbarTs = read('utils/tabbar.ts')
  assert.ok(!/\bglyph\b/.test(tabbarTs), 'TAB_BAR_LIST 不应保留汉字 glyph 字段')
  for (const key of ['home', 'category', 'cart', 'profile']) {
    assert.ok(tabbarTs.includes(`/assets/tabbar/tab-${key}-normal.png`), `缺少 ${key} 未选中图标`)
    assert.ok(tabbarTs.includes(`/assets/tabbar/tab-${key}-active.png`), `缺少 ${key} 选中图标`)
  }
  const tabbarWxss = read('custom-tab-bar/index.wxss')
  assert.ok(tabbarWxss.includes('.tab-icon'))
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(tabbarWxss), 'TabBar 样式不得硬编码色值')

  const appJson = JSON.parse(read('app.json'))
  assert.equal(appJson.tabBar.custom, true)
  for (const item of appJson.tabBar.list) {
    assert.ok(typeof item.iconPath === 'string' && item.iconPath.includes('assets/tabbar/'))
    assert.ok(typeof item.selectedIconPath === 'string' && item.selectedIconPath.includes('assets/tabbar/'))
    assert.ok(relFiles.includes(item.iconPath), `app.json 图标不存在 ${item.iconPath}`)
    assert.ok(relFiles.includes(item.selectedIconPath), `app.json 选中图标不存在 ${item.selectedIconPath}`)
  }
})

// ---------- 无汉字 glyph ----------

test('V2-A 静态：空态/入口/快捷/占位图标节点全部为图片，无汉字 glyph', () => {
  const offenders = []
  for (const rel of relFiles) {
    if (!rel.endsWith('.wxml')) continue
    const source = read(rel)
    if (rel.includes('tests/')) continue
    if (source.includes('empty-glyph') || source.includes('tab-glyph')) offenders.push(`${rel}: 残留 glyph 类名`)
    if (/<view[^>]*class="[^"]*(?:glyph|entry-icon|placeholder__icon|avatar)[^"]*"[^>]*>\s*[一-龥]/.test(source)) {
      offenders.push(`${rel}: 图标节点仍为汉字`)
    }
    if (/<text[^>]*>\{\{item\.glyph\}\}<\/text>/.test(source)) offenders.push(`${rel}: 仍绑定 item.glyph`)
  }
  assert.deepEqual(offenders, [], `存在汉字 glyph：\n${offenders.join('\n')}`)
  for (const rel of relFiles) {
    if (!rel.endsWith('.wxss')) continue
    assert.ok(!read(rel).includes('.empty-glyph'), `${rel} 残留 .empty-glyph 样式`)
  }
  // 空态图标统一用 <image class="empty__icon" ...>，且文件存在
  const iconRefs = new Set()
  for (const rel of relFiles) {
    if (!rel.endsWith('.wxml')) continue
    for (const match of read(rel).matchAll(/<image class="empty__icon" src="([^"]+)"/g)) {
      iconRefs.add(match[1])
    }
  }
  assert.ok(iconRefs.size > 10, '空态应已批量替换为图片图标')
  for (const ref of iconRefs) {
    assert.ok(relFiles.includes(ref.slice(1)), `空态图标路径不存在 ${ref}`)
  }
  // 关键入口均为品牌/中性 PNG
  assert.ok(read('pages/index/index.wxml').includes('/assets/icons/brand/bag-plus@3x.png'))
  assert.ok(read('pages/index/index.wxml').includes('/assets/icons/brand/ticket-percent@3x.png'))
  assert.ok(read('pages/index/index.wxml').includes('/assets/icons/brand/repeat@3x.png'))
  assert.ok(read('pages/index/index.wxml').includes('/assets/icons/brand/receipt@3x.png'))
  assert.ok(read('pages/profile/index.wxml').includes('/assets/icons/brand/wallet@3x.png'))
  assert.ok(read('pages/profile/index.wxml').includes('/assets/icons/brand/avatar@3x.png'))
  assert.ok(read('pages/category/index.wxml').includes('item.icon_active : item.icon_normal'))
  assert.ok(read('pages/category/index.wxml').includes('/assets/icons/brand/cart@3x.png'))
  assert.ok(read('packages/salesman/pages/home/index.wxml').includes('/packages/salesman/assets/icons/neutral/users@3x.png'))
  assert.ok(read('packages/delivery/pages/home/index.wxml').includes('/packages/delivery/assets/icons/neutral/zap@3x.png'))
})

test('V2-A 占位：无文字占位按 page 落位（商品方图/双卡封面/详情主图/banner/公告头图/地图/凭证）', () => {
  assert.ok(read('pages/index/index.wxml').includes('/assets/placeholder/ph-product-card@3x.png'))
  assert.ok(read('pages/index/index.wxml').includes('/assets/placeholder/ph-banner-home@3x.png'))
  assert.ok(read('pages/index/index.wxml').includes('/assets/placeholder/ph-notice-header@3x.png'))
  assert.ok(read('pages/category/index.wxml').includes('/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(read('pages/cart/index.wxml').includes('/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(read('pages/product/detail/index.wxml').includes('/assets/placeholder/ph-product-hero@3x.png'))
  assert.ok(read('pages/product/detail/index.wxml').includes('/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(read('pages/marketing/home/index.wxml').includes('/assets/placeholder/ph-banner-marketing@3x.png'))
  assert.ok(read('pages/marketing/page/index.wxml').includes('/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(read('pages/frequent/index.wxml').includes('/assets/placeholder/ph-product-card@3x.png'))
  assert.ok(read('packages/delivery/pages/task/detail/index.wxml').includes('/packages/delivery/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(read('packages/delivery/pages/task/detail/index.wxml').includes('/packages/delivery/assets/placeholder/ph-map-route@3x.png'))
  assert.ok(read('packages/delivery/pages/sign/index.wxml').includes('/packages/delivery/assets/placeholder/ph-proof@3x.png'))
  assert.ok(read('packages/aftersale/pages/create/index.wxml').includes('/packages/aftersale/assets/placeholder/ph-proof@3x.png'))
})

// ---------- 购物车封面（B-13 前端段） ----------

test('V2-A 购物车：CartItem/CartRowView 补 cover_key，纯函数透传且默认空 cover_url', () => {
  const apiTs = read('utils/api.ts')
  const cartItemBlock = apiTs.slice(apiTs.indexOf('export interface CartItem'), apiTs.indexOf('export interface Cart {'))
  assert.ok(cartItemBlock.includes('cover_key: string | null'), 'CartItem 需声明 cover_key')
  assert.ok(!/^\s*(?:file_id|cover_url)\s*[?:]/m.test(cartItemBlock), 'CartItem 不得裸绑 file_id/cover_url')

  const cartUtil = loadTsModule(path.join(ROOT, 'utils/cart.ts'))
  const summary = cartUtil.summarizeCartSelection(makeCart(), [1, 2])
  assert.equal(summary.rows[0].cover_key, '501')
  assert.equal(summary.rows[0].cover_url, '')
  assert.equal(summary.rows[1].cover_key, null)
  const legacy = makeCart()
  delete legacy.items[0].cover_key
  assert.equal(cartUtil.summarizeCart(legacy).rows[0].cover_key, null, '旧响应缺字段时退化为 null')
})

test('V2-A 购物车：resolvePublicFileImage 无 token 短路，不调用图片下载器', async () => {
  const catalog = loadTsModule(path.join(ROOT, 'utils/catalog.ts'))
  const calls = []
  const loader = async (fileId) => {
    calls.push(fileId)
    return `wxfile://tmp/${fileId}.png`
  }
  assert.equal(await catalog.resolvePublicFileImage('501', loader, false), '')
  assert.deepEqual(calls, [], '无 token 不得请求 /files/{id}')
  assert.equal(await catalog.resolvePublicFileImage('501', loader, true), 'wxfile://tmp/501.png')
  assert.deepEqual(calls, [501])
})

test('V2-A 购物车：登录态按 cover_key 换链显示，失败/无图走占位，禁止裸绑', async (t) => {
  setupTimers(t)
  resetWx()
  const downloadCalls = []
  const { page } = loadPage('pages/cart/index.ts', {
    fetchCart: async () => makeCart(),
    downloadPublicImage: async (fileId) => {
      downloadCalls.push(fileId)
      return `wxfile://tmp/${fileId}.png`
    },
    fetchWarehouses: async () => [],
    removeCartItem: async () => {},
    updateCartItem: async () => makeCart(),
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 50, total: 0 } }),
    fetchProductDetail: async () => {
      throw new Error('not used')
    },
    createQuote: async () => {
      throw new Error('not used')
    },
  })
  page.onShow()
  await flush()
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
  await flush()
  assert.equal(page.data.rows.length, 2)
  assert.equal(page.data.rows[0].cover_url, 'wxfile://tmp/501.png')
  assert.equal(page.data.rows[1].cover_url, '')
  assert.deepEqual(downloadCalls, [501])

  // 勾选/取消勾选不应重复下载，且保留已换链封面
  page.onToggleSelect({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.rows[0].cover_url, 'wxfile://tmp/501.png')
  assert.deepEqual(downloadCalls, [501])

  // binderror 回退：封面加载失败置空，WXML 走无文字占位
  page.onCoverError({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.rows[0].cover_url, '', '封面加载失败应回退占位')
  assert.equal(page.data.rows[1].cover_url, '')

  const wxml = read('pages/cart/index.wxml')
  assert.ok(wxml.includes('binderror="onCoverError"'), '购物车封面需 binderror 回退')
  assert.ok(wxml.includes('<image wx:if="{{item.cover_url}}" class="cart-thumb" src="{{item.cover_url}}" mode="aspectFill"'))
  assert.ok(wxml.includes('/assets/placeholder/ph-product-square@3x.png'))
  assert.ok(!wxml.includes('item.cover_key'), 'WXML 不得裸绑 cover_key/file_id')
  const tsSource = read('pages/cart/index.ts')
  assert.ok(tsSource.includes('resolvePublicFileImage(row.cover_key, downloadPublicImage, authenticated)'))
  assert.ok(tsSource.includes('resolvePublicFileImage'))
  assert.ok(tsSource.includes('downloadPublicImage'))
  assert.ok(tsSource.includes('hasToken()'))
  assert.ok(!tsSource.includes('cover_key: item.cover_key'), '不得把封面 file_id 直接当图片地址')
})

test('V2-A 购物车：游客态封面零图片请求，封面位保持占位', async (t) => {
  setupTimers(t)
  resetWx()
  const downloadCalls = []
  const { page } = loadPage(
    'pages/cart/index.ts',
    {
      fetchCart: async () => makeCart(),
      downloadPublicImage: async (fileId) => {
        downloadCalls.push(fileId)
        return `wxfile://tmp/${fileId}.png`
      },
      fetchWarehouses: async () => [],
      removeCartItem: async () => {},
      updateCartItem: async () => makeCart(),
      fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 50, total: 0 } }),
      fetchProductDetail: async () => {
        throw new Error('not used')
      },
      createQuote: async () => {
        throw new Error('not used')
      },
    },
    { token: '' },
  )
  page.onShow()
  await flush()
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
  await flush()
  assert.deepEqual(downloadCalls, [], '游客不得请求 /files/{id} 下载封面')
  assert.equal(page.data.rows[0].cover_url, '')
  assert.equal(page.data.rows[0].cover_key, '501', '字段仍可保留供登录后使用，但不得裸绑渲染')
})

// ---------- P-V2B2-10 专题卡 foot 对齐 ----------

test('P-V2B2-10：专题卡名称固定双行、规格恒占位、foot 吸底，与常购卡对齐', () => {
  const marketingWxml = read('pages/marketing/page/index.wxml')
  assert.ok(marketingWxml.includes('<view class="product-name">{{product.name}}</view>'))
  assert.ok(marketingWxml.includes('<view class="muted product-spec">{{product.spec_text}}</view>'))
  assert.ok(!marketingWxml.includes('class="muted product-spec" wx:if'), '规格行必须恒占位，不能按有无内容显隐')

  const mCss = read('pages/marketing/page/index.wxss')
  const fCss = read('pages/frequent/index.wxss')
  const rule = (css, selector) => {
    const start = css.indexOf(`${selector} {`)
    assert.ok(start >= 0, `缺少样式块 ${selector}`)
    const end = css.indexOf('}', start)
    return css.slice(start, end)
  }
  for (const [name, css, prefix] of [['专题卡', mCss, 'product'], ['常购卡', fCss, 'frequent']]) {
    const card = rule(css, `.${prefix}-card`)
    assert.match(card, /display:\s*flex;/, `${name}卡片应为 flex 容器`)
    assert.match(card, /flex-direction:\s*column;/, `${name}卡片应为纵向 flex 容器`)
    const nameBlock = rule(css, `.${prefix}-name`)
    assert.match(nameBlock, /height:\s*calc\(var\(--font-body-line-height\) \+ var\(--font-body-line-height\)\)/, `${name}名称应固定双行高度`)
    assert.match(nameBlock, /-webkit-line-clamp:\s*2;/, `${name}名称应两行截断`)
    const specBlock = rule(css, `.${prefix}-spec`)
    assert.match(specBlock, /height:\s*var\(--font-caption-line-height\);/, `${name}规格应恒占一行高度`)
    const footBlock = rule(css, `.${prefix}-foot`)
    assert.match(footBlock, /margin-top:\s*auto;/, `${name}foot 应吸底`)
    assert.match(footBlock, /height:\s*56rpx;/, `${name}foot 高度应对齐`)
    assert.match(footBlock, /padding-top:\s*12rpx;/, `${name}foot 上间距应对齐`)
  }
})

// ---------- 设计评审批次返工 ----------

test('返工：配送拒收登记成功页用成功语义 check-circle，不用 empty-error 失败 X', () => {
  const rejectWxml = read('packages/delivery/pages/reject/index.wxml')
  assert.ok(rejectWxml.includes('/packages/delivery/assets/icons/brand/check-circle@3x.png'))
  assert.ok(!rejectWxml.includes('empty-error'), '登记成功页不得使用失败 X 图标')
  assert.ok(relFiles.includes('packages/delivery/assets/icons/brand/check-circle@3x.png'))
})

test('返工：注册停用态进 E3 用 empty-permission，全站 403 图标统一 empty-permission', () => {
  const registerWxml = read('pages/register/index.wxml')
  const disabledBlock = registerWxml.slice(registerWxml.indexOf("state === 'disabled'"))
  assert.ok(disabledBlock.includes('/assets/empty/empty-permission@3x.png'), '注册停用态应使用权限锁图标')
  assert.ok(!registerWxml.includes('empty-review'), '注册页不再用审核中时钟表示停用')

  const forbiddenFiles = [
    'pages/register/index.wxml',
    'pages/address/list/index.wxml',
    'pages/invoice/list/index.wxml',
    'pages/coupon/center/index.wxml',
    'pages/order/detail/index.wxml',
    'pages/profile/index.wxml',
    'pages/frequent/index.wxml',
    'packages/salesman/pages/home/index.wxml',
    'packages/salesman/pages/customer/detail/index.wxml',
    'packages/salesman/pages/commission/index.wxml',
    'packages/salesman/pages/invite/index.wxml',
    'packages/salesman/pages/performance/index.wxml',
    'packages/salesman/pages/visit/index.wxml',
    'packages/salesman/pages/follow-up/index.wxml',
    'packages/delivery/pages/home/index.wxml',
    'packages/delivery/pages/fees/index.wxml',
    'packages/delivery/pages/task/detail/index.wxml',
  ]
  for (const rel of forbiddenFiles) {
    const source = read(rel)
    const marker = source.includes('wx:elif="{{forbidden}}"')
      ? 'wx:elif="{{forbidden}}"'
      : source.includes("state === 'forbidden'")
        ? "state === 'forbidden'"
        : 'wx:elif="{{notCourier}}"'
    const start = source.indexOf(marker)
    assert.ok(start >= 0, `${rel} 未找到 403 分支`)
    const block = source.slice(start, start + 260)
    assert.ok(block.includes('/assets/empty/empty-permission@3x.png'), `${rel} 403 空态应统一 empty-permission`)
  }
  // 转单页 E3（noPermission）：用 empty-permission 图标 + exitToTasks 离页 CTA
  const transferWxml = read('packages/delivery/pages/transfer/index.wxml')
  const transferStart = transferWxml.indexOf('wx:if="{{noPermission}}"')
  assert.ok(transferStart >= 0, '转单页应声明 noPermission 分支')
  const transferBlock = transferWxml.slice(transferStart, transferStart + 400)
  assert.ok(transferBlock.includes('/assets/empty/empty-permission@3x.png'), '转单页 E3 应使用 empty-permission 图标')
  assert.ok(transferBlock.includes('exitToTasks'), '转单页 E3 CTA 应绑 exitToTasks（不绑 retry）')
  assert.ok(relFiles.includes('assets/empty/empty-permission@3x.png'))
})

test('返工：空态主按钮/文字链/购物车步进器热区 ≥88rpx', () => {
  const tokens = read('styles/tokens.wxss')
  const action = tokens.slice(tokens.indexOf('.empty__action {'), tokens.indexOf('.empty__link {'))
  assert.match(action, /\.empty__action::after \{[\s\S]*?height:\s*var\(--layout-tap-target-min\);/, '空态主按钮需 88rpx 热区')
  const link = tokens.slice(tokens.indexOf('.empty__link {'), tokens.indexOf('.empty--inline'))
  assert.match(link, /min-height:\s*var\(--layout-tap-target-min\);/, '空态文字链热区需 ≥88rpx')
  for (const rel of [
    'pages/cart/index.wxss',
    'packages/salesman/pages/assist/cart/index.wxss',
    'pages/product/detail/index.wxss',
  ]) {
    const css = read(rel)
    assert.match(css, /\.stepper-btn \{[\s\S]*?position:\s*relative;/, `${rel} 步进器需定位伪元素扩热区`)
    assert.match(css, /\.stepper-btn::after \{[\s\S]*?left:\s*-16rpx;[\s\S]*?right:\s*-16rpx;/, `${rel} 步进器需 ≥88rpx 热区`)
  }
})

test('返工：清除 glyph 移除后的死样式与过期注释', () => {
  for (const [rel, selector] of [
    ['pages/index/index.wxss', '.product-cover--empty'],
    ['pages/category/index.wxss', '.cat-product-cover--empty'],
    ['pages/product/detail/index.wxss', '.detail-hero-empty'],
    ['pages/product/detail/index.wxss', '.sku-thumb--empty'],
  ]) {
    assert.ok(!read(rel).includes(selector), `${rel} 残留死样式 ${selector}`)
  }
  assert.ok(!read('pages/cart/index.wxml').includes('接口无商品图字段，不画缩略图'))
  assert.ok(!read('packages/salesman/pages/assist/cart/index.wxml').includes('不画缩略图'))
  // 4 处 *-glyph 命名保留但已无字体属性残留
  for (const [rel, selector] of [
    ['pages/profile/index.wxss', '.shortcut-glyph'],
    ['pages/category/index.wxss', '.cat-cart-glyph'],
  ]) {
    const css = read(rel)
    const start = css.indexOf(`${selector} {`)
    const block = css.slice(start, css.indexOf('}', start))
    assert.ok(!/font-size|font-weight|color:/.test(block), `${rel} ${selector} 应清理字体属性`)
  }
})
