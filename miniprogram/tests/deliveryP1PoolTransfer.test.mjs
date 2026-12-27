/**
 * 配送员端 P1：大厅池内只读详情接线 + 转单接收方盲接字段展示（node --test）。
 *
 * 口径：
 * - C17 裁决：大厅详情只读复用任务详情字段（任务号、客户/门店简称、地址、件数、金额、
 *   要求时间、备注等）并隐藏客户手机号；底部保留抢单动作或返回；
 * - 盲接字段集：任务号 / 客户简称 / 地址 / 件数 / 金额，隐藏电话；接收/拒绝动作不变。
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
  redirectTo: [],
  navigateBack: [],
  clipboard: [],
  stopPullDown: 0,
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  navigateTo: (options) => wxState.navigateTo.push(options),
  redirectTo: (options) => wxState.redirectTo.push(options),
  navigateBack: (options) => wxState.navigateBack.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: '', reduceMotion: false } })

function resetWx() {
  wxState.toast = []
  wxState.navigateTo = []
  wxState.redirectTo = []
  wxState.navigateBack = []
  wxState.clipboard = []
  wxState.stopPullDown = 0
}

function makeRequestStub() {
  let keySeq = 0
  return {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: error && error.request_id ? error.request_id : 'req-test',
    }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
    isSessionTerminated: () => false,
    newIdempotencyKey: (prefix) => {
      keySeq += 1
      return `${prefix}-key-${keySeq}`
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
        calls[prop] = calls[prop] || []
        calls[prop].push(args)
        return fn(...args)
      }
    },
  })
  return { api, calls }
}

function loadPage(relPath, { api }) {
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), {
    'utils/api': api,
    'utils/request': makeRequestStub(),
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return page
}

async function flush() {
  for (let i = 0; i < 30; i += 1) await Promise.resolve()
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

function setupTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 0 })
  t.after(() => t.mock.timers.reset())
}

function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

function makePoolDetail(overrides = {}) {
  return {
    task_no: 'SH20261215001',
    order_no: 'XS20261215001',
    status: 'pending_grab',
    warehouse_name: '深圳仓',
    customer_company: '甲便利店有限公司',
    store_short_name: '甲便利店',
    receiver: '张三',
    // 后端按 C17 隐藏客户手机号，固定返回 null；测试额外放一个假号验证页面绝不映射。
    receiver_phone: '13900001111',
    receiver_address: '科技南路 16 号',
    delivery_area: '南山区 · 科技园',
    expected_slot: 'am',
    box_count: 4,
    estimated_weight_kg: 15,
    receivable_cent: 1000,
    courier_fee_cent: 2400,
    remark: '请于上午送达',
    allowed_actions: ['unpublish', 'grab'],
    items: [
      { order_item_id: 11, product_name: '青屿小麦啤酒', spec_text: '500ml×12', unit_name: '箱', qty: 4, image_key: null },
    ],
    ...overrides,
  }
}

function makeTask(overrides = {}) {
  return {
    task_no: 'SH20261215001',
    order_no: 'XS20261215001',
    status: 'pending_delivery',
    warehouse_name: '深圳仓',
    customer_company: '甲便利店有限公司',
    store_short_name: '甲便利店',
    receiver: '张三',
    receiver_phone: '13900001111',
    receiver_address: '科技南路 16 号',
    delivery_area: '南山区 · 科技园',
    expected_slot: 'am',
    box_count: 4,
    estimated_weight_kg: 15,
    distance_km: 4.2,
    eta_minutes: 15,
    receivable_cent: 1000,
    courier_fee_cent: 2400,
    courier_id: 1,
    courier_name: '李四',
    courier_phone: '13800000001',
    abnormal_reason: null,
    remark: '',
    version: 1,
    allowed_actions: ['start', 'transfer'],
    ...overrides,
  }
}

function makeDetail(overrides = {}) {
  return {
    ...makeTask(),
    recovery_cent: 0,
    collected_cent: 0,
    grab_published_at: null,
    started_at: null,
    signed_at: null,
    items: [{ order_item_id: 11, product_name: '青屿小麦啤酒', spec_text: '500ml×12', unit_name: '箱', qty: 4, image_key: null }],
    transfers: [],
    sign: null,
    transfer_candidates: [],
    ...overrides,
  }
}

// ---------- 接线与静态守卫 ----------

test('P1 静态：池详情路由/入口接线、隐藏电话、盲接字段与文案锚点', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')
  const appJson = JSON.parse(read('app.json'))
  const delivery = appJson.subPackages.find((item) => item.root === 'packages/delivery')
  assert.ok(delivery.pages.includes('pages/pool/detail/index'), 'app.json 需注册池详情页')

  const poolTs = read('packages/delivery/pages/pool/index.ts')
  const poolWxml = read('packages/delivery/pages/pool/index.wxml')
  assert.ok(poolTs.includes('onOpenDetail'), '大厅列表需提供进入池详情的处理函数')
  assert.ok(poolTs.includes('/packages/delivery/pages/pool/detail/index?task_no='), '大厅需跳转池详情')
  assert.ok(poolWxml.includes('bindtap="onOpenDetail"'), '大厅卡片需有「详情」入口')
  assert.ok(poolWxml.includes('bindtap="onGrab"'), '大厅既有抢单入口保留')
  assert.ok(poolWxml.includes('领取后可见'), '大厅卡片手机号位显示「领取后可见」占位')
  assert.ok(!/receiver_phone|\bphone\b/.test(poolWxml), '大厅列表 WXML 不得展示客户手机号')
  assert.ok(!/\.receiver_phone/.test(poolTs), '大厅列表 TS 不得映射客户手机号')

  const detailTs = read('packages/delivery/pages/pool/detail/index.ts')
  const detailWxml = read('packages/delivery/pages/pool/detail/index.wxml')
  const detailWxss = read('packages/delivery/pages/pool/detail/index.wxss')
  const detailJson = JSON.parse(read('packages/delivery/pages/pool/detail/index.json'))
  assert.equal(detailJson.navigationBarTitleText, '抢单详情', '池详情标题必须为「抢单详情」')
  assert.ok(detailTs.includes('fetchPoolTaskDetail'), '池详情页需调用 pool-detail 接口')
  assert.ok(detailTs.includes('grabTask'), '池详情底部抢单复用既有 grabTask')
  assert.ok(detailTs.includes('can_grab'), '池详情按 allowed_actions 判断可抢')
  assert.ok(detailWxml.includes('任务号'))
  assert.ok(detailWxml.includes('客户公司'), '池详情客户公司恒显（与任务详情一致）')
  assert.ok(detailWxml.includes('{{detail.customer_company}}'))
  assert.ok(detailWxml.includes('门店简称'), '池详情门店简称条件显')
  assert.ok(detailWxml.includes('wx:if="{{detail.store_short_name}}"'))
  assert.ok(!detailWxml.includes('客户/门店'), '池详情不得再用「客户/门店」重复行')
  assert.ok(detailWxml.includes('取送地址'))
  assert.ok(detailWxml.includes('期望时段'))
  assert.ok(!detailWxml.includes('要求时间'), '字段标签统一为「期望时段」')
  assert.ok(detailWxml.includes('件数 / 估重'))
  assert.ok(detailWxml.includes('备注'))
  assert.ok(detailWxml.includes('缺少任务号') && detailWxml.includes('返回大厅'), 'task_no 缺失给「返回大厅」出口')
  assert.ok(detailWxml.includes('bar-error'), '抢单失败反馈就近（底栏内联错误）')
  assert.ok(!detailWxml.includes('error-box'), '池详情不再使用页首 error-box')
  assert.ok(detailWxml.includes('bindtap="onGrab"'), '底部保留抢单动作')
  assert.ok(detailWxml.includes('bindtap="goBack"'), '底部保留返回')
  assert.ok(!/receiver_phone|phone/.test(detailWxml), '池详情 WXML 不得展示手机号字段')
  assert.ok(!/\.receiver_phone/.test(detailTs), '池详情 TS 不得映射手机号')
  assert.ok(!/#[0-9a-fA-F]{3,6}/.test(detailWxss), '池详情样式不得硬编码色值')
  assert.ok(!detailWxml.includes('暂无'), '池详情不得出现「暂无」类文案')

  const apiTs = read('utils/api.ts')
  assert.ok(apiTs.includes('/pool-detail'), 'api.ts 需封装 pool-detail')
  assert.ok(apiTs.includes('receiver_phone: null'), 'PoolTaskDetail 类型明确手机号固定 null')

  const transferWxml = read('packages/delivery/pages/transfer/index.wxml')
  const transferTs = read('packages/delivery/pages/transfer/index.ts')
  assert.ok(transferWxml.includes('客户'))
  assert.ok(transferWxml.includes('地址：'))
  assert.ok(transferWxml.includes('summary_text'))
  assert.ok(transferWxml.includes('bindtap="onReject"') && transferWxml.includes('bindtap="onAccept"'))
  assert.ok(!/receiver_phone|\bphone\b/.test(transferWxml), '待确认行不得展示手机号字段')
  assert.ok(!/receiver_phone|\bphone\b/.test(transferTs), '待确认页不得映射电话字段')
  assert.ok(transferTs.includes('store_short_name') && transferTs.includes('customer_company'))
  assert.ok(transferTs.includes('receiver_address') && transferTs.includes('box_count') && transferTs.includes('receivable_cent'))
})

test('P1 接线：大厅卡片「详情」跳转池详情；任务详情补门店简称与备注展示', async (t) => {
  setupTimers(t)
  resetWx()
  const { api } = makeApi({
    fetchDeliveryTasks: async () => ({
      items: [makeTask({ status: 'pending_grab', allowed_actions: ['grab'] })],
      meta: { page: 1, page_size: 20, total: 1 },
    }),
  })
  const pool = loadPage('packages/delivery/pages/pool/index.ts', { api })
  pool.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(pool.data.items.length, 1)
  assert.equal(JSON.stringify(pool.data).includes('13900001111'), false, '大厅列表页面数据不得包含手机号')
  assert.equal('receiver_phone' in pool.data.items[0], false, '大厅列表视图不映射 receiver_phone')
  pool.onOpenDetail({ currentTarget: { dataset: { taskNo: 'SH/2026 01' } } })
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/delivery/pages/pool/detail/index?task_no=SH%2F2026%2001')

  const { api: detailApi } = makeApi({
    fetchCourierTask: async () => makeDetail({ remark: '配送备注', store_short_name: '甲店' }),
  })
  const detail = loadPage('packages/delivery/pages/task/detail/index.ts', { api: detailApi })
  detail.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(detail.data.detail.store_short_name, '甲店')
  assert.equal(detail.data.detail.remark_text, '配送备注')
})

// ---------- 池详情页行为 ----------

test('P1 池详情：展示任务详情字段与备注、隐藏手机号；底部可抢单/返回', async (t) => {
  setupTimers(t)
  resetWx()
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => makePoolDetail(),
    grabTask: async () => makeTask({ status: 'pending_delivery' }),
  })
  const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.skeletonState, 'done')
  const view = page.data.detail
  assert.equal(view.task_no, 'SH20261215001')
  assert.equal(view.customer_company, '甲便利店有限公司', '客户公司恒显（不因优先简称而丢失）')
  assert.equal(view.store_short_name, '甲便利店', '门店简称单独字段')
  assert.equal('customer_name' in view, false, '不再映射混合的 customer_name')
  assert.equal(view.receiver_address, '科技南路 16 号')
  assert.equal(view.box_text, '4 件')
  assert.equal(view.amount_text, '¥10.00')
  assert.equal(view.slot_text, '上午')
  assert.equal(view.remark_text, '请于上午送达')
  assert.equal(view.courier_fee_text, '¥24.00')
  assert.equal(view.can_grab, true)
  assert.equal(JSON.stringify(page.data).includes('13900001111'), false, '页面数据不得包含客户手机号')
  assert.equal(JSON.stringify(page.data).includes('receiver_phone'), false, '页面视图不映射 phone 字段')

  // 门店简称为空时客户公司仍恒显、门店简称行条件隐藏
  const fallback = loadPage('packages/delivery/pages/pool/detail/index.ts', {
    api: makeApi({ fetchPoolTaskDetail: async () => makePoolDetail({ store_short_name: '' }) }).api,
  })
  fallback.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(fallback.data.detail.customer_company, '甲便利店有限公司')
  assert.equal(fallback.data.detail.store_short_name, '')

  // 返回
  page.goBack()
  assert.equal(wxState.navigateBack.at(-1).delta, 1)

  // 抢单成功 → 跳任务详情（恰好一次）
  const redirectsBefore = wxState.redirectTo.length
  await page.onGrab()
  await flush()
  assert.equal(wxState.redirectTo.length, redirectsBefore + 1, '抢单成功只允许一次跳转')
  assert.equal(wxState.redirectTo.at(-1).url, '/packages/delivery/pages/task/detail/index?task_no=SH20261215001')
})

test('P1 池详情：抢单网络失败保留幂等键重试复用；409 刷新后不可抢态', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'fail'
  const grabCalls = []
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => makePoolDetail(),
    grabTask: async (taskNo, key) => {
      grabCalls.push({ taskNo, key })
      if (mode === 'fail') throw new Error('网络异常')
      if (mode === 'conflict') {
        const error = new Error('已被抢走')
        error.status = 409
        error.current_status = 'pending_delivery'
        error.allowed_actions = ['start', 'transfer']
        throw error
      }
      return makeTask({ status: 'pending_delivery' })
    },
  })
  const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)

  await page.onGrab()
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.grabbing, false)
  const firstKey = page.data.grabKey
  assert.ok(firstKey !== '')

  mode = 'ok'
  await page.onGrab()
  assert.equal(grabCalls.length, 2)
  assert.equal(grabCalls[1].key, firstKey, '同一次重试必须复用幂等键')
  assert.equal(wxState.redirectTo.length, 1, '失败重试成功后跳转恰好一次')
  assert.equal(wxState.redirectTo[0].url, '/packages/delivery/pages/task/detail/index?task_no=SH20261215001')

  // 另一实例：抢单 409 → 刷新详情拿到 409 → 进入不可抢态，可返回大厅
  mode = 'conflict'
  let detailMode = 'ok'
  const conflictApi = makeApi({
    fetchPoolTaskDetail: async () => {
      if (detailMode === 'conflict') {
        const error = new Error('已不可抢')
        error.status = 409
        error.current_status = 'pending_delivery'
        error.allowed_actions = ['start']
        throw error
      }
      return makePoolDetail()
    },
    grabTask: async () => {
      detailMode = 'conflict'
      const error = new Error('已被抢走')
      error.status = 409
      error.current_status = 'pending_delivery'
      error.allowed_actions = ['start', 'transfer']
      throw error
    },
  }).api
  const conflictPage = loadPage('packages/delivery/pages/pool/detail/index.ts', { api: conflictApi })
  conflictPage.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  await conflictPage.onGrab()
  await flush()
  assert.equal(conflictPage.data.unavailable, true)
  assert.ok(conflictPage.data.unavailableMessage.includes('待配送'))
  assert.equal(conflictPage.data.detail, null)
})

test('P1 池详情：加载失败 E6/离线 E7 与超时后下拉重试恢复', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'failed'
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => {
      if (mode === 'failed') throw new Error('网络异常')
      if (mode === 'offline') {
        const error = new Error('网络已断开')
        error.status = 0
        throw error
      }
      return makePoolDetail()
    },
  })
  const failed = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  failed.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(failed.data.loadError, '网络异常')
  assert.equal(failed.data.skeletonState, 'done')

  mode = 'offline'
  const offline = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  offline.onLoad({ task_no: 'SH20261215001' })
  await flush()
  assert.equal(offline.data.errorKind, 'offline')

  mode = 'ok'
  const refresh = offline.onPullDownRefresh()
  await flush()
  await refresh
  await flush()
  tickSkeletonExit(t)
  assert.equal(offline.data.skeletonState, 'done')
  assert.equal(offline.data.detail.task_no, 'SH20261215001')
  assert.equal(wxState.stopPullDown, 1)
})

test('P1 池详情：缺少 task_no 给返回大厅出口；grabbing 期间拦截返回；失败底栏内联且重试成功清空', async (t) => {
  setupTimers(t)
  resetWx()
  const missing = loadPage('packages/delivery/pages/pool/detail/index.ts', {
    api: makeApi({ fetchPoolTaskDetail: async () => makePoolDetail() }).api,
  })
  missing.onLoad({})
  assert.equal(missing.data.missingTaskNo, true)
  assert.equal(missing.data.loadError, '缺少任务号')
  missing.goBack()
  assert.equal(wxState.navigateBack.at(-1).delta, 1, '缺少任务号页可返回大厅')

  const pendingGrab = deferred()
  let grabMode = 'pending'
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => makePoolDetail(),
    grabTask: async () => {
      if (grabMode === 'pending') return pendingGrab.promise
      if (grabMode === 'fail') throw new Error('网络异常')
      return makeTask({ status: 'pending_delivery' })
    },
  })
  const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(page.data.detail.task_no, 'SH20261215001')

  const backBefore = wxState.navigateBack.length
  const redirectBefore = wxState.redirectTo.length
  const grabPromise = page.onGrab()
  assert.equal(page.data.grabbing, true)
  page.goBack()
  assert.equal(wxState.navigateBack.length, backBefore, '抢单进行中必须拦截返回')
  pendingGrab.resolve(makeTask({ status: 'pending_delivery' }))
  await grabPromise
  assert.equal(page.data.grabbing, false)
  assert.equal(wxState.redirectTo.length, redirectBefore + 1, '抢单成功跳转恰好一次')
  assert.equal(
    wxState.redirectTo.at(-1).url,
    '/packages/delivery/pages/task/detail/index?task_no=SH20261215001',
  )

  // 非 409 失败：错误保留在底栏内联（data.errorMessage/requestId），重试成功后清空。
  grabMode = 'fail'
  const failed = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  failed.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  await failed.onGrab()
  assert.equal(failed.data.errorMessage, '网络异常')
  assert.equal(failed.data.requestId, 'req-test')
  assert.equal(failed.data.detail.task_no, 'SH20261215001', '失败不丢详情，底栏可就近显示错误')
  grabMode = 'ok'
  failed.retry()
  await flush()
  assert.equal(failed.data.errorMessage, '', 'retry 成功后清空错误条残留')
  assert.equal(failed.data.requestId, '')
})

test('P1 池详情：抢单中系统返回（onUnload）后成功回调不再 redirectTo 任务详情', async (t) => {
  setupTimers(t)
  resetWx()
  const pendingGrab = deferred()
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => makePoolDetail(),
    grabTask: async () => pendingGrab.promise,
  })
  const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  const redirectBefore = wxState.redirectTo.length
  const grabPromise = page.onGrab()
  assert.equal(page.data.grabbing, true)
  page.onUnload()
  assert.equal(page.data.unloaded, true)
  pendingGrab.resolve(makeTask({ status: 'pending_delivery' }))
  await grabPromise
  assert.equal(wxState.redirectTo.length, redirectBefore, '已卸载不得跳转替换大厅栈')
  assert.equal(page.data.grabbing, false)
})

test('P1 池详情：抢单中系统返回后 409/403 失败回调不 toast 不刷新', async (t) => {
  setupTimers(t)
  for (const [label, buildError] of [
    [
      '409',
      () => {
        const error = new Error('conflict')
        error.status = 409
        error.current_status = 'pending_delivery'
        error.allowed_actions = ['start']
        return error
      },
    ],
    [
      '403',
      () => {
        const error = new Error('forbidden')
        error.status = 403
        return error
      },
    ],
  ]) {
    resetWx()
    const pendingGrab = deferred()
    let detailCalls = 0
    const { api } = makeApi({
      fetchPoolTaskDetail: async () => {
        detailCalls += 1
        return makePoolDetail()
      },
      grabTask: async () => pendingGrab.promise,
    })
    const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
    page.onLoad({ task_no: 'SH20261215001' })
    await flush()
    await flush()
    tickSkeletonExit(t)
    assert.equal(detailCalls, 1)
    const toastBefore = wxState.toast.length
    const grabPromise = page.onGrab()
    page.onUnload()
    pendingGrab.reject(buildError())
    await grabPromise
    await flush()
    assert.equal(wxState.toast.length, toastBefore, `${label} 已卸载后不得 toast`)
    assert.equal(detailCalls, 1, `${label} 已卸载后不得 load(true) 刷新`)
    assert.equal(page.data.grabbing, false)
  }
})

test('P1 池详情：409 缺少 current_status 使用「手慢了，该单已被抢走」兜底', async (t) => {
  setupTimers(t)
  resetWx()
  const { api } = makeApi({
    fetchPoolTaskDetail: async () => makePoolDetail(),
    grabTask: async () => {
      const error = new Error('conflict')
      error.status = 409
      error.allowed_actions = []
      throw error
    },
  })
  const page = loadPage('packages/delivery/pages/pool/detail/index.ts', { api })
  page.onLoad({ task_no: 'SH20261215001' })
  await flush()
  await flush()
  tickSkeletonExit(t)
  await page.onGrab()
  assert.equal(wxState.toast.at(-1).title, '手慢了，该单已被抢走')
})

test('P1 大厅：列表隐藏手机号；抢单进行中禁用全部卡片动作并给轻提示', async (t) => {
  setupTimers(t)
  resetWx()
  const pendingGrab = deferred()
  const { api } = makeApi({
    fetchDeliveryTasks: async () => ({
      items: [makeTask({ status: 'pending_grab', allowed_actions: ['grab'] })],
      meta: { page: 1, page_size: 20, total: 1 },
    }),
    grabTask: async () => pendingGrab.promise,
  })
  const pool = loadPage('packages/delivery/pages/pool/index.ts', { api })
  pool.onShow()
  await flush()
  await flush()
  tickSkeletonExit(t)
  assert.equal(JSON.stringify(pool.data).includes('13900001111'), false, '大厅列表数据不得含手机号')
  assert.equal(pool.data.items[0].receiver_phone, undefined, '大厅列表视图不映射手机号')

  const navBefore = wxState.navigateTo.length
  const grabPromise = pool.onGrab({ currentTarget: { dataset: { taskNo: 'SH20261215001' } } })
  await flush()
  assert.equal(pool.data.grabbingTaskNo, 'SH20261215001')
  pool.onOpenDetail({ currentTarget: { dataset: { taskNo: 'SH20261215001' } } })
  assert.equal(wxState.navigateTo.length, navBefore, '抢单进行中不得进入详情叠栈')
  assert.equal(wxState.toast.at(-1).title, '抢单处理中，请稍候')
  pool.onGrab({ currentTarget: { dataset: { taskNo: 'SH-OTHER' } } })
  assert.equal(wxState.toast.at(-1).title, '抢单处理中，请稍候', '被吞点击给轻提示')
  pendingGrab.resolve(makeTask({ status: 'pending_delivery' }))
  await grabPromise
  assert.equal(pool.data.grabbingTaskNo, '')
})

test('P1 转单：409 空 current_status 不拼空括号，allowed_actions 英文枚举中文化', async (t) => {
  setupTimers(t)
  resetWx()
  const { api } = makeApi({
    fetchIncomingTransfers: async () => [
      {
        request_id: 15,
        task_no: 'SH20261215015',
        from_courier_id: 4,
        from_courier_name: '赵六',
        reason: '顺路',
        status: 'pending',
        created_at: '2026-12-26T01:00:00Z',
        customer_company: '甲便利店有限公司',
        store_short_name: '甲便利店',
        receiver_address: '科技南路 16 号',
        box_count: 4,
        receivable_cent: 1000,
      },
    ],
    rejectTransfer: async () => {
      const error = new Error('conflict')
      error.status = 409
      error.allowed_actions = ['start', 'transfer']
      throw error
    },
  })
  const page = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  page.onLoad({})
  await flush()
  await page.decide(15, false)
  const message = page.data.errorMessage
  assert.ok(message.includes('已变更'), `current_status 缺失不能用空括号：${message}`)
  assert.ok(message.includes('开始配送') && message.includes('转单'), `allowed_actions 需中文化：${message}`)
  assert.ok(!message.includes('「」'), `不得出现空括号：${message}`)
  assert.ok(!message.includes('start') && !message.includes('transfer'), `不得暴露英文枚举：${message}`)
})

// ---------- 转单接收方盲接 ----------

test('P1 盲接：待确认转单展示任务号/客户简称/地址/件数/金额，隐藏电话；接收/拒绝不变', async (t) => {
  setupTimers(t)
  resetWx()
  const decisionCalls = []
  const { api } = makeApi({
    fetchCourierTask: async () => makeDetail(),
    fetchIncomingTransfers: async () => [
      {
        request_id: 9,
        task_no: 'SH20261215009',
        from_courier_id: 4,
        from_courier_name: '赵六',
        reason: '顺路',
        status: 'pending',
        created_at: '2026-12-26T01:00:00Z',
        customer_company: '乙超市有限公司',
        store_short_name: '乙超市',
        receiver_address: '深南大道 100 号',
        box_count: 10,
        receivable_cent: 48000,
      },
      {
        request_id: 10,
        task_no: 'SH20261215010',
        from_courier_id: 5,
        from_courier_name: '孙七',
        reason: '急事',
        status: 'pending',
        created_at: '2026-12-26T02:00:00Z',
        customer_company: '丙商行',
        store_short_name: '',
        receiver_address: '滨海大道 8 号',
        box_count: 2,
        receivable_cent: 0,
      },
    ],
    acceptTransfer: async (id, key) => {
      decisionCalls.push({ kind: 'accept', id, key })
      return makeTask()
    },
    rejectTransfer: async (id, key) => {
      decisionCalls.push({ kind: 'reject', id, key })
      return { request_id: id, task_no: 'SH20261215009', from_courier_id: 4, to_courier_id: 1, status: 'rejected', reason: '顺路' }
    },
  })
  const page = loadPage('packages/delivery/pages/transfer/index.ts', { api })
  page.onLoad({})
  await flush()
  assert.equal(page.data.incoming.length, 2)
  const first = page.data.incoming[0]
  assert.equal(first.task_no, 'SH20261215009')
  assert.equal(first.customer_name, '乙超市')
  assert.equal(first.address, '深南大道 100 号')
  assert.equal(first.summary_text, '件数 10 件 · 金额 ¥480.00')
  const second = page.data.incoming[1]
  assert.equal(second.customer_name, '丙商行', '门店简称为空回退客户简称')
  assert.equal(second.summary_text, '件数 2 件 · 金额 在线已付')
  assert.equal(JSON.stringify(page.data).includes('13900001111'), false, '待确认页不得带入手机号')
  assert.equal(JSON.stringify(page.data).includes('receiver_phone'), false)

  page.onReject({ currentTarget: { dataset: { requestId: 9 } } })
  await flush()
  assert.equal(decisionCalls[0].kind, 'reject')
  assert.equal(decisionCalls[0].id, 9)
  assert.ok(decisionCalls[0].key !== '')
  page.onAccept({ currentTarget: { dataset: { requestId: 10 } } })
  await flush()
  assert.equal(decisionCalls[1].kind, 'accept')
  assert.equal(decisionCalls[1].id, 10)
})
