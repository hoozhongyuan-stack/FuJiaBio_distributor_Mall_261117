/**
 * V2 演示页视觉 P0 回归（fix/v2-demo-layout-p0）：
 * 1) 自定义 TabBar 根节点 Token 可解析、不透明贴底、外高与安全区/页面底部占位一致，A 批图标不回退；
 * 2) 分类页结算条锚在 TabBar 上方并留间距，页面底部占位覆盖 结算条+间距+TabBar+安全区；
 * 3) 首页/分类页搜索框单层清晰占位（单个 input、无 text-shadow/叠层占位，显式高度避免裁切）；
 * 4) 首页 Banner 图片容器固定比例 + overflow hidden，标题卡独立在 swiper 外，圆点在图片内；
 * 5) 首页角色卡展示 /customers/me 的 company_name，缺失/失败回退身份编码。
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

const wxState = { toast: [], navigateTo: [], switchTab: [], clipboard: [] }

function resetWx() {
  wxState.toast = []
  wxState.navigateTo = []
  wxState.switchTab = []
  wxState.clipboard = []
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  navigateTo: (options) => wxState.navigateTo.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  reLaunch: () => {},
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {},
  getStorageSync: () => '',
  setStorageSync: () => {},
  removeStorageSync: () => {},
  request: () => {
    throw new Error('测试中不应发起真实网络请求')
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

function loadIndexPage(apiOverrides = {}, sessionOverrides = {}) {
  const session = makeSession(sessionOverrides)
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), {
    'utils/api': apiOverrides,
    'utils/request': requestStub,
    'utils/session': session.stub,
  })
  assert.notEqual(captured, null, 'pages/index/index.ts 未调用 Page()')
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return { page, sessionState: session.state }
}

function block(css, selector) {
  const start = css.indexOf(`${selector} {`)
  assert.ok(start >= 0, `缺少样式块 ${selector}`)
  const end = css.indexOf('}', start)
  return css.slice(start, end)
}

function makeMe(overrides = {}) {
  return {
    user_id: 1,
    identity_id: 1,
    identity_code: 'KH0001',
    identity_kind: 'customer',
    group_name: '',
    permissions: [],
    can_view_cost: false,
    ...overrides,
  }
}

function makeBanner(id, title, linkRef) {
  return {
    id,
    title,
    image_file_id: id * 10,
    link_type: 'page',
    link_ref: linkRef,
    sort_no: id,
    status: 'enabled',
  }
}

// ---------- 1. TabBar 定位、背景与安全区 ----------

test('P0 TabBar：Token 挂到组件根节点，根节点不透明贴底、外高含安全区，A 批图标保留', () => {
  const tokens = read('styles/tokens.wxss')
  // 组件位于 page 节点之外，Token 需同时匹配 .tab-bar 根节点，并借助 apply-shared 生效
  assert.match(tokens, /page,\s*\.tab-bar\s*\{/)
  assert.match(tokens, /--color-bg-tab-bar:\s*#FFFFFF;/)
  assert.match(tokens, /--layout-tab-bar-height:\s*100rpx;/)
  assert.ok(read('custom-tab-bar/index.ts').includes("styleIsolation: 'apply-shared'"), 'TabBar 组件需共享页面/全局 Token 样式')

  const tabCss = read('custom-tab-bar/index.wxss')
  const bar = block(tabCss, '.tab-bar')
  assert.match(bar, /position:\s*fixed;/)
  assert.match(bar, /left:\s*0;/)
  assert.match(bar, /right:\s*0;/)
  assert.match(bar, /bottom:\s*0;/)
  assert.match(bar, /background:\s*var\(--color-bg-tab-bar\);/, 'TabBar 背景必须为不透明 Token 底色')
  assert.match(bar, /height:\s*calc\(var\(--layout-tab-bar-height\) \+ env\(safe-area-inset-bottom\)\);/, '外高必须 = 内容高度 + 底部安全区')
  assert.match(bar, /padding-bottom:\s*env\(safe-area-inset-bottom\);/, '必须预留底部安全区')
  assert.match(bar, /box-sizing:\s*border-box;/)
  assert.ok(!/background:\s*transparent/.test(bar), 'TabBar 不能透明')
  assert.ok(!/opacity:\s*0?\.\d/.test(bar), 'TabBar 不能半透明')

  // A 批图标素材保留，不回退成 glyph
  const tabWxml = read('custom-tab-bar/index.wxml')
  assert.ok(tabWxml.includes('<image'))
  assert.ok(tabWxml.includes('item.iconActive : item.iconNormal'))
  assert.ok(!tabWxml.includes('tab-glyph'))
  const tabbarTs = read('utils/tabbar.ts')
  for (const key of ['home', 'category', 'cart', 'profile']) {
    assert.ok(tabbarTs.includes(`/assets/tabbar/tab-${key}-active.png`), `缺少 A 批 ${key} 选中图标`)
  }

  // 页面底部 padding 与 TabBar 实际外高（100rpx + safe-area）一致
  const indexCss = read('pages/index/index.wxss')
  assert.ok(indexCss.includes('padding-bottom: calc(var(--layout-page-gutter) + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
  assert.ok(read('pages/profile/index.wxss').includes('padding-bottom: calc(var(--layout-page-gutter) + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
  assert.ok(read('pages/cart/index.wxss').includes('padding-bottom: calc(180rpx + var(--layout-tab-bar-height) + env(safe-area-inset-bottom))'))
})

test('P0 分类页结算条：固定在 TabBar 上方并留间距，页面底部占位覆盖全部固定层', () => {
  const css = read('pages/category/index.wxss')
  const cart = block(css, '.cat-cart')
  assert.match(
    cart,
    /bottom:\s*calc\(var\(--layout-tab-bar-height\) \+ env\(safe-area-inset-bottom\) \+ var\(--space-2\)\)/,
    '结算条锚点需为 TabBar 实际外高 + 间距',
  )
  const cartZ = cart.match(/z-index:\s*(\d+);/)
  const tabZ = block(read('custom-tab-bar/index.wxss'), '.tab-bar').match(/z-index:\s*(\d+);/)
  assert.ok(Number(cartZ[1]) < Number(tabZ[1]), '结算条层级必须低于 TabBar')

  const pageBlock = block(css, '.category-page')
  assert.match(
    pageBlock,
    /padding-bottom:\s*calc\(\s*var\(--layout-tab-bar-height\) \+ env\(safe-area-inset-bottom\) \+ var\(--space-2\) \+ var\(--layout-sticky-bar-height\) \+\s*var\(--layout-page-gutter\)\s*\)/,
    '页面底部占位需覆盖 TabBar + 间距 + 结算条 + 底部留白',
  )
  const tokens = read('styles/tokens.wxss')
  const gap = Number(tokens.match(/--space-2:\s*(\d+)rpx;/)[1])
  assert.ok(gap > 0, '结算条与 TabBar 之间必须留有正间距')
})

// ---------- 2. 搜索框占位唯一且清晰 ----------

test('P0 搜索框：每处搜索栏只有一个 input 占位，无叠层/阴影，显式高度防裁切', () => {
  const indexWxml = read('pages/index/index.wxml')
  const categoryWxml = read('pages/category/index.wxml')
  const placeholderText = '搜索商品名称或规格'

  for (const [name, wxml, expectedInputs, valueBinding] of [
    ['首页', indexWxml, 2, '{{keyword}}'],
    ['分类页', categoryWxml, 1, '{{keywordInput}}'],
  ]) {
    const inputs = [...wxml.matchAll(/<input\b[\s\S]*?\/>/g)].map((match) => match[0])
    const searchInputs = inputs.filter((tag) => tag.includes('search-input'))
    assert.equal(searchInputs.length, expectedInputs, `${name}搜索 input 数量应为 ${expectedInputs}（每个分支唯一）`)
    for (const tag of searchInputs) {
      assert.ok(tag.includes(`placeholder="${placeholderText}"`), `${name}搜索 input 需唯一 placeholder`)
      assert.ok(tag.includes(`value="${valueBinding}"`), `${name}搜索 input 需绑定输入值`)
      assert.ok(tag.includes('bindinput='), `${name}搜索 input 需绑定输入事件`)
      assert.ok(!tag.includes('placeholder-style'), `${name}不得用额外内联占位层`)
      assert.ok(!tag.includes('text-shadow'), `${name}占位不得使用阴影叠字`)
    }
    // 占位文案只能作为 input 的 placeholder 属性出现，不能再有第二层占位 view/text
    const placeholderOccurrences = [...wxml.matchAll(new RegExp(placeholderText, 'g'))].length
    assert.equal(placeholderOccurrences, expectedInputs, `${name}占位文案只能出现在 input placeholder 中一次`)
    assert.ok(!/class="[^"]*placeholder[^"]*"[^>]*>\s*搜索商品名称或规格/.test(wxml), `${name}不得存在额外占位 view`)
    assert.ok(!/>\s*搜索商品名称或规格\s*</.test(wxml), `${name}不得存在纯文本占位节点`)
  }

  for (const rel of ['app.wxss', 'pages/index/index.wxss', 'pages/category/index.wxss']) {
    assert.ok(!read(rel).includes('text-shadow'), `${rel} 不得使用 text-shadow 造成占位重影`)
  }

  for (const rel of ['pages/index/index.wxss', 'pages/category/index.wxss']) {
    const input = block(read(rel), '.search-input')
    assert.match(input, /height:\s*var\(--layout-button-height-sm\);/, `${rel} 搜索框需显式高度`)
    assert.match(input, /min-height:\s*var\(--layout-button-height-sm\);/, `${rel} 搜索框需最小高度`)
    assert.match(input, /padding:\s*0 24rpx;/, `${rel} 搜索框纵向 padding 必须归零，避免 .input 上下 20rpx 压扁内容区`)
    assert.match(input, /box-sizing:\s*border-box;/)
  }
})

// ---------- 3. Banner 容器溢出与标题/圆点分层 ----------

test('P0 Banner：图片容器固定高度 + overflow hidden，标题卡独立在 swiper 外，圆点留在图片内', () => {
  const wxml = read('pages/index/index.wxml')
  const cardStart = wxml.indexOf('<view class="banner-card"')
  const swiperStart = wxml.indexOf('<swiper', cardStart)
  const swiperEnd = wxml.indexOf('</swiper>', swiperStart)
  assert.ok(cardStart >= 0 && swiperStart > cardStart && swiperEnd > swiperStart, 'Banner 结构需为 banner-card > swiper')
  const swiperBlock = wxml.slice(swiperStart, swiperEnd)
  assert.ok(swiperBlock.includes('indicator-dots'), '轮播圆点保留在 swiper（图片区）内')
  assert.ok(swiperBlock.includes('bindchange="onBannerChange"'), 'swiper 需同步外部标题索引')
  assert.ok(swiperBlock.includes('class="banner-media"'), '图片需有独立裁剪容器')
  assert.ok(swiperBlock.includes('class="banner-image"'))
  assert.ok(!swiperBlock.includes('banner-title'), '标题卡不得留在 swiper 内与圆点叠层')
  const titleIndex = wxml.indexOf('class="banner-title"', swiperEnd)
  assert.ok(titleIndex > swiperEnd, '标题卡必须独立渲染在 swiper 之后')
  assert.ok(wxml.includes('{{banners[bannerIndex].title}}'), '标题卡展示当前轮播项标题')

  const css = read('pages/index/index.wxss')
  assert.match(block(css, '.banner-card'), /overflow:\s*hidden;/)
  const swiperCss = block(css, '.banner-swiper')
  const media = block(css, '.banner-media')
  const image = block(css, '.banner-image')
  assert.match(swiperCss, /height:\s*240rpx;/, 'swiper 固定高度（图片区比例固定）')
  assert.match(media, /width:\s*100%;/)
  assert.match(media, /height:\s*240rpx;/, '图片容器固定比例高度')
  assert.match(media, /overflow:\s*hidden;/, '图片容器必须裁剪溢出')
  assert.match(image, /display:\s*block;/)
  assert.match(image, /width:\s*100%;/)
  assert.match(image, /height:\s*100%;/, '图片必须贴合容器高度，不得溢出压标题')
  const title = block(css, '.banner-title')
  assert.ok(!/position:\s*absolute/.test(title), '标题卡需独立占位，不得绝对定位叠在图片上')
})

test('P0 Banner 行为：轮播切换同步标题索引，标题与图片均按当前项跳转', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadIndexPage({
    fetchMe: async () => makeMe(),
    fetchCustomerProfile: async () => ({ company_name: '上海胡记烟酒商行' }),
    fetchHomeLayout: async () => ({
      banners: [makeBanner(1, '果味补给站', 'member-day'), makeBanner(2, '第二期', 'featured')],
      nav_items: [],
      popup_ads: [],
      notices: [],
      pages: [],
    }),
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
  })
  await page.refresh()
  tickSkeletonExit(t)
  await page.loadHomeContent()
  await flush()
  assert.equal(page.data.banners.length, 2)
  assert.equal(page.data.bannerIndex, 0)
  assert.equal(page.data.banners[0].image_path, 'wxfile://tmp/10.png')

  page.onBannerChange({ detail: { current: 1 } })
  assert.equal(page.data.bannerIndex, 1, '轮播切换后标题卡索引需同步')
  page.onBannerChange({ detail: { current: 9 } })
  assert.equal(page.data.bannerIndex, 1, '越界索引忽略')

  wxState.navigateTo = []
  page.onBannerTap({ currentTarget: { dataset: { index: page.data.bannerIndex } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/pages/marketing/page/index?slug=featured')

  // 重新加载运营位时索引复位，避免标题卡越界
  await page.loadBanners()
  await flush()
  assert.equal(page.data.bannerIndex, 0)
})

// ---------- 4. 首页角色卡客户名 ----------

test('P0 角色卡：展示 /customers/me 的 company_name（上海胡记烟酒商行），模板回退身份编码', async (t) => {
  setupTimers(t)
  resetWx()
  let profileCalls = 0
  const { page } = loadIndexPage({
    fetchMe: async () => makeMe({ identity_code: 'KH0001', identity_kind: 'customer' }),
    fetchCustomerProfile: async () => {
      profileCalls += 1
      return {
        customer_id: 1,
        status: 'approved',
        company_name: '上海胡记烟酒商行',
        store_short_name: '',
        group_name: '',
        contact_name: '胡老板',
        phone: '13800138000',
      }
    },
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
    downloadPublicImage: async () => '',
  })
  await page.refresh()
  tickSkeletonExit(t)
  await flush()
  assert.equal(profileCalls, 1, '客户角色应调用 /customers/me 取客户名')
  assert.equal(page.data.customerName, '上海胡记烟酒商行')
  assert.equal(page.data.identityCode, 'KH0001')
  assert.equal(page.data.errorMessage, '')

  const wxml = read('pages/index/index.wxml')
  assert.ok(wxml.includes('{{customerName || identityCode}}'), '角色卡主标题优先展示客户名，缺失回退身份编码')
  assert.ok(wxml.includes("{{customerName ? identityCode + ' · ' : ''}}{{identityText}}"), '副标题在有客户名时保留身份编码与角色')
  assert.ok(read('pages/index/index.ts').includes('fetchCustomerProfile'), '客户名来源为 /customers/me（fetchCustomerProfile）')
})

test('P0 角色卡：客户档案缺失/失败回退身份编码，不阻断首页；非客户角色不请求客户档案', async (t) => {
  setupTimers(t)
  resetWx()
  const failed = loadIndexPage({
    fetchMe: async () => makeMe({ identity_code: 'KH0001', identity_kind: 'customer' }),
    fetchCustomerProfile: async () => {
      const error = new Error('客户档案不存在')
      error.status = 404
      throw error
    },
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
    downloadPublicImage: async () => '',
  })
  await failed.page.refresh()
  tickSkeletonExit(t)
  await flush()
  assert.equal(failed.page.data.loggedIn, true)
  assert.equal(failed.page.data.customerName, '')
  assert.equal(failed.page.data.errorMessage, '')

  resetWx()
  let salespersonProfileCalls = 0
  const salesperson = loadIndexPage({
    fetchMe: async () =>
      makeMe({ identity_code: 'YW0001', identity_kind: 'salesperson', group_name: '一组' }),
    fetchCustomerProfile: async () => {
      salespersonProfileCalls += 1
      return { company_name: '不应出现' }
    },
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
    downloadPublicImage: async () => '',
  })
  await salesperson.page.refresh()
  tickSkeletonExit(t)
  await flush()
  assert.equal(salesperson.page.data.loggedIn, true)
  assert.equal(salesperson.page.data.customerName, '')
  assert.equal(salespersonProfileCalls, 0, '非客户角色不得请求 /customers/me')
})

test('P0 角色卡：退出登录清空客户名', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadIndexPage({
    fetchMe: async () => makeMe({ identity_kind: 'customer' }),
    fetchCustomerProfile: async () => ({ company_name: '上海胡记烟酒商行' }),
    fetchProducts: async () => ({ items: [], page: { page: 1, page_size: 6, total: 0 } }),
    downloadPublicImage: async () => '',
  })
  await page.refresh()
  tickSkeletonExit(t)
  await flush()
  assert.equal(page.data.customerName, '上海胡记烟酒商行')
  page.onLogout()
  await flush()
  assert.equal(page.data.customerName, '')
  assert.equal(page.data.loggedIn, false)
})
