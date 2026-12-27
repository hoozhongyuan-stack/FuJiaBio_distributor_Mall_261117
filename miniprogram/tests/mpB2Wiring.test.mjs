/**
 * MP-B2 前端接线二行为断言（node --test）：
 * - API 映射：领券/领取、发票筛选（status/order_no）、客户订单 customer_id、业绩、客户详情/编辑、
 *   跟进/拜访/邀请、配送员代收、配送费新字段；
 * - 页面 handler 数据态断言：领券中心状态（已领/领完/未开始/结束）与领取幂等/409/403、
 *   我的发票筛选/分页/详情文件占位/E2/E3、客户详情资料编辑/订单分页/代客/拜访跟进、
 *   跟进与拜访表单（定位/仅相机上传/422 字段中文）、邀请占位、销售业绩、业务员工作台业绩与入口、
 *   提成筛选展开、配送员工作台代收与配送费汇总、我的配送全部 Tab、任务详情货物/配送记录、
 *   异常类型/退仓二次确认、我的配送费 tabs/待签收/逐单跳转；
 * - 静态守卫：app.json 路由与定位权限、token-only、无原生 button、无「暂无」、骨架/空态锚点。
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

// ---------- wx 桩 ----------

const JPEG_BYTES = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]).buffer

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
  previewImage: [],
  stopPullDown: 0,
  location: { ok: true, latitude: 22.543096, longitude: 114.057865, accuracy: 12.4 },
  chooseImage: { ok: true, path: '/tmp/visit.jpg' },
  photoBytes: JPEG_BYTES,
  storage: new Map(),
  keySeq: 0,
  shareMenuShow: 0,
  shareMenuHide: 0,
  shareMenuLast: '',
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
  wxState.previewImage = []
  wxState.stopPullDown = 0
  wxState.location = { ok: true, latitude: 22.543096, longitude: 114.057865, accuracy: 12.4 }
  wxState.chooseImage = { ok: true, path: '/tmp/visit.jpg' }
  wxState.photoBytes = JPEG_BYTES
  wxState.storage = new Map()
  wxState.keySeq = 0
  wxState.shareMenuShow = 0
  wxState.shareMenuHide = 0
  wxState.shareMenuLast = ''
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
  previewImage: (options) => wxState.previewImage.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown = 1
  },
  getLocation: (options) => {
    if (wxState.location.ok) {
      options.success({
        latitude: wxState.location.latitude,
        longitude: wxState.location.longitude,
        accuracy: wxState.location.accuracy,
      })
    } else if (typeof options.fail === 'function') {
      options.fail({ errMsg: 'getLocation:fail auth deny' })
    }
  },
  chooseImage: (options) => {
    if (wxState.chooseImage.ok) {
      options.success({
        tempFiles: [{ path: wxState.chooseImage.path }],
        tempFilePaths: [wxState.chooseImage.path],
      })
    } else if (typeof options.fail === 'function') {
      options.fail({ errMsg: 'chooseImage:fail' })
    }
  },
  getFileSystemManager: () => ({
    readFileSync: () => wxState.photoBytes,
  }),
  getStorageSync: (key) => (wxState.storage.has(key) ? wxState.storage.get(key) : ''),
  setStorageSync: (key, value) => {
    wxState.storage.set(key, value)
  },
  removeStorageSync: (key) => {
    wxState.storage.delete(key)
  },
  getStorageInfoSync: () => ({ keys: [...wxState.storage.keys()] }),
  showShareMenu: () => {
    wxState.shareMenuShow += 1
    wxState.shareMenuLast = 'show'
  },
  hideShareMenu: () => {
    wxState.shareMenuHide += 1
    wxState.shareMenuLast = 'hide'
  },
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}
globalThis.getApp = () => ({ globalData: { baseUrl: '', reduceMotion: false } })
globalThis.getCurrentPages = () => [{}, {}]

async function flush(rounds = 40) {
  for (let i = 0; i < rounds; i += 1) await Promise.resolve()
}

function setupTimers(t, iso = '2026-12-26T00:00:00Z') {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: new Date(iso).getTime() })
  t.after(() => t.mock.timers.reset())
}

function tickSkeletonExit(t) {
  t.mock.timers.tick(140)
  t.mock.timers.tick(160)
}

async function settle(t) {
  await flush()
  tickSkeletonExit(t)
  await flush()
}

// ---------- 会话 / API / 页面加载桩 ----------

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
  return { stub, state }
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
  return { page, calls, sessionState: session.state, sessionStub: session.stub }
}

function apiError(status, message, extra = {}) {
  return { status, message, request_id: `req-${status}`, ...extra }
}

// ---------- 测试数据工厂 ----------

function makeClaimable(overrides = {}) {
  return {
    coupon_id: 1,
    name: '满 500 减 20',
    kind: 'threshold',
    face_cent: 2000,
    threshold_cent: 50000,
    total_qty: 100,
    issued_qty: 10,
    remaining_qty: 90,
    per_user_limit: 1,
    claim_start_at: null,
    claim_end_at: null,
    valid_from: '2026-12-01T00:00:00Z',
    valid_to: '2099-12-31T15:59:00Z',
    claimed_count: 0,
    can_claim: true,
    unavailable_reason: null,
    ...overrides,
  }
}

function makeInvoiceApplication(overrides = {}) {
  return {
    application_no: 'FP202612260001',
    order_no: 'XS20261215001',
    customer_id: 9,
    title_type: 'company',
    title_name: '甲便利店有限公司',
    tax_no: '91440300MA5TEST01X',
    amount_requested_cent: 12000,
    status: 'submitted',
    reject_reason: null,
    available_cent: 30000,
    reviewed_by: null,
    reviewed_at: null,
    ...overrides,
  }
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

function makeOrderSummary(overrides = {}) {
  return {
    order_no: 'XS20261220001',
    customer_status: 'completed',
    status: 'completed',
    channel: 'self',
    company_name: '甲便利店',
    customer_id: 5,
    salesperson_id: 2,
    warehouse_id: 1,
    warehouse_name: '深圳仓',
    payment_method: 'cod',
    goods_amount_cent: 12000,
    discount_cent: 0,
    payable_cent: 12000,
    paid_cent: 12000,
    cod_overdue: false,
    pay_deadline_at: null,
    placed_at: '2026-12-20T02:00:00Z',
    item_kind_count: 2,
    total_qty: 5,
    ...overrides,
  }
}

function makeFollowUpRecord(overrides = {}) {
  return {
    follow_up_id: 1,
    customer_id: 5,
    salesperson_id: 2,
    content: '客户确认下周补货 20 箱',
    created_at: '2026-12-25T03:00:00Z',
    ...overrides,
  }
}

function makeVisitRecord(overrides = {}) {
  return {
    visit_id: 1,
    customer_id: 5,
    salesperson_id: 2,
    latitude: 22.543096,
    longitude: 114.057865,
    address_text: '南山区科技南路 16 号',
    photo_file_id: 66,
    checked_in_at: '2026-12-25T04:00:00Z',
    ...overrides,
  }
}

function makePerformance(overrides = {}) {
  return {
    as_of: '2026-12-26T02:00:00Z',
    month: '2026-12',
    today_sales_cent: 128000,
    today_order_count: 3,
    today_new_customer_count: 1,
    month_sales_cent: 6824000,
    month_order_count: 86,
    month_new_customer_count: 8,
    ...overrides,
  }
}

function makeTask(overrides = {}) {
  return {
    task_no: 'SH20261226001',
    order_no: 'XS20261220001',
    status: 'pending_delivery',
    warehouse_name: '深圳仓',
    customer_company: '甲便利店',
    receiver: '张三',
    receiver_phone: '13800138000',
    receiver_address: '南山区科技南路 16 号',
    delivery_area: '南山区',
    expected_slot: 'pm',
    box_count: 4,
    estimated_weight_kg: 18.5,
    distance_km: 5.2,
    eta_minutes: 20,
    receivable_cent: 6800,
    courier_fee_cent: 1200,
    courier_id: 2,
    courier_name: '李四',
    courier_phone: '13900139000',
    abnormal_reason: null,
    version: 1,
    allowed_actions: ['start', 'transfer'],
    ...overrides,
  }
}

function makeTaskDetail(overrides = {}) {
  return {
    ...makeTask({ status: 'delivering', allowed_actions: ['sign', 'transfer', 'reject'] }),
    recovery_cent: 0,
    collected_cent: 6800,
    grab_published_at: null,
    started_at: '2026-12-26T01:00:00Z',
    signed_at: null,
    items: [
      {
        order_item_id: 11,
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 4,
        image_key: '123',
      },
    ],
    history: [
      {
        at: '2026-12-26T00:30:00Z',
        event: 'delivery_started',
        result: '开始配送',
        operator: 'PS0001',
      },
    ],
    transfers: [],
    sign: null,
    transfer_candidates: [{ courier_id: 3, name: '王五' }],
    ...overrides,
  }
}

function makeFees(overrides = {}) {
  return {
    month: '2026-12',
    total_cent: 5000,
    settled_cent: 2000,
    pending_settle_cent: 3000,
    pending_sign_cent: 800,
    pending_sign_count: 2,
    items: [
      {
        task_no: 'SH-1',
        order_no: 'XS-1',
        signed_at: '2026-12-26T03:00:00Z',
        courier_fee_cent: 2000,
        settled: true,
        customer_company: '甲便利店',
        warehouse_name: '深圳仓',
      },
      {
        task_no: 'SH-2',
        order_no: 'XS-2',
        signed_at: '2026-12-20T03:00:00Z',
        courier_fee_cent: 3000,
        settled: false,
        customer_company: '乙超市',
        warehouse_name: '东莞仓',
      },
    ],
    pending_items: [
      {
        task_no: 'SH-P1',
        order_no: 'XS-P1',
        status: 'pending_delivery',
        courier_fee_cent: 400,
        customer_company: '丙商行',
        warehouse_name: '深圳仓',
      },
      {
        task_no: 'SH-P2',
        order_no: 'XS-P2',
        status: 'delivering',
        courier_fee_cent: 400,
        customer_company: '丁商行',
        warehouse_name: '深圳仓',
      },
    ],
    ...overrides,
  }
}

function makeTitle(overrides = {}) {
  return {
    id: 1,
    customer_id: 9,
    title_type: 'company',
    title_name: '甲便利店有限公司',
    tax_no: '91440300MA5TEST01X',
    contact_phone: '13800138000',
    ...overrides,
  }
}

function makeOrder(overrides = {}) {
  return {
    order_no: 'SO-2026-0001',
    status: 'pending_payment',
    customer_status: 'pending_payment',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 1,
    goods_amount_cent: 12000,
    discount_cent: 0,
    payable_cent: 12000,
    paid_cent: 0,
    refunded_cent: 0,
    recovery_cent: 0,
    items: [
      {
        order_item_id: 11,
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        factor_to_base: 12,
        qty: 2,
        unit_price_cent: 6000,
        price_source: 'base',
        line_amount_cent: 12000,
        discount_share_cent: 0,
        net_amount_cent: 12000,
        delivery_fee_cent: 0,
        returned_qty: 0,
        refunded_cent: 0,
        qty_received: null,
      },
    ],
    coupons: [],
    receiver: { name: '张三', phone: '13800138000', address: '南山区科技南路 16 号' },
    expected_slot: 'pm',
    pay_deadline_at: '2026-12-26T10:00:00Z',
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
    remark: null,
    allowed_actions: ['pay', 'cancel'],
    ...overrides,
  }
}

// ---------- API 映射 ----------

test('API 映射：B3 新端点与查询参数（券/发票/订单/业绩/客户/跟进拜访邀请/代收/配送费）', async () => {
  const calls = []
  const requestStub = {
    get: async (requestPath, data) => {
      calls.push({ method: 'GET', path: requestPath, data })
      return {}
    },
    post: async (requestPath, data, extra) => {
      calls.push({ method: 'POST', path: requestPath, data, extra })
      return {}
    },
    put: async (requestPath, data) => {
      calls.push({ method: 'PUT', path: requestPath, data })
      return {}
    },
    patch: async () => ({}),
    del: async (requestPath, data) => {
      calls.push({ method: 'DELETE', path: requestPath, data })
      return {}
    },
    upload: async () => ({}),
    downloadStoredFile: async () => '',
  }
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
    'utils/request': requestStub,
    'utils/session': { setIdentityKind: () => {} },
  })
  await api.fetchClaimableCoupons()
  await api.claimCoupon(7, 'coupon-key-1')
  await api.fetchMyInvoiceApplications({ status: 'issued', order_no: ' SO-1 ', page: 2, page_size: 10 })
  await api.fetchMyInvoiceApplications(3, 50)
  await api.fetchOrders({ customer_id: 9, page: 2, page_size: 10 })
  await api.fetchSalesmanPerformance()
  await api.fetchCustomerDetail(5)
  await api.updateCustomerProfile(5, {
    company_name: '甲便利店',
    store_short_name: '甲店',
    group_name: '南山组',
    contact_name: '张三',
    phone: '13800138000',
  })
  await api.fetchSalesFollowUps({ customer_id: 5, limit: 20 })
  await api.createSalesFollowUp(5, '客户确认补货')
  await api.fetchSalesVisits({ customer_id: 5, limit: 20 })
  await api.createSalesVisit({
    customer_id: 5,
    latitude: 22.5,
    longitude: 114.0,
    address_text: '南山区',
    photo_file_id: 77,
    source: 'camera',
  })
  await api.createSalesInvite({ share_target: 'home' })
  await api.fetchCourierCashCollections()
  await api.updateInvoiceTitle(4, {
    title_type: 'company',
    title_name: '新抬头有限公司',
    tax_no: '91440300MA5NEW01X',
    contact_phone: '13800138000',
  })
  await api.deleteInvoiceTitle(4)

  const findCall = (method, requestPath) =>
    calls.filter((call) => call.method === method && call.path === requestPath)

  assert.equal(findCall('GET', '/coupons')[0].data, undefined)
  assert.equal(findCall('POST', '/coupons/7/claim')[0].extra.idempotencyKey, 'coupon-key-1')
  assert.deepEqual(
    findCall('GET', '/customers/me/invoice-applications')[0].data,
    { status: 'issued', order_no: 'SO-1', page: 2, page_size: 10 },
  )
  assert.deepEqual(
    findCall('GET', '/customers/me/invoice-applications')[1].data,
    { page: 3, page_size: 50 },
  )
  assert.deepEqual(findCall('GET', '/orders')[0].data, { customer_id: 9, page: 2, page_size: 10 })
  assert.equal(findCall('GET', '/salesman/performance').length, 1)
  assert.equal(findCall('GET', '/admin/customers/5').length, 1)
  assert.deepEqual(findCall('PUT', '/admin/customers/5')[0].data, {
    company_name: '甲便利店',
    contact_name: '张三',
    phone: '13800138000',
    store_short_name: '甲店',
    group_name: '南山组',
  })
  assert.deepEqual(findCall('GET', '/sales/follow-ups')[0].data, { customer_id: 5, limit: 20 })
  assert.deepEqual(findCall('POST', '/sales/follow-ups')[0].data, {
    customer_id: 5,
    content: '客户确认补货',
  })
  assert.deepEqual(findCall('GET', '/sales/visits')[0].data, { customer_id: 5, limit: 20 })
  assert.deepEqual(findCall('POST', '/sales/visits')[0].data, {
    customer_id: 5,
    latitude: 22.5,
    longitude: 114.0,
    address_text: '南山区',
    photo_file_id: 77,
    source: 'camera',
  })
  assert.deepEqual(findCall('POST', '/sales/invites')[0].data, { share_target: 'home' })
  assert.equal(findCall('GET', '/couriers/me/cash-collections').length, 1)
  assert.deepEqual(findCall('PUT', '/customers/me/invoice-titles/4')[0].data, {
    title_type: 'company',
    title_name: '新抬头有限公司',
    tax_no: '91440300MA5NEW01X',
    contact_phone: '13800138000',
  })
  assert.equal(findCall('DELETE', '/customers/me/invoice-titles/4').length, 1)
})

test('API 映射：客户注册申请仅在携带邀请 token 时传 invite_token', async () => {
  const calls = []
  const requestStub = {
    get: async () => ({}),
    post: async (requestPath, data) => {
      calls.push({ path: requestPath, data })
      return {}
    },
    put: async () => ({}),
    patch: async () => ({}),
    del: async () => ({}),
    upload: async () => ({}),
    downloadStoredFile: async () => '',
  }
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), {
    'utils/request': requestStub,
    'utils/session': { setIdentityKind: () => {} },
  })
  await api.submitCustomerApplication({
    company_name: '甲便利店',
    contact_name: '张三',
    phone: '13800138000',
    invite_token: ' inv-token-1 ',
  })
  await api.submitCustomerApplication({
    company_name: '甲便利店',
    contact_name: '张三',
    phone: '13800138000',
  })
  await api.submitCustomerApplication({
    company_name: '甲便利店',
    contact_name: '张三',
    phone: '13800138000',
    invite_token: '   ',
  })
  await api.resolveInvite('inv-token-1')
  assert.deepEqual(calls[0], {
    path: '/customers/applications',
    data: {
      company_name: '甲便利店',
      contact_name: '张三',
      phone: '13800138000',
      invite_token: 'inv-token-1',
    },
  })
  assert.equal('invite_token' in calls[1].data, false, '未携带邀请时不传 invite_token')
  assert.equal('invite_token' in calls[2].data, false, '空白邀请 token 不传')
  assert.deepEqual(calls[3], { path: '/invites/inv-token-1/resolve', data: undefined })
})

// ---------- MP-P08 领券中心 ----------

test('领券中心：可领/已领/已领完/未开始/已结束状态推导、空态与 403', async (t) => {
  setupTimers(t)
  resetWx()
  const items = [
    makeClaimable({ coupon_id: 1 }),
    makeClaimable({
      coupon_id: 2,
      can_claim: false,
      claimed_count: 1,
      per_user_limit: 1,
      unavailable_reason: '已达每人限领',
    }),
    makeClaimable({
      coupon_id: 3,
      can_claim: false,
      remaining_qty: 0,
      unavailable_reason: '已领完',
    }),
    makeClaimable({
      coupon_id: 4,
      can_claim: false,
      claim_start_at: '2099-01-01T00:00:00Z',
    }),
    makeClaimable({
      coupon_id: 5,
      can_claim: false,
      valid_to: '2020-01-01T00:00:00Z',
    }),
  ]
  const { page } = loadPage('pages/coupon/center/index.ts', {
    fetchClaimableCoupons: async () => ({ items }),
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.loaded, true)
  assert.deepEqual(
    page.data.items.map((item) => [item.coupon_id, item.state, item.action_text, item.disabled]),
    [
      [1, 'claimable', '立即领取', false],
      [2, 'claimed', '已领取', true],
      [3, 'sold_out', '已领完', true],
      [4, 'not_started', '未开始', true],
      [5, 'ended', '已结束', true],
    ],
  )
  assert.equal(page.data.items[0].face_text, '20.00')
  assert.equal(page.data.items[0].threshold_text, '满 500.00 元可用')

  resetWx()
  const empty = loadPage('pages/coupon/center/index.ts', {
    fetchClaimableCoupons: async () => ({ items: [] }),
  })
  empty.page.onLoad()
  await settle(t)
  assert.equal(empty.page.data.loaded, true)
  assert.equal(empty.page.data.items.length, 0)

  resetWx()
  const forbidden = loadPage('pages/coupon/center/index.ts', {
    fetchClaimableCoupons: async () => {
      throw apiError(403, '当前会话不是客户身份')
    },
  })
  forbidden.page.onLoad()
  await settle(t)
  assert.equal(forbidden.page.data.forbidden, true)
  assert.equal(forbidden.page.data.loaded, false)
})

test('领券中心领取：成功刷新；网络失败复用幂等键，409 清键并提示刷新', async (t) => {
  setupTimers(t)
  resetWx()
  const keys = []
  let listCalls = 0
  let claimMode = 'ok'
  const { page, calls } = loadPage('pages/coupon/center/index.ts', {
    fetchClaimableCoupons: async () => {
      listCalls += 1
      return {
        items: [
          makeClaimable({
            coupon_id: 1,
            can_claim: listCalls === 1 ? true : false,
            claimed_count: listCalls === 1 ? 0 : 1,
            unavailable_reason: listCalls === 1 ? null : '已达每人限领',
          }),
        ],
      }
    },
    claimCoupon: async (couponId, key) => {
      keys.push({ couponId, key })
      if (claimMode === 'net') throw apiError(500, '服务暂时不可用')
      if (claimMode === 'conflict') throw apiError(409, '已领完')
      if (claimMode === 'paused') {
        throw apiError(409, '', { current_status: 'paused', allowed_actions: ['claim'] })
      }
      return { coupon_instance_id: 9, coupon_id: couponId }
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.items[0].state, 'claimable')

  claimMode = 'ok'
  await page.onClaim({ currentTarget: { dataset: { id: 1 } } })
  await flush()
  assert.equal(calls.claimCoupon, 1)
  assert.equal(keys[0].couponId, 1)
  assert.equal(page.data.items[0].state, 'claimed')
  assert.equal(page.data.claimingId, 0)
  assert.equal(page.data.claimKey, '')
  assert.equal(wxState.toast.at(-1).title, '领取成功')

  // 再次可领时网络失败：保留同一把幂等键重试
  page.setData({
    items: [
      {
        ...page.data.items[0],
        can_claim: true,
        state: 'claimable',
        action_text: '立即领取',
        disabled: false,
        reason: '',
      },
    ],
  })
  claimMode = 'net'
  await page.onClaim({ currentTarget: { dataset: { id: 1 } } })
  const firstKey = page.data.claimKey
  assert.notEqual(firstKey, '')
  assert.equal(page.data.claimingId, 0)
  assert.equal(page.data.claimError, '服务暂时不可用')
  await page.onClaim({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(keys[1].key, firstKey)
  assert.equal(keys[2].key, firstKey)
  assert.equal(calls.claimCoupon, 3)

  claimMode = 'conflict'
  await page.onClaim({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.claimKey, '')
  assert.equal(page.data.claimError, '已领完')
  assert.equal(page.data.claimingId, 0)

  // 409 读取顶层 current_status / allowed_actions，不猜状态
  page.setData({
    items: [
      {
        ...page.data.items[0],
        can_claim: true,
        state: 'claimable',
        action_text: '立即领取',
        disabled: false,
        reason: '',
      },
    ],
  })
  claimMode = 'paused'
  await page.onClaim({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.claimKey, '')
  assert.equal(page.data.claimConflictStatus, 'paused')
  assert.deepEqual(page.data.claimAllowedActions, ['claim'])
  assert.match(page.data.claimError, /已暂停/)
  assert.equal(page.data.claimingId, 0)
})

// ---------- MP-P14 我的发票 ----------

test('我的发票：列表加载、status Tab、order_no 筛选、E2 清空、分页与详情文件占位', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async (query) => {
      queries.push(query)
      if (query.page === 2) {
        return {
          items: [makeInvoiceApplication({ application_no: 'FP2', order_no: 'XS2' })],
          page: { page: 2, page_size: 20, total: 2 },
        }
      }
      if (query.status === 'issued') {
        return { items: [], page: { page: 1, page_size: 20, total: 0 } }
      }
      return {
        items: [makeInvoiceApplication()],
        page: { page: 1, page_size: 20, total: 2 },
      }
    },
  })
  page.onLoad()
  await settle(t)
  assert.deepEqual(queries[0], { status: '', order_no: '', page: 1, page_size: 20 })
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].status_text, '已提交')
  assert.equal(page.data.items[0].amount_text, '120.00')
  assert.equal(page.data.total, 2)
  assert.equal(page.data.finished, false)

  await page.loadMore()
  assert.equal(queries[1].page, 2)
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.finished, true)

  page.onOpenDetail({ currentTarget: { dataset: { no: 'FP202612260001' } } })
  assert.equal(page.data.detailVisible, true)
  assert.equal(page.data.detailItem.order_no, 'XS20261215001')
  assert.ok(page.data.fileNotice.includes('占位'))
  page.onFileEntry()
  assert.equal(wxState.toast.at(-1).title, '发票文件下载后续开放')
  page.closeDetail()
  assert.equal(page.data.detailVisible, false)

  page.onTabTap({ currentTarget: { dataset: { key: 'issued' } } })
  await settle(t)
  assert.equal(queries[2].status, 'issued')
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.hasActiveFilters, true)
  assert.equal(page.data.emptyText, '还没有已开具的发票申请')

  page.onClearFilters()
  await settle(t)
  assert.equal(queries[3].status, '')
  assert.equal(page.data.hasActiveFilters, false)

  page.onOrderNoInput({ detail: { value: '  XS20261215001  ' } })
  page.onSearch()
  await settle(t)
  assert.equal(queries[4].order_no, 'XS20261215001')
  assert.equal(queries[4].page, 1)
})

test('我的发票：403 走 E3；首次失败 E6 可重试', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'fail'
  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => {
      if (mode === 'fail') throw apiError(500, '服务暂时不可用')
      if (mode === 'forbidden') throw apiError(403, '仅客户本人')
      return { items: [makeInvoiceApplication()], page: { page: 1, page_size: 20, total: 1 } }
    },
  })
  page.onLoad()
  await flush()
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '服务暂时不可用')
  tickSkeletonExit(t)
  assert.equal(page.data.loaded, false)

  mode = 'forbidden'
  page.retry()
  await settle(t)
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.loaded, false)

  mode = 'ok'
  page.retry()
  await settle(t)
  assert.equal(page.data.forbidden, false)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.items.length, 1)
})

// ---------- MP-P18 客户详情 ----------

test('客户详情：资料/地址/跟进拜访、客户订单分页与空态、代客与拜访跟进入口', async (t) => {
  setupTimers(t)
  resetWx()
  const orderQueries = []
  const { page, sessionState } = loadPage(
    'packages/salesman/pages/customer/detail/index.ts',
    {
      fetchCustomerDetail: async () => makeCustomerDetail(),
      fetchOrders: async (query) => {
        orderQueries.push(query)
        if (query.page === 2) {
          return {
            items: [makeOrderSummary({ order_no: 'XS2', customer_status: 'cancelled' })],
            page: { page: 2, page_size: 10, total: 2 },
          }
        }
        return {
          items: [makeOrderSummary()],
          page: { page: 1, page_size: 10, total: 2 },
        }
      },
      fetchSalesFollowUps: async () => ({ items: [makeFollowUpRecord()] }),
      fetchSalesVisits: async () => ({ items: [makeVisitRecord()] }),
    },
  )
  page.onLoad({ customer_id: '5' })
  await settle(t)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.companyName, '甲便利店')
  assert.equal(page.data.levelText, 'VIP 客户')
  assert.equal(page.data.paymentText, '货到付款')
  assert.equal(page.data.addresses[0].full_address, '广东省深圳市南山区科技南路 16 号')
  assert.equal(page.data.orders.length, 1)
  assert.equal(page.data.orders[0].status_text, '已完成')
  assert.equal(page.data.ordersFinished, false)
  assert.equal(orderQueries[0].customer_id, 5)
  assert.equal(orderQueries[0].page, 1)
  page.onReachBottom()
  await flush()
  assert.equal(orderQueries[1].customer_id, 5)
  assert.equal(orderQueries[1].page, 2)
  assert.equal(page.data.orders.length, 2)
  assert.equal(page.data.orders[1].status_tone, 'cancelled')
  assert.equal(page.data.ordersFinished, true)
  assert.equal(page.data.followUps[0].content, '客户确认下周补货 20 箱')
  assert.equal(page.data.visits[0].photo_file_id, 66)

  page.goVisit()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/visit/index?customer_id=5')
  page.goFollowUp()
  assert.equal(
    wxState.navigateTo.at(-1).url,
    '/packages/salesman/pages/follow-up/index?customer_id=5',
  )
  page.onAssist()
  assert.equal(sessionState.acting, 5)
  assert.equal(sessionState.profile.company_name, '甲便利店')
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/assist/cart/index')
  page.goOrderDetail({ currentTarget: { dataset: { no: 'XS20261220001' } } })
  assert.equal(
    wxState.navigateTo.at(-1).url,
    '/pages/order/detail/index?orderNo=XS20261220001&source=staff',
  )
})

test('客户详情：编辑资料校验/保存/422 中文字段/403；订单空态', async (t) => {
  setupTimers(t)
  resetWx()
  let saveMode = 'ok'
  let saveCalls = 0
  const { page } = loadPage(
    'packages/salesman/pages/customer/detail/index.ts',
    {
      fetchCustomerDetail: async () => makeCustomerDetail(),
      fetchOrders: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
      fetchSalesFollowUps: async () => ({ items: [] }),
      fetchSalesVisits: async () => ({ items: [] }),
      updateCustomerProfile: async (id, input) => {
        saveCalls += 1
        if (saveMode === '422') {
          throw apiError(422, '参数校验失败', {
            details: [{ field: 'phone', reason: '手机号必须是 6 到 20 位数字' }],
          })
        }
        if (saveMode === '403') throw apiError(403, '没有权限执行该操作')
        return makeCustomerSummary({ ...input, store_short_name: input.store_short_name, group_name: input.group_name })
      },
    },
  )
  page.onLoad({ customer_id: '5' })
  await settle(t)
  await flush()
  assert.equal(page.data.ordersLoaded, true)
  assert.equal(page.data.orders.length, 0)

  page.onStartEdit()
  assert.equal(page.data.editing, true)
  page.onEditInput({ currentTarget: { dataset: { field: 'phone' } }, detail: { value: '123' } })
  await page.onSaveEdit()
  assert.equal(saveCalls, 0)
  assert.equal(page.data.saveError, '请检查表单填写')
  assert.deepEqual(page.data.saveFieldErrors.map((item) => item.label), ['手机号'])

  page.onEditInput({ currentTarget: { dataset: { field: 'phone' } }, detail: { value: '13800138001' } })
  page.onEditInput({ currentTarget: { dataset: { field: 'company_name' } }, detail: { value: '甲便利店二店' } })
  saveMode = '422'
  await page.onSaveEdit()
  assert.equal(saveCalls, 1)
  assert.equal(page.data.editing, true)
  assert.equal(page.data.saveFieldErrors[0].label, '手机号')
  assert.equal(page.data.saveFieldErrors[0].reason, '手机号必须是 6 到 20 位数字')

  saveMode = '403'
  await page.onSaveEdit()
  assert.equal(page.data.saveError, '当前账号没有编辑客户资料的权限')

  saveMode = 'ok'
  await page.onSaveEdit()
  assert.equal(page.data.editing, false)
  assert.equal(page.data.companyName, '甲便利店二店')
  assert.equal(page.data.phone, '13800138001')
  assert.equal(wxState.toast.at(-1).title, '客户资料已保存')
})

test('客户详情：403/404 统一 E3，不显示部分内容', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/salesman/pages/customer/detail/index.ts', {
    fetchCustomerDetail: async () => {
      throw apiError(404, '数据不存在')
    },
  })
  page.onLoad({ customer_id: '5' })
  await settle(t)
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.loaded, false)
})

// ---------- MP-P22 跟进记录 ----------

test('跟进记录：客户切换/历史、空内容与超长校验、保存成功与 422 字段中文', async () => {
  resetWx()
  const created = []
  const historyQueries = []
  const { page } = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchCustomers: async () => ({
      items: [
        makeCustomerSummary({ customer_id: 5, company_name: '甲便利店' }),
        makeCustomerSummary({ customer_id: 6, company_name: '乙超市', contact_name: '李四', phone: '13900139000' }),
      ],
      page: { page: 1, page_size: 100, total: 2 },
    }),
    fetchSalesFollowUps: async (query) => {
      historyQueries.push(query.customer_id)
      if (query.customer_id === 6) {
        return { items: [makeFollowUpRecord({ follow_up_id: 9, customer_id: 6, content: '乙超市历史跟进' })] }
      }
      return { items: [makeFollowUpRecord()] }
    },
    createSalesFollowUp: async (customerId, content) => {
      created.push({ customerId, content })
      return { follow_up_id: 10, customer_id: customerId, content, created_at: '2026-12-26T01:00:00Z' }
    },
  })
  page.onLoad({ customer_id: '5' })
  await flush()
  assert.equal(page.data.selectedCustomerId, 5)
  assert.equal(page.data.history[0].content, '客户确认下周补货 20 箱')

  page.onCustomerChange({ detail: { value: '1' } })
  await flush()
  assert.equal(page.data.selectedCustomerId, 6)
  assert.equal(page.data.history[0].content, '乙超市历史跟进')
  assert.deepEqual(historyQueries, [5, 6])

  page.onContentInput({ detail: { value: '   ' } })
  await page.onSubmit()
  assert.equal(page.data.errorMessage, '请填写跟进内容')
  assert.equal(created.length, 0)

  page.onContentInput({ detail: { value: '字'.repeat(501) } })
  await page.onSubmit()
  assert.equal(page.data.errorMessage, '跟进内容不能超过 500 字')
  assert.equal(created.length, 0)

  page.onContentInput({ detail: { value: '  下次补货 20 箱  ' } })
  await page.onSubmit()
  await flush()
  assert.deepEqual(created, [{ customerId: 6, content: '下次补货 20 箱' }])
  assert.equal(page.data.content, '')
  assert.equal(wxState.toast.at(-1).title, '跟进记录已保存')
  assert.equal(historyQueries.at(-1), 6)

  // 422 字段映射为中文标签
  const failing = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchCustomers: async () => ({
      items: [makeCustomerSummary({ customer_id: 5 })],
      page: { page: 1, page_size: 100, total: 1 },
    }),
    fetchSalesFollowUps: async () => ({ items: [] }),
    createSalesFollowUp: async () => {
      throw apiError(422, '参数校验失败', {
        details: [{ field: 'content', reason: '内容长度为 1–500' }],
      })
    },
  })
  failing.page.onLoad({})
  await flush()
  failing.page.onContentInput({ detail: { value: '跟进' } })
  await failing.page.onSubmit()
  assert.equal(failing.page.data.fieldErrors[0].label, '跟进内容')
  assert.equal(failing.page.data.fieldErrors[0].reason, '内容长度为 1–500')
})

test('跟进记录：403 走 E3；首次加载失败 E6', async () => {
  resetWx()
  const { page } = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchCustomers: async () => {
      throw apiError(403, '仅业务员')
    },
  })
  page.onLoad({})
  await flush()
  assert.equal(page.data.forbidden, true)

  resetWx()
  const failed = loadPage('packages/salesman/pages/follow-up/index.ts', {
    fetchCustomers: async () => {
      throw new Error('网络异常')
    },
  })
  failed.page.onLoad({})
  await flush()
  assert.equal(failed.page.data.loadError, '网络异常')
  assert.equal(failed.page.data.forbidden, false)
})

// ---------- MP-P23 拜访打卡 ----------

test('拜访打卡：定位成功/失败、仅相机上传照片、确认打卡校验与提交', async () => {
  resetWx()
  const visits = []
  const uploads = []
  const { page } = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomers: async () => ({
      items: [makeCustomerSummary({ customer_id: 5 })],
      page: { page: 1, page_size: 100, total: 1 },
    }),
    fetchCustomerDetail: async () => makeCustomerDetail(),
    fetchSalesFollowUps: async () => ({ items: [] }),
    fetchSalesVisits: async () => ({ items: [makeVisitRecord()] }),
    uploadProofFile: async (bytes, mime, key) => {
      uploads.push({ mime, key, size: bytes.byteLength })
      return { id: 77, mime, size_bytes: bytes.byteLength, sha256: 'x', visibility: 'private', created_by: 2 }
    },
    createSalesVisit: async (input) => {
      visits.push(input)
      return {
        visit_id: 2,
        customer_id: input.customer_id,
        checked_in_at: '2026-12-26T02:00:00Z',
        photo_file_id: input.photo_file_id,
      }
    },
  })
  page.onLoad({ customer_id: '5' })
  await flush()
  assert.equal(page.data.selectedAddress, '广东省深圳市南山区科技南路 16 号')
  assert.equal(page.data.history[0].photo_file_id, 66)

  // 缺定位与照片校验
  await page.onSubmit()
  assert.equal(page.data.errorMessage, '请先获取现场定位')

  // 定位失败
  wxState.location.ok = false
  page.onLocate()
  assert.equal(page.data.locationError, '定位失败，请检查定位权限后重试')
  assert.equal(page.data.latitude, null)

  // 定位成功
  wxState.location.ok = true
  page.onLocate()
  assert.equal(page.data.latitude, 22.543096)
  assert.equal(page.data.longitude, 114.057865)
  assert.ok(page.data.locationText.includes('22.543096'))
  await page.onSubmit()
  assert.equal(page.data.errorMessage, '请现场拍摄拜访照片')

  // 仅相机拍照并上传私密文件
  page.onTakePhoto()
  await flush()
  assert.equal(uploads.length, 1)
  assert.equal(uploads[0].mime, 'image/jpeg')
  assert.equal(page.data.photoFileId, 77)

  await page.onSubmit()
  await flush()
  assert.equal(visits.length, 1)
  assert.deepEqual(visits[0], {
    customer_id: 5,
    latitude: 22.543096,
    longitude: 114.057865,
    address_text: '广东省深圳市南山区科技南路 16 号',
    photo_file_id: 77,
    source: 'camera',
  })
  assert.equal(wxState.toast.at(-1).title, '拜访打卡成功')
  assert.equal(page.data.photoFileId, null)
  assert.equal(page.data.latitude, null)
  assert.equal(page.data.locationText, '尚未定位')
})

test('拜访打卡：422 字段标签中文、拍照失败提示与 403 E3', async () => {
  resetWx()
  const { page } = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomers: async () => ({
      items: [makeCustomerSummary({ customer_id: 5 })],
      page: { page: 1, page_size: 100, total: 1 },
    }),
    fetchCustomerDetail: async () => makeCustomerDetail(),
    fetchSalesVisits: async () => ({ items: [] }),
    uploadProofFile: async () => {
      throw apiError(422, '参数校验失败', {
        details: [{ field: 'photo_file_id', reason: '打卡必须现场拍照' }],
      })
    },
  })
  page.onLoad({ customer_id: '5' })
  await flush()
  page.onLocate()
  page.onTakePhoto()
  await flush()
  assert.equal(page.data.photoError, '现场照片：打卡必须现场拍照')
  assert.equal(page.data.photoFileId, null)

  resetWx()
  wxState.chooseImage.ok = false
  const photoFail = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomers: async () => ({
      items: [makeCustomerSummary({ customer_id: 5 })],
      page: { page: 1, page_size: 100, total: 1 },
    }),
    fetchCustomerDetail: async () => makeCustomerDetail(),
    fetchSalesVisits: async () => ({ items: [] }),
  })
  photoFail.page.onLoad({ customer_id: '5' })
  await flush()
  photoFail.page.onTakePhoto()
  assert.equal(photoFail.page.data.photoError, '无法打开相机，请检查相机权限后重试')

  resetWx()
  const forbidden = loadPage('packages/salesman/pages/visit/index.ts', {
    fetchCustomers: async () => {
      throw apiError(403, '仅业务员')
    },
  })
  forbidden.page.onLoad({})
  await flush()
  assert.equal(forbidden.page.data.forbidden, true)
})

// ---------- MP-P21 邀请客户 ----------

test('邀请客户：生成邀请展示口令/分享参数，复制与海报占位，403 E3', async (t) => {
  setupTimers(t)
  resetWx()
  const inviteInputs = []
  const { page } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async (input) => {
      inviteInputs.push(input)
      return {
        invite_id: 8,
        token: 'inv-token-1',
        sun_code_payload: 'invite:inv-token-1',
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  page.onLoad()
  await settle(t)
  assert.deepEqual(inviteInputs, [{ share_target: 'home' }])
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.tokenText, 'inv-token-1')
  assert.equal(page.data.payloadText, 'invite:inv-token-1')
  assert.equal(page.data.shareTargetText, '首页')

  page.copyToken()
  assert.equal(wxState.clipboard.at(-1).data, 'inv-token-1')
  page.onPosterPlaceholder()
  assert.match(wxState.toast.at(-1).title, /后续批次/)

  resetWx()
  const forbidden = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      throw apiError(403, '缺少 sales.edit')
    },
  })
  forbidden.page.onLoad()
  await settle(t)
  assert.equal(forbidden.page.data.forbidden, true)
})

test('邀请客户：仅 token 就绪后展示转发菜单；加载中/失败/403 隐藏', async (t) => {
  setupTimers(t)
  resetWx()
  let resolveInvite
  const ready = new Promise((resolve) => {
    resolveInvite = resolve
  })
  const { page } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      await ready
      return {
        invite_id: 8,
        token: 'inv-token-share',
        sun_code_payload: 'invite:inv-token-share',
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  page.onLoad()
  assert.equal(wxState.shareMenuLast, 'hide', 'token 未就绪时隐藏转发菜单')
  assert.equal(wxState.shareMenuShow, 0)
  resolveInvite()
  await settle(t)
  assert.equal(page.data.loaded, true)
  assert.equal(wxState.shareMenuLast, 'show', 'token 就绪后展示转发菜单')
  const share = page.onShareAppMessage()
  assert.ok(share.title.length > 0)
  assert.equal(share.path, '/pages/register/index?invite_token=inv-token-share')
  page.setData({ tokenText: '' })
  assert.equal(page.onShareAppMessage().path, '/pages/index/index')

  // 加载失败：隐藏转发菜单
  resetWx()
  const failed = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      throw apiError(500, '服务暂时不可用')
    },
  })
  failed.page.onLoad()
  await settle(t)
  assert.equal(failed.page.data.errorMessage, '服务暂时不可用')
  assert.equal(wxState.shareMenuLast, 'hide')
  assert.equal(wxState.shareMenuShow, 0)

  // 403：隐藏转发菜单
  resetWx()
  const forbidden = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      throw apiError(403, '缺少 sales.edit')
    },
  })
  forbidden.page.onLoad()
  await settle(t)
  assert.equal(forbidden.page.data.forbidden, true)
  assert.equal(wxState.shareMenuLast, 'hide')
  assert.equal(wxState.shareMenuShow, 0)
})

test('邀请客户：下拉刷新复用未过期 token，不重复创建；过期或重新生成才新建', async (t) => {
  setupTimers(t)
  resetWx()
  // setupTimers 已把 Date 固定在 2026-12-26；invite expires_at=2027-01-25 视为未过期
  let createCalls = 0
  const { page } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      createCalls += 1
      return {
        invite_id: 8,
        token: `inv-token-${createCalls}`,
        sun_code_payload: `invite:inv-token-${createCalls}`,
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(createCalls, 1, '首次加载无缓存，应创建一次')
  assert.equal(page.data.cacheHit, false)
  assert.equal(page.data.tokenText, 'inv-token-1')

  // 下拉刷新：缓存未过期，应直接复用，不发创建请求
  await page.onPullDownRefresh()
  await settle(t)
  assert.equal(createCalls, 1, '下拉刷新复用有效 token，不得重复创建')
  assert.equal(page.data.cacheHit, true, '应命中缓存')
  assert.equal(page.data.tokenText, 'inv-token-1', '应复用旧 token')

  // 重新生成是显式动作：绕过缓存强制新建
  page.onRegenerate()
  await settle(t)
  assert.equal(createCalls, 2, '重新生成应强制创建新 token')
  assert.equal(page.data.cacheHit, false)
  assert.equal(page.data.tokenText, 'inv-token-2', '应展示新 token')
})

test('邀请客户：缓存过期时下拉刷新重新创建 token', async (t) => {
  setupTimers(t)
  resetWx()
  // setupTimers 固定 Date 为 2026-12-26；下面缓存 expires_at 早于该时间视为过期
  let createCalls = 0
  const { page, sessionStub } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      createCalls += 1
      return {
        invite_id: 10,
        token: 'inv-token-fresh',
        sun_code_payload: 'invite:inv-token-fresh',
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  // 预置一个已过期的 invite 缓存（scoped cache key 由页面侧常量 'sales_invite' 给出）
  sessionStub.writeScopedCache('sales_invite', {
    invite_id: 1,
    token: 'inv-token-old',
    sun_code_payload: 'invite:inv-token-old',
    share_target: 'home',
    share_ref: null,
    expires_at: '2026-12-20T00:00:00Z', // 早于固定 now=2026-12-26，已过期
  })
  page.onLoad()
  await settle(t)
  assert.equal(createCalls, 1, '缓存过期应直接新建 token')
  assert.equal(page.data.cacheHit, false)
  assert.equal(page.data.tokenText, 'inv-token-fresh')

  // 新建后缓存已刷新为未过期，下拉刷新应复用，不再新建
  await page.onPullDownRefresh()
  await settle(t)
  assert.equal(createCalls, 1, '新建后缓存未过期，下拉刷新应复用')
  assert.equal(page.data.cacheHit, true)
})

test('邀请客户：无 token 时（缓存空）首次加载走创建；补防重复创建断言', async (t) => {
  setupTimers(t)
  resetWx()
  let createCalls = 0
  const { page } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      createCalls += 1
      return {
        invite_id: 9,
        token: 'inv-token-x',
        sun_code_payload: 'invite:inv-token-x',
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(createCalls, 1)
  assert.equal(page.data.tokenText, 'inv-token-x')
})

test('邀请客户：冷启动命中有效缓存，骨架定时器 cancel 不悬挂、无 timedOut 污染', async (t) => {
  setupTimers(t)
  resetWx()
  let createCalls = 0
  const { page, sessionStub } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      createCalls += 1
      return {
        invite_id: 11,
        token: 'inv-token-fresh',
        sun_code_payload: 'invite:inv-token-fresh',
        share_target: 'home',
        share_ref: null,
        expires_at: '2027-01-25T00:00:00Z',
      }
    },
  })
  // 冷启动即预置未过期缓存：onLoad 应命中缓存，不发请求
  sessionStub.writeScopedCache('sales_invite', {
    invite_id: 1,
    token: 'inv-token-cached',
    sun_code_payload: 'invite:inv-token-cached',
    share_target: 'home',
    share_ref: null,
    expires_at: '2027-01-25T00:00:00Z', // setupTimers 固定 now=2026-12-26，未过期
  })
  page.onLoad()
  await settle(t)
  assert.equal(createCalls, 0, '冷启动命中缓存不应发创建请求')
  assert.equal(page.data.cacheHit, true)
  assert.equal(page.data.tokenText, 'inv-token-cached')
  // 骨架定时器必须已 cancel：快进 8s 不应触发 timedOut 污染
  t.mock.timers.tick(8000)
  await settle(t)
  assert.equal(page.data.timedOut, false, '冷启动命中缓存后骨架定时器已 cancel，不得触发 timedOut')
  assert.equal(page.data.loading, false)
})

test('邀请客户：慢网 8s 超时早退仍写缓存，重试不重复落库', async (t) => {
  setupTimers(t)
  resetWx()
  let createCalls = 0
  let resolveDeferred
  const deferred = new Promise((res) => {
    resolveDeferred = res
  })
  const { page, sessionStub } = loadPage('packages/salesman/pages/invite/index.ts', {
    createSalesInvite: async () => {
      createCalls += 1
      return deferred
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(createCalls, 1)

  // 快进 8s 触发骨架超时（timedOut=true），但请求还没 resolve
  t.mock.timers.tick(8000)
  await settle(t)
  assert.equal(page.data.timedOut, true)

  // 服务端此时才 resolve：必须把 invite 写缓存，即使页面已 timedOut 早退
  resolveDeferred({
    invite_id: 12,
    token: 'inv-token-late',
    sun_code_payload: 'invite:inv-token-late',
    share_target: 'home',
    share_ref: null,
    expires_at: '2027-01-25T00:00:00Z',
  })
  await settle(t)
  // 验证缓存已写入（非空对象）
  const cached = sessionStub.readScopedCache('sales_invite')
  assert.ok(cached !== null, '慢网 resolve 后缓存必须已写入')
  assert.equal(cached.token, 'inv-token-late', '缓存内容应为迟到的 invite')

  // 用户点 retry：因缓存未过期，应复用，不再发创建请求（不重复落库）
  page.retry()
  await settle(t)
  assert.equal(createCalls, 1, 'retry 命中未过期缓存，不得再创建（避免重复落库）')
})

// ---------- MP-P16 / MP-P19 业务员工作台 / 销售业绩 ----------

test('业务员工作台：业绩汇总 + 入口补齐；业绩失败降级占位不阻断入口', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/salesman/pages/home/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 2,
      identity_code: 'YW0001',
      identity_kind: 'salesperson',
      group_name: '业务组',
      permissions: [],
      can_view_cost: false,
    }),
    fetchSalesmanPerformance: async () => makePerformance(),
  })
  page.onShow()
  await settle(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.perfAvailable, true)
  assert.equal(page.data.monthSalesText, '¥68,240.00')
  assert.equal(page.data.todaySalesText, '¥1,280.00')
  assert.equal(page.data.monthOrderCount, 86)
  assert.equal(page.data.monthNewCustomerCount, 8)

  page.goCustomers()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/assist/customers/index')
  page.goVisit()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/visit/index')
  page.goFollowUp()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/follow-up/index')
  page.goInvite()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/invite/index')
  page.goPerformance()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/performance/index')
  page.goCommission()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/salesman/pages/commission/index')

  resetWx()
  const degraded = loadPage('packages/salesman/pages/home/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 2,
      identity_code: 'YW0001',
      identity_kind: 'salesperson',
      group_name: '业务组',
      permissions: [],
      can_view_cost: false,
    }),
    fetchSalesmanPerformance: async () => {
      throw apiError(404, '数据不存在')
    },
  })
  degraded.page.onShow()
  await settle(t)
  assert.equal(degraded.page.data.loaded, true)
  assert.equal(degraded.page.data.perfAvailable, false)
  assert.equal(degraded.page.data.errorMessage, '')
})

test('销售业绩：加载 4 项指标；403 整页 E3；失败 E6 重试恢复', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'ok'
  const { page } = loadPage('packages/salesman/pages/performance/index.ts', {
    fetchSalesmanPerformance: async () => {
      if (mode === 'forbidden') throw apiError(403, '仅业务员')
      if (mode === 'fail') throw apiError(500, '服务暂时不可用')
      return makePerformance()
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.monthSalesText, '¥68,240.00')
  assert.equal(page.data.todaySalesText, '¥1,280.00')
  assert.equal(page.data.monthOrderCount, 86)
  assert.equal(page.data.monthNewCustomerCount, 8)
  assert.equal(page.data.todayOrderCount, 3)
  assert.equal(page.data.month, '2026-12')

  mode = 'forbidden'
  page.retry()
  await settle(t)
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.loaded, false)

  resetWx()
  mode = 'fail'
  const failed = loadPage('packages/salesman/pages/performance/index.ts', {
    fetchSalesmanPerformance: async () => {
      if (mode === 'fail') throw apiError(500, '服务暂时不可用')
      return makePerformance()
    },
  })
  failed.page.onLoad()
  await flush()
  assert.equal(failed.page.data.errorMessage, '服务暂时不可用')
  assert.equal(failed.page.data.loaded, false)
  tickSkeletonExit(t)
  assert.equal(failed.page.data.loaded, false)
  mode = 'ok'
  failed.page.retry()
  await settle(t)
  assert.equal(failed.page.data.loaded, true)
  assert.equal(failed.page.data.monthSalesText, '¥68,240.00')
})

// ---------- MP-P20 我的提成：筛选/展开 ----------

test('我的提成：结算状态筛选、清空筛选与行展开显示计费规则', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/salesman/pages/commission/index.ts', {
    fetchSalesmanCommission: async () => ({
      month: '2026-12',
      total_cent: 3000,
      accrual_cent: 5000,
      reversal_cent: 2000,
      items: [
        {
          order_item_id: 11,
          order_no: 'XS1',
          product_name: '青屿小麦啤酒',
          spec_text: '500ml×12',
          unit_name: '箱',
          qty: 2,
          commission_kind: 'fixed',
          signed_at: '2026-12-15T06:20:00Z',
          commission_cent: 3000,
          settled: false,
        },
        {
          order_item_id: 12,
          order_no: 'XS2',
          product_name: '青屿饮用水',
          spec_text: '550ml×24',
          unit_name: '箱',
          qty: 1,
          commission_kind: 'ratio',
          signed_at: '2026-12-16T06:20:00Z',
          commission_cent: 2000,
          settled: true,
        },
      ],
      reversals: [],
    }),
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.filteredItems.length, 2)
  assert.equal(page.data.items[0].rule_text, '固定金额')

  page.onFilterTap({ currentTarget: { dataset: { key: 'pending' } } })
  assert.equal(page.data.activeFilter, 'pending')
  assert.deepEqual(page.data.filteredItems.map((item) => item.order_item_id), [11])

  page.onFilterTap({ currentTarget: { dataset: { key: 'settled' } } })
  assert.deepEqual(page.data.filteredItems.map((item) => item.order_item_id), [12])

  page.onFilterTap({ currentTarget: { dataset: { key: 'unknown' } } })
  assert.equal(page.data.activeFilter, 'all')
  assert.equal(page.data.filteredItems.length, 2)

  page.onToggleItem({ currentTarget: { dataset: { id: 11 } } })
  assert.equal(page.data.expandedItemId, 11)
  page.onToggleItem({ currentTarget: { dataset: { id: 11 } } })
  assert.equal(page.data.expandedItemId, 0)

  // 筛选无结果时可一键清空回全部
  page.onFilterTap({ currentTarget: { dataset: { key: 'settled' } } })
  page.setData({ items: page.data.items.map((item) => ({ ...item, settled: false })) })
  page.onFilterTap({ currentTarget: { dataset: { key: 'settled' } } })
  page.onFilterTap({ currentTarget: { dataset: { key: 'pending' } } })
  page.onFilterTap({ currentTarget: { dataset: { key: 'settled' } } })
  assert.equal(page.data.filteredItems.length, 0)
  page.clearItemFilter()
  assert.equal(page.data.activeFilter, 'all')
  assert.equal(page.data.filteredItems.length, 2)
})

// ---------- MP-P24 配送员工作台 ----------

test('配送员工作台：本月/今日配送费、待处理/转单计数、代收货款待上交与入口', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/delivery/pages/home/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 3,
      identity_code: 'PS0001',
      identity_kind: 'courier',
      group_name: '配送组',
      permissions: [],
      can_view_cost: false,
    }),
    fetchDeliveryTasks: async () => ({
      items: [
        makeTask({ task_no: 'SH-1', status: 'pending_delivery' }),
        makeTask({ task_no: 'SH-2', status: 'delivering' }),
        makeTask({ task_no: 'SH-3', status: 'completed' }),
      ],
      meta: { page: 1, page_size: 100, total: 3 },
    }),
    fetchDeliveryFees: async () => makeFees(),
    fetchIncomingTransfers: async () => [
      { request_id: 1, task_no: 'SH-2', from_courier_id: 4, from_courier_name: '赵六', reason: '顺路', status: 'pending', created_at: '2026-12-26T01:00:00Z' },
      { request_id: 2, task_no: 'SH-9', from_courier_id: 5, from_courier_name: '孙七', reason: '有急事', status: 'pending', created_at: '2026-12-26T01:30:00Z' },
    ],
    fetchCourierCashCollections: async () => ({
      outstanding_cent: 1320,
      items: [
        {
          task_no: 'SH-1',
          order_no: 'XS-1',
          signed_at: '2026-12-25T06:00:00Z',
          receivable_cent: 2000,
          confirmed_cent: 680,
          outstanding_cent: 1320,
          status: 'partial',
        },
      ],
    }),
  })
  page.onShow()
  await settle(t)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.pendingDelivery, 1)
  assert.equal(page.data.delivering, 1)
  assert.equal(page.data.pendingCount, 2)
  assert.equal(page.data.monthTotalText, '¥50.00')
  assert.equal(page.data.todaySigned, 1)
  assert.equal(page.data.todayFeeText, '¥20.00')
  assert.equal(page.data.transferCount, 2)
  assert.equal(page.data.transferLoaded, true)
  assert.equal(page.data.transferError, '')
  assert.equal(page.data.transferCountText, '2 单待确认')
  assert.equal(page.data.cashLoaded, true)
  assert.equal(page.data.cashOutstandingText, '¥13.20')
  assert.equal(page.data.cashItems.length, 1)
  assert.equal(page.data.cashItems[0].status_text, '部分上交')
  assert.equal(page.data.cashItems[0].outstanding_text, '¥13.20')

  page.goTransferRequests()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/delivery/pages/transfer/index')
})

test('配送员工作台：代收接口失败降级但不阻断工作台', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/delivery/pages/home/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 3,
      identity_code: 'PS0001',
      identity_kind: 'courier',
      group_name: '配送组',
      permissions: [],
      can_view_cost: false,
    }),
    fetchDeliveryTasks: async () => ({
      items: [makeTask()],
      meta: { page: 1, page_size: 100, total: 1 },
    }),
    fetchDeliveryFees: async () => makeFees(),
    fetchIncomingTransfers: async () => [],
    fetchCourierCashCollections: async () => {
      throw apiError(500, '服务暂时不可用')
    },
  })
  page.onShow()
  await settle(t)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.cashLoaded, false)
  assert.equal(page.data.cashError, '服务暂时不可用')
  assert.equal(page.data.errorMessage, '')
})

// ---------- MP-P26 我的配送全部 Tab ----------

test('我的配送：新增全部 Tab（不传 status）与转单申请入口；空态按 Tab 区分', async (t) => {
  setupTimers(t)
  resetWx()
  const queries = []
  const { page } = loadPage('packages/delivery/pages/tasks/index.ts', {
    fetchDeliveryTasks: async (query) => {
      queries.push({ ...query })
      return { items: [], meta: { page: 1, page_size: 20, total: 0 } }
    },
  })
  page.onShow()
  await settle(t)
  assert.equal(queries[0].status, 'pending_delivery')
  assert.equal(page.data.emptyText, '还没有待配送任务')

  page.onTab({ currentTarget: { dataset: { tab: 'all' } } })
  await settle(t)
  assert.equal(queries[1].scope, 'mine')
  assert.equal(Object.prototype.hasOwnProperty.call(queries[1], 'status'), false)
  assert.equal(page.data.activeTab, 'all')
  assert.equal(page.data.emptyText, '还没有配送任务')
  assert.equal(page.data.tabs.map((tab) => tab.label).join('/'), '全部/待配送/配送中/异常/已签收')

  page.goTransferRequests()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/delivery/pages/transfer/index')
})

// ---------- MP-P28 配送订单详情 + 异常/退仓 ----------

test('配送订单详情：货物明细/商品图/配送记录/更多操作入口', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/delivery/pages/task/detail/index.ts', {
    fetchCourierTask: async () => makeTaskDetail(),
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
  })
  page.onLoad({ task_no: 'SH20261226001' })
  await settle(t)
  await flush()
  assert.notEqual(page.data.detail, null)
  assert.equal(page.data.detail.items.length, 1)
  assert.equal(page.data.detail.items[0].product_name, '青屿小麦啤酒')
  assert.equal(page.data.detail.items[0].image_path, 'wxfile://tmp/123.png')
  assert.equal(page.data.detail.history.length, 1)
  assert.equal(page.data.detail.history[0].event_text, '开始配送')
  assert.equal(page.data.detail.history[0].operator_text, 'PS0001')

  page.goFees()
  assert.equal(wxState.navigateTo.at(-1).url, '/packages/delivery/pages/fees/index')
  page.goTransfer()
  assert.equal(
    wxState.navigateTo.at(-1).url,
    '/packages/delivery/pages/transfer/index?task_no=SH20261226001',
  )
})

test('异常/拒收：类型 + 补充说明拼装 reason；退仓二次确认；422 字段中文', async () => {
  resetWx()
  const rejected = []
  const { page } = loadPage('packages/delivery/pages/reject/index.ts', {
    fetchCourierTask: async () => makeTaskDetail(),
    rejectTask: async (taskNo, reason, action, key) => {
      rejected.push({ taskNo, reason, action, key })
      return { task: makeTask({ status: 'cancelled' }), return_inbound_no: 'TH20261226001' }
    },
  })
  page.onLoad({ task_no: 'SH20261226001' })
  await flush()

  page.onIssueType({ currentTarget: { dataset: { type: '货物破损' } } })
  page.onReasonInput({ detail: { value: '外箱破损' } })
  page.onAction({ currentTarget: { dataset: { action: 'return' } } })
  await page.onSubmit()
  assert.equal(wxState.modal.at(-1).title, '确认退回仓库？')

  await flush()
  assert.equal(rejected.length, 1)
  assert.equal(rejected[0].reason, '货物破损：外箱破损')
  assert.equal(rejected[0].action, 'return')
  assert.equal(page.data.result.return_inbound_no, 'TH20261226001')

  // 取消二次确认不提交
  resetWx()
  wxState.modalConfirm = false
  const cancelPage = loadPage('packages/delivery/pages/reject/index.ts', {
    fetchCourierTask: async () => makeTaskDetail(),
    rejectTask: async () => {
      throw new Error('不应提交')
    },
  })
  cancelPage.page.onLoad({ task_no: 'SH20261226001' })
  await flush()
  cancelPage.page.onIssueType({ currentTarget: { dataset: { type: '无法联系' } } })
  cancelPage.page.onAction({ currentTarget: { dataset: { action: 'return' } } })
  await cancelPage.page.onSubmit()
  assert.equal(wxState.modal.length, 1)

  // 422 字段中文化
  resetWx()
  const failed = loadPage('packages/delivery/pages/reject/index.ts', {
    fetchCourierTask: async () => makeTaskDetail(),
    rejectTask: async () => {
      throw apiError(422, '参数校验失败', {
        details: [{ field: 'reason', reason: '原因不能为空' }],
      })
    },
  })
  failed.page.onLoad({ task_no: 'SH20261226001' })
  await flush()
  failed.page.onIssueType({ currentTarget: { dataset: { type: '地址有误' } } })
  await failed.page.onSubmit()
  assert.equal(failed.page.data.fieldErrors[0].label, '原因')
  assert.equal(failed.page.data.fieldErrors[0].reason, '原因不能为空')
})

// ---------- MP-P29 我的配送费 ----------

test('我的配送费：B3 汇总（已结算/待结算/待签收）、明细 Tab、逐单跳转与空态', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/delivery/pages/fees/index.ts', {
    fetchDeliveryFees: async (month) => makeFees({ month }),
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.count, 2)
  assert.equal(page.data.settledText, '¥20.00')
  assert.equal(page.data.unsettledText, '¥30.00')
  assert.equal(page.data.pendingSignText, '¥8.00')
  assert.equal(page.data.pendingSignCount, 2)
  assert.equal(page.data.items[0].settled_text, '已结算')
  assert.equal(page.data.items[0].company, '甲便利店')
  assert.equal(page.data.items[1].settled_text, '待结算')
  assert.equal(page.data.pendingItems[0].status_text, '待配送')
  assert.equal(page.data.pendingItems[0].fee_text, '¥4.00')

  page.onTabTap({ currentTarget: { dataset: { key: 'settled' } } })
  assert.deepEqual(page.data.visibleItems.map((item) => item.task_no), ['SH-1'])
  page.onTabTap({ currentTarget: { dataset: { key: 'pending_settle' } } })
  assert.deepEqual(page.data.visibleItems.map((item) => item.task_no), ['SH-2'])
  page.onTabTap({ currentTarget: { dataset: { key: 'pending_sign' } } })
  assert.equal(page.data.activeTab, 'pending_sign')
  assert.equal(page.data.pendingItems.length, 2)

  page.onOpenTask({ currentTarget: { dataset: { taskNo: 'SH-P1' } } })
  assert.equal(
    wxState.navigateTo.at(-1).url,
    '/packages/delivery/pages/task/detail/index?task_no=SH-P1',
  )

  // 待签收为空时的独立空态
  page.setData({ pendingItems: [] })
  assert.equal(page.data.pendingItems.length, 0)

  // 待结算筛选无结果 → 清空筛选回到全部
  page.onTabTap({ currentTarget: { dataset: { key: 'all' } } })
  page.setData({ items: page.data.items.map((item) => ({ ...item, settled: false })) })
  page.setData({ visibleItems: page.data.items })
  page.onTabTap({ currentTarget: { dataset: { key: 'settled' } } })
  assert.equal(page.data.visibleItems.length, 0)
  page.clearFeeFilter()
  assert.equal(page.data.activeTab, 'all')
  assert.equal(page.data.visibleItems.length, 2)
})

// ---------- 返工：发票抬头管理 ----------

function loadInvoiceWithTitles(t, overrides = {}) {
  const { page, calls } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => ({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
    }),
    fetchInvoiceTitles: async () => ({
      items: [makeTitle()],
      page: { page: 1, page_size: 50, total: 1 },
    }),
    ...overrides,
  })
  page.onLoad()
  return { page, calls }
}

test('发票抬头：打开弹层加载列表与新增（校验 + 保存 + 更新列表）', async (t) => {
  setupTimers(t)
  resetWx()
  const created = []
  const { page } = loadInvoiceWithTitles(t, {
    createInvoiceTitle: async (input) => {
      created.push(input)
      return makeTitle({
        id: 2,
        title_type: input.title_type,
        title_name: input.title_name,
        tax_no: input.tax_no,
        contact_phone: input.contact_phone,
      })
    },
  })
  await settle(t)
  page.onOpenTitles()
  await flush()
  assert.equal(page.data.titlesVisible, true)
  assert.equal(page.data.titlesLoaded, true)
  assert.equal(page.data.titles.length, 1)
  assert.equal(page.data.titles[0].type_text, '企业')
  assert.equal(page.data.titles[0].tax_no_text, '91440300MA5TEST01X')

  page.onStartCreateTitle()
  assert.equal(page.data.titleFormVisible, true)
  assert.equal(page.data.titleFormMode, 'create')
  page.onTitleFieldInput({ currentTarget: { dataset: { field: 'invName' } }, detail: { value: '新抬头有限公司' } })
  page.onTitleFieldInput({ currentTarget: { dataset: { field: 'invTax' } }, detail: { value: '123' } })
  await page.onSubmitTitle()
  assert.equal(created.length, 0)
  assert.equal(page.data.titleFieldErrors.tax_no, '企业税号需为 15–20 位数字或大写字母')
  assert.match(page.data.titleError, /纳税人识别号：/)

  page.onTitleFieldInput({
    currentTarget: { dataset: { field: 'invTax' } },
    detail: { value: '91440300ma5new01x' },
  })
  page.onTitleFieldInput({ currentTarget: { dataset: { field: 'invContact' } }, detail: { value: '13800138001' } })
  await page.onSubmitTitle()
  await flush()
  assert.equal(created.length, 1)
  assert.deepEqual(created[0], {
    title_type: 'company',
    title_name: '新抬头有限公司',
    tax_no: '91440300MA5NEW01X',
    contact_phone: '13800138001',
  })
  assert.equal(page.data.titles.length, 2)
  assert.equal(page.data.titles[1].title_name, '新抬头有限公司')
  assert.equal(page.data.titleFormVisible, false)
  assert.equal(wxState.toast.at(-1).title, '抬头已保存')
})

test('发票抬头：编辑回填并保存更新（PUT）', async (t) => {
  setupTimers(t)
  resetWx()
  const updates = []
  const { page } = loadInvoiceWithTitles(t, {
    updateInvoiceTitle: async (id, input) => {
      updates.push({ id, input })
      return makeTitle({
        id,
        title_type: input.title_type,
        title_name: input.title_name,
        tax_no: input.tax_no,
        contact_phone: input.contact_phone,
      })
    },
  })
  await settle(t)
  page.onOpenTitles()
  await flush()
  page.onStartEditTitle({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(page.data.titleFormMode, 'edit')
  assert.equal(page.data.editingTitleId, 1)
  assert.equal(page.data.invName, '甲便利店有限公司')
  assert.equal(page.data.invTax, '91440300MA5TEST01X')
  assert.equal(page.data.invContact, '13800138000')

  page.onTitleTypeTap({ currentTarget: { dataset: { type: 'personal' } } })
  assert.equal(page.data.invType, 'personal')
  assert.equal(page.data.invTax, '')
  page.onTitleFieldInput({ currentTarget: { dataset: { field: 'invName' } }, detail: { value: '张三' } })
  page.onTitleFieldInput({ currentTarget: { dataset: { field: 'invContact' } }, detail: { value: '13900139000' } })
  await page.onSubmitTitle()
  assert.equal(updates.length, 1)
  assert.equal(updates[0].id, 1)
  assert.deepEqual(updates[0].input, {
    title_type: 'personal',
    title_name: '张三',
    contact_phone: '13900139000',
  })
  assert.equal(page.data.titles[0].title_type, 'personal')
  assert.equal(page.data.titles[0].title_name, '张三')
  assert.equal(page.data.titleFormVisible, false)
  assert.equal(wxState.toast.at(-1).title, '抬头已更新')
})

test('发票抬头：删除二次确认后移除（DELETE）', async (t) => {
  setupTimers(t)
  resetWx()
  const deleted = []
  const { page } = loadInvoiceWithTitles(t, {
    fetchInvoiceTitles: async () => ({
      items: [makeTitle(), makeTitle({ id: 2, title_type: 'personal', title_name: '张三', tax_no: null })],
      page: { page: 1, page_size: 50, total: 2 },
    }),
    deleteInvoiceTitle: async (id) => {
      deleted.push(id)
      return { deleted: true, id }
    },
  })
  await settle(t)
  page.onOpenTitles()
  await flush()
  assert.equal(page.data.titles.length, 2)
  page.onDeleteTitle({ currentTarget: { dataset: { id: 1 } } })
  assert.equal(wxState.modal.at(-1).title, '删除该发票抬头？')
  await flush()
  assert.deepEqual(deleted, [1])
  assert.equal(page.data.titles.length, 1)
  assert.equal(page.data.titles[0].id, 2)
  assert.equal(page.data.deletingTitleId, 0)
  assert.equal(wxState.toast.at(-1).title, '抬头已删除')
})

test('我的发票：搜索 422 字段中文化（订单号/状态走 fieldLabel）', async (t) => {
  setupTimers(t)
  resetWx()
  let mode = 'ok'
  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => {
      if (mode === '422') {
        throw apiError(422, '参数校验失败', {
          details: [{ field: 'order_no', reason: 'order_no 最长 64 字符且不得包含控制字符' }],
        })
      }
      return { items: [], page: { page: 1, page_size: 20, total: 0 } }
    },
  })
  page.onLoad()
  await settle(t)
  mode = '422'
  page.onOrderNoInput({ detail: { value: 'X'.repeat(65) } })
  page.onSearch()
  await flush()
  assert.equal(page.data.errorMessage, '订单号：order_no 最长 64 字符且不得包含控制字符')
  assert.equal(page.data.requestId, 'req-422')
  assert.equal(page.data.loaded, false)
})

// ---------- 返工：业务员看订单只读 ----------

test('订单详情员工只读：按登录身份判定（非 query）；隐藏并拦截客户动作，显示业务员只读提示', async (t) => {
  setupTimers(t)
  resetWx()
  const { page, calls } = loadPage(
    'pages/order/detail/index.ts',
    {
      fetchOrder: async () => makeOrder({ allowed_actions: ['pay', 'cancel'] }),
      fetchMyAfterSales: async () => ({ items: [], page: { page: 1, page_size: 5, total: 0 } }),
      fetchMyInvoiceApplications: async () => ({
        items: [],
        page: { page: 1, page_size: 50, total: 0 },
      }),
      createPayment: async () => {
        throw new Error('员工只读不得支付')
      },
      cancelOrder: async () => makeOrder({ status: 'cancelled' }),
    },
    { kind: 'salesperson' },
  )
  page.onLoad({ orderNo: 'SO-2026-0001', source: 'staff' })
  await settle(t)
  assert.equal(page.data.staffReadOnly, true)
  assert.notEqual(page.data.order, null)
  assert.equal(page.data.canPay, false)
  assert.equal(page.data.canCancel, false)
  assert.equal(page.data.canApplyAfterSale, false)
  assert.equal(page.data.actionHint, '')
  // 客户自助补充数据也不发起（仅员工订单读取）
  assert.equal(calls.fetchMyAfterSales || 0, 0)
  assert.equal(calls.fetchMyInvoiceApplications || 0, 0)

  // 直接调用客户自助 handler 也被拦截，不发请求/不跳转
  page.onCancel()
  assert.equal(wxState.modal.length, 0)
  assert.match(wxState.toast.at(-1).title, /只读/)
  await page.onPay()
  assert.equal(calls.createPayment || 0, 0)
  await page.onOpenInvoice()
  assert.equal(calls.fetchInvoiceTitles || 0, 0)
  page.onApplyAfterSale()
  page.goAfterSales()
  assert.equal(wxState.navigateTo.length, 0)
  assert.match(wxState.toast.at(-1).title, /只读/)

  const wxml = readFileSync(path.join(ROOT, 'pages/order/detail/index.wxml'), 'utf8')
  assert.ok(wxml.includes('业务员只读'))
  assert.ok(wxml.includes('wx:if="{{order && !staffReadOnly}}"'))
  assert.ok(wxml.includes('wx:if="{{!staffReadOnly}}"'))
})

test('订单详情客户模式不变：即使 query 带 source=staff 仍按客户身份展示自助动作', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage(
    'pages/order/detail/index.ts',
    {
      fetchOrder: async () => makeOrder({ allowed_actions: ['pay', 'cancel'] }),
      fetchMyAfterSales: async () => ({ items: [], page: { page: 1, page_size: 5, total: 0 } }),
      fetchMyInvoiceApplications: async () => ({
        items: [],
        page: { page: 1, page_size: 50, total: 0 },
      }),
      cancelOrder: async () => makeOrder({ status: 'cancelled', customer_status: 'cancelled' }),
    },
    { kind: 'customer' },
  )
  page.onLoad({ orderNo: 'SO-2026-0001', source: 'staff' })
  await settle(t)
  assert.equal(page.data.staffReadOnly, false)
  assert.equal(page.data.canPay, true)
  assert.equal(page.data.canCancel, true)
  page.onCancel()
  assert.equal(wxState.modal.at(-1).title, '取消订单')
})

// ---------- 返工：配送台转单失败占位 / 配送费兜底 / E3 / 客户订单 403 ----------

test('配送员工作台：转单待确认失败保留「—」占位与错误重试（不得伪装 0 单）', async (t) => {
  setupTimers(t)
  resetWx()
  let fail = true
  const { page } = loadPage('packages/delivery/pages/home/index.ts', {
    fetchMe: async () => ({
      user_id: 1,
      identity_id: 3,
      identity_code: 'PS0001',
      identity_kind: 'courier',
      group_name: '配送组',
      permissions: [],
      can_view_cost: false,
    }),
    fetchDeliveryTasks: async () => ({
      items: [makeTask()],
      meta: { page: 1, page_size: 100, total: 1 },
    }),
    fetchDeliveryFees: async () => makeFees(),
    fetchCourierCashCollections: async () => ({ outstanding_cent: 0, items: [] }),
    fetchIncomingTransfers: async () => {
      if (fail) throw apiError(500, '服务暂时不可用')
      return [
        { request_id: 1, task_no: 'SH-1', from_courier_id: 4, from_courier_name: '赵六', reason: '顺路', status: 'pending', created_at: '2026-12-26T01:00:00Z' },
        { request_id: 2, task_no: 'SH-2', from_courier_id: 5, from_courier_name: '孙七', reason: '急事', status: 'pending', created_at: '2026-12-26T02:00:00Z' },
      ]
    },
  })
  page.onShow()
  await settle(t)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.transferLoaded, false)
  assert.equal(page.data.transferError, '服务暂时不可用')
  assert.equal(page.data.transferCountText, '—')
  assert.notEqual(page.data.transferCountText, '0 单待确认')
  assert.equal(page.data.errorMessage, '')

  fail = false
  page.retryTransferCount()
  await flush()
  assert.equal(page.data.transferLoaded, true)
  assert.equal(page.data.transferError, '')
  assert.equal(page.data.transferCount, 2)
  assert.equal(page.data.transferCountText, '2 单待确认')
})

test('我的配送费兜底：pending_settle_cent 缺失按未结算明细求和；pending_sign_count 缺失取列表长度；不一致以明细为准', async (t) => {
  setupTimers(t)
  resetWx()
  let payload = {
    month: '2026-12',
    total_cent: 5000,
    settled_cent: 0,
    pending_sign_cent: 800,
    items: [
      { task_no: 'SH-1', order_no: 'XS-1', signed_at: '2026-12-26T03:00:00Z', courier_fee_cent: 2000, settled: true },
      { task_no: 'SH-2', order_no: 'XS-2', signed_at: '2026-12-20T03:00:00Z', courier_fee_cent: 3000, settled: false },
    ],
    pending_items: [
      { task_no: 'SH-P1', order_no: 'XS-P1', status: 'pending_delivery', courier_fee_cent: 400, customer_company: '丙商行', warehouse_name: '深圳仓' },
      { task_no: 'SH-P2', order_no: 'XS-P2', status: 'delivering', courier_fee_cent: 400, customer_company: '丁商行', warehouse_name: '深圳仓' },
    ],
  }
  const { page } = loadPage('packages/delivery/pages/fees/index.ts', {
    fetchDeliveryFees: async () => payload,
  })
  page.onLoad()
  await settle(t)
  // pending_settle_cent 缺失：按未结算明细求和 3000（而非 total-settled=5000）
  assert.equal(page.data.unsettledText, '¥30.00')
  // pending_sign_count 缺失：取 pending_items 列表长度 2
  assert.equal(page.data.pendingSignCount, 2)

  // 服务端给 5 但明细仅 2 条：一致性守卫以明细列表长度为准
  payload = { ...payload, pending_sign_count: 5 }
  page.retry()
  await flush()
  assert.equal(page.data.pendingSignCount, 2)

  // 列表与计数均缺失时落 0，不抛错
  const { pending_items: _items, pending_sign_count: _count, ...rest } = payload
  payload = rest
  page.retry()
  await flush()
  assert.equal(page.data.pendingSignCount, 0)
})

test('我的配送费：403 显示 E3「当前身份不能查看配送费」并可返回工作台，不落 E6', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/delivery/pages/fees/index.ts', {
    fetchDeliveryFees: async () => {
      throw apiError(403, '仅配送员本人')
    },
  })
  page.onLoad()
  await settle(t)
  assert.equal(page.data.forbidden, true)
  assert.equal(page.data.loaded, false)
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.skeletonState, 'done')
  page.goWorkbench()
  assert.equal(wxState.reLaunch.at(-1).url, '/packages/delivery/pages/home/index')
  const wxml = readFileSync(path.join(ROOT, 'packages/delivery/pages/fees/index.wxml'), 'utf8')
  assert.ok(wxml.includes('当前身份不能查看配送费'))
  assert.ok(wxml.includes('bindtap="goWorkbench"'))
})

test('客户详情：客户订单 403 文案为「无权查看该客户订单」', async (t) => {
  setupTimers(t)
  resetWx()
  const { page } = loadPage('packages/salesman/pages/customer/detail/index.ts', {
    fetchCustomerDetail: async () => makeCustomerDetail(),
    fetchOrders: async () => {
      throw apiError(403, '没有权限执行该操作')
    },
    fetchSalesFollowUps: async () => ({ items: [] }),
    fetchSalesVisits: async () => ({ items: [] }),
  })
  page.onLoad({ customer_id: '5' })
  await settle(t)
  await flush()
  assert.equal(page.data.loaded, true)
  assert.equal(page.data.ordersLoaded, false)
  assert.equal(page.data.ordersError, '无权查看该客户订单')
  assert.equal(page.data.ordersRequestId, 'req-403')
  assert.equal(page.data.orders.length, 0)
})

// ---------- 静态守卫 ----------

test('MP-B2 静态：路由/定位权限、骨架/空态/错误/无权限锚点、token-only、无原生 button 与「暂无」', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')
  const appJson = JSON.parse(read('app.json'))
  for (const page of [
    'pages/coupon/center/index',
    'pages/invoice/list/index',
  ]) {
    assert.ok(appJson.pages.includes(page), `app.json 缺少页面 ${page}`)
  }
  const salesman = appJson.subPackages.find((item) => item.root === 'packages/salesman')
  for (const page of [
    'pages/customer/detail/index',
    'pages/performance/index',
    'pages/follow-up/index',
    'pages/visit/index',
    'pages/invite/index',
  ]) {
    assert.ok(salesman.pages.includes(page), `salesman 分包缺少页面 ${page}`)
  }
  assert.ok(appJson.permission['scope.userLocation'].desc.includes('拜访打卡'))
  assert.ok(appJson.requiredPrivateInfos.includes('getLocation'))

  const skeletonPages = [
    'pages/coupon/center/index',
    'pages/invoice/list/index',
    'packages/salesman/pages/performance/index',
    'packages/salesman/pages/invite/index',
    'packages/salesman/pages/customer/detail/index',
  ]
  for (const base of skeletonPages) {
    const wxml = read(`${base}.wxml`)
    const wxss = read(`${base}.wxss`)
    const tsSource = read(`${base}.ts`)
    assert.ok(wxml.includes('skeleton-host--loading'), `${base}.wxml 缺骨架 host`)
    assert.ok(wxml.includes('skeleton-host--exiting'), `${base}.wxml 缺骨架退场态`)
    assert.ok(wxml.includes('reduceMotion'), `${base}.wxml 缺 reduceMotion`)
    assert.ok(wxml.includes('内容没加载出来'), `${base}.wxml 缺 E6 文案`)
    assert.ok(wxml.includes('网络已断开'), `${base}.wxml 缺 E7 文案`)
    assert.ok(tsSource.includes('skeletonGateFor'), `${base}.ts 未接入骨架时序`)
    assert.ok(tsSource.includes('getReduceMotion'), `${base}.ts 未挂载减弱动态`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxss), `${base}.wxss 不得硬编码色值`)
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxml), `${base}.wxml 不得硬编码色值`)
    assert.ok(!wxml.includes('<button'), `${base}.wxml 不得使用原生 button`)
    assert.ok(!wxml.includes('暂无'), `${base}.wxml 不得使用「暂无」`)
  }

  // 表单页（跟进/拜访）：不铺骨架，整页 E6/E7/E3 齐备
  for (const base of ['packages/salesman/pages/follow-up/index', 'packages/salesman/pages/visit/index']) {
    const wxml = read(`${base}.wxml`)
    const wxss = read(`${base}.wxss`)
    assert.ok(!wxml.includes('skeleton-host'), `${base} 表单页不铺骨架`)
    assert.ok(wxml.includes('内容没加载出来'))
    assert.ok(wxml.includes('网络已断开'))
    assert.ok(wxml.includes('bindtap="goWorkbench"'))
    assert.ok(!/#[0-9a-fA-F]{3,6}/.test(wxss), `${base}.wxss 不得硬编码色值`)
    assert.ok(!wxml.includes('暂无'))
  }

  // 422 中文字段、代收/配送费/业务员关键锚点
  for (const rel of [
    'pages/coupon/center/index.ts',
    'packages/salesman/pages/customer/detail/index.ts',
    'packages/salesman/pages/follow-up/index.ts',
    'packages/salesman/pages/visit/index.ts',
    'packages/delivery/pages/reject/index.ts',
  ]) {
    assert.ok(read(rel).includes('fieldLabel'), `${rel} 422 应走 fieldLabel 中文字段`)
  }
  const homeWxml = read('packages/delivery/pages/home/index.wxml')
  assert.ok(homeWxml.includes('代收货款待上交'))
  assert.ok(homeWxml.includes('bindtap="goTransferRequests"'))
  assert.ok(homeWxml.includes('{{monthTotalText}}'))
  const tasksWxml = read('packages/delivery/pages/tasks/index.wxml')
  assert.ok(tasksWxml.includes('转单申请'))
  assert.ok(tasksWxml.includes("activeTab === 'all'"))
  const feesWxml = read('packages/delivery/pages/fees/index.wxml')
  assert.ok(feesWxml.includes('待签收预估'))
  assert.ok(feesWxml.includes('bindtap="onOpenTask"'))
  assert.ok(feesWxml.includes('bindtap="onTabTap"'))
  const commissionWxml = read('packages/salesman/pages/commission/index.wxml')
  assert.ok(commissionWxml.includes('filter-tabs'))
  assert.ok(commissionWxml.includes('bindtap="onToggleItem"'))
  const customerWxml = read('packages/salesman/pages/customer/detail/index.wxml')
  assert.ok(customerWxml.includes('客户订单'))
  assert.ok(customerWxml.includes('还没有订单'))
  assert.ok(customerWxml.includes('还没有跟进记录'))
  assert.ok(customerWxml.includes('bindtap="onSaveEdit"'))

  // 返工静态守卫
  assert.ok(read('pages/invoice/list/index.wxml').includes('bindtap="onOpenTitles"'))
  assert.ok(read('pages/invoice/list/index.wxml').includes('maxlength="64"'))
  assert.ok(read('pages/invoice/list/index.wxml').includes('还没有发票抬头'))
  assert.ok(read('pages/order/detail/index.wxml').includes('业务员只读'))
  assert.ok(read('pages/order/detail/index.wxml').includes('wx:if="{{order && !staffReadOnly}}"'))
  assert.ok(!read('packages/delivery/pages/fees/index.ts').includes('settled_cent` 恒为 0'))
  assert.ok(read('packages/delivery/pages/fees/index.wxml').includes('当前身份不能查看配送费'))
  assert.ok(read('pages/coupon/center/index.wxml').includes('center-footer'))
  assert.ok(read('pages/coupon/center/index.wxml').includes('claimingId !== 0'))
  assert.ok(read('pages/coupon/center/index.wxss').includes('.claim-btn::after'))
  assert.ok(read('pages/coupon/center/index.wxss').includes('var(--layout-tap-target-min)'))
  assert.ok(read('packages/salesman/pages/commission/index.wxss').includes('.filter-tab::after'))
  assert.ok(read('packages/delivery/pages/reject/index.wxss').includes('.issue-type::after'))
  assert.ok(read('packages/delivery/pages/task/detail/index.wxml').includes('交接要求'))
  assert.ok(read('packages/delivery/pages/task/detail/index.wxml').includes('取货时请核对箱数与三联单'))

  // P1 修复守卫：邀请页 token 复用（下拉刷新不得重复创建 token）
  const inviteTs = read('packages/salesman/pages/invite/index.ts')
  assert.ok(inviteTs.includes('validCachedInvite'), '邀请页需从缓存读取有效 invite')
  assert.ok(inviteTs.includes('writeScopedCache(INVITE_CACHE_KEY, invite)'), '创建后需回写 scoped 缓存')
  assert.ok(inviteTs.includes('if (!forceCreate)'), '下拉刷新/重试不得强制新建')
  assert.ok(inviteTs.includes('this.load(true)'), '重新生成是唯一绕过缓存的入口')
  assert.ok(inviteTs.includes('expires - Date.now() < INVITE_EXPIRE_SKEW_MS'), '需按 expires_at 判断有效性')
  assert.ok(inviteTs.includes('gate.cancel()'), '缓存命中分支必须 cancel 骨架定时器（防 timedOut 污染）')
  assert.match(inviteTs, /writeScopedCache\(INVITE_CACHE_KEY, invite\)\s*\n\s*if \(showSkeleton && gate\.isTimedOut\(\)\)/, '写缓存必须在超时早退之前（防重试重复落库）')
  assert.ok(inviteTs.includes('onShareAppMessage'), '邀请页需实现分享回调')
  assert.ok(inviteTs.includes('encodeURIComponent(token)'), '分享路径需携带编码后的 invite token')
  assert.ok(inviteTs.includes('/pages/register/index?invite_token='), '分享落地页需为注册页并带 invite_token')
  assert.ok(inviteTs.includes('syncShareMenu'), '邀请页需按 token 就绪态同步转发菜单')
  assert.ok(inviteTs.includes('hideShareMenu'), '未就绪/失败/403 需隐藏转发菜单')
  const deliveryHomeWxss = read('packages/delivery/pages/home/index.wxss')
  assert.ok(deliveryHomeWxss.includes('.hero-link') && deliveryHomeWxss.includes('min-height: var(--layout-tap-target-min)'))
  assert.ok(!deliveryHomeWxss.includes('min-height: 44rpx'))
  const appWxss = read('app.wxss')
  assert.ok(appWxss.includes('.tag--status.status-tone--commission-pending'))
  assert.ok(appWxss.includes('var(--color-status-commission-pending-fg)'))
  for (const rel of [
    'packages/salesman/pages/performance/index.wxss',
    'packages/salesman/pages/home/index.wxss',
  ]) {
    const wxss = read(rel)
    assert.ok(wxss.includes('grid-template-columns: repeat(2, minmax(0, 1fr))'), `${rel} 指标格改 2×2`)
    assert.ok(!wxss.includes('text-overflow: ellipsis'), `${rel} 指标金额不得省略`)
  }
})

test('order/result：业务员代客结算隐藏去支付并提示，客户本人不受影响', async (t) => {
  setupTimers(t)
  resetWx()
  const staff = loadPage(
    'pages/order/result/index.ts',
    {
      fetchOrder: async () =>
        makeOrder({
          status: 'pending_payment',
          customer_status: 'pending_payment',
          payment_method: 'online',
        }),
      createPayment: async () => {
        throw new Error('员工不得代付')
      },
    },
    { kind: 'salesperson', acting: 5 },
  )
  staff.page.onLoad({ orderNo: 'SO-2026-0001' })
  await settle(t)
  assert.equal(staff.page.data.staffViewer, true)
  assert.equal(staff.page.data.canPay, false, '员工代客不得展示可支付')
  assert.match(staff.page.data.payDisabledHint, /客户本人/)
  await staff.page.onPay()
  assert.equal(staff.calls.createPayment || 0, 0, '员工不得调用发起支付')
  assert.match(wxState.toast.at(-1).title, /客户本人/)
  const wxml = readFileSync(path.join(ROOT, 'pages/order/result/index.wxml'), 'utf8')
  assert.ok(wxml.includes('canPay && !staffViewer'))
  assert.ok(wxml.includes('payDisabledHint'))

  resetWx()
  const customer = loadPage(
    'pages/order/result/index.ts',
    {
      fetchOrder: async () =>
        makeOrder({
          status: 'pending_payment',
          customer_status: 'pending_payment',
          payment_method: 'online',
        }),
      createPayment: async () => ({ prepay: null, payment: null }),
    },
    { kind: 'customer' },
  )
  customer.page.onLoad({ orderNo: 'SO-2026-0001' })
  await settle(t)
  assert.equal(customer.page.data.staffViewer, false)
  assert.equal(customer.page.data.canPay, true, '客户本人在线待付款仍可支付')
  assert.equal(customer.page.data.payDisabledHint, '')
})
