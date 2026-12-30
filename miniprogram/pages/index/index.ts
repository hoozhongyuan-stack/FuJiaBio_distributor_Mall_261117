/**
 * 入口页：登录态展示 + 功能入口。
 *
 * 未登录主入口为微信登录（`wx.login` -> `/auth/mini/login` code2Session），未绑手机号引导 `getPhoneNumber` 授权绑定；
 * 手机号直登仅保留给非生产开发/测试；已登录首屏保留搜索、Banner、公告、
 * 4 个主快捷入口（含常购清单 MP-P10）与角色工作台卡；活动/消息/券/售后等入口统一归「我的」（C-22 / D7）。
 */

import {
  addCartItem,
  downloadPublicImage,
  fetchCustomerProfile,
  fetchHomeLayout,
  fetchMe,
  fetchProducts,
  LoginResult,
  MeInfo,
  miniLogin,
  miniWechatLogin,
  ProductSummary,
} from '../../utils/api'
import { DEV_MOCK_NOTICE, isDevMockSession } from '../../utils/devMock'
import { InputEvent } from '../../utils/events'
import { identityKindText } from '../../utils/format'
import { resolvePublicFileImage } from '../../utils/catalog'
import { buildHomeView, hydrateImages, MarketingLink, SlotView } from '../../utils/marketing'
import { fenToYuan } from '../../utils/money'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError } from '../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import {
  clearActingScope,
  clearDevMockToken,
  clearToken,
  getActingCustomerProfile,
  hasToken,
  setToken,
} from '../../utils/session'
import { setCartBadge, syncTabBar } from '../../utils/tabbar'
import { wxLoginCode } from '../../utils/wxLogin'

interface HomeProductView {
  product_id: number
  name: string
  cover_url: string
  price_text: string
  sku_unit_id: number | null
  min_order_qty: number
  unit_name: string
  can_add_to_cart: boolean
}

Page({
  data: {
    checking: true,
    loggedIn: false,
    phone: '',
    loggingIn: false,
    identityCode: '',
    identityText: '',
    groupName: '',
    customerName: '',
    canAssist: false,
    isSalesman: false,
    isCourier: false,
    actingCompany: '',
    errorMessage: '',
    requestId: '',
    noticeMessage: '',
    noticeRequestId: '',
    keyword: '',
    loginFocus: false,
    needBindPhone: false,
    phoneBindHint: '',
    canBindPlainPhone: isDevelopEnv(),
    banners: [] as Array<SlotView & { image_path: string }>,
    bannerIndex: 0,
    notices: [] as Array<SlotView & { image_path: string }>,
    noticeVisible: false,
    products: [] as HomeProductView[],
    productsLoading: false,
    productsError: '',
    addingProductId: 0,
    devMock: false,
    devMockNotice: DEV_MOCK_NOTICE,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    loaded: false,
  },

  onShow() {
    this.setData({ devMock: isDevMockSession(), reduceMotion: getReduceMotion() })
    syncTabBar(this, 0)
    void this.refresh()
  },

  /** 页面首屏就绪后拉取首页运营位与热销推荐（不阻塞登录态刷新）。 */
  onReady() {
    if (hasToken()) {
      void this.loadHomeContent()
    } else {
      void this.loadGuestContent()
    }
  },

  /** 未登录游客态（E4）：保留搜索与热销商品楼层；运营位需客户会话，不请求。 */
  async loadGuestContent() {
    this.setData({ banners: [], bannerIndex: 0, notices: [], noticeVisible: false })
    await this.loadProducts(this.data.keyword)
  },

  onLoginGuide() {
    this.setData({ loginFocus: true })
  },

  /** 游客点击加购：按 E4 降级为登录引导，不发起加购请求。 */
  onGuestAdd() {
    this.setData({ loginFocus: true })
    wx.showToast({ title: '登录后查看专属采购价', icon: 'none' })
  },

  /** 首页搜索 / Banner / 热销推荐：复用既有 `/home-layout` 与 `/products` 接口。 */
  async loadHomeContent() {
    await Promise.all([this.loadBanners(), this.loadProducts(this.data.keyword)])
  },

  async loadBanners() {
    if (!hasToken()) {
      this.setData({ banners: [], bannerIndex: 0, notices: [] })
      return
    }
    try {
      const layout = await fetchHomeLayout()
      const view = buildHomeView(layout)
      const banners = await hydrateImages(view.banners, downloadPublicImage)
      const notices = await hydrateImages(view.notices ?? [], downloadPublicImage)
      this.setData({ banners, bannerIndex: 0, notices })
    } catch {
      // 营销位失败不阻断首页入口；搜索/热销独立加载。
      this.setData({ banners: [], bannerIndex: 0, notices: [] })
    }
  },

  /** 轮播切换时同步外部标题卡；圆点留在图片区内，标题卡不随 swiper 叠层。 */
  onBannerChange(event: { detail: { current?: number } }) {
    const current = event.detail.current
    if (typeof current === 'number' && current >= 0 && current < this.data.banners.length) {
      this.setData({ bannerIndex: current })
    }
  },

  async loadProducts(keyword: string) {
    this.setData({ productsLoading: true, productsError: '' })
    try {
      const response = await fetchProducts({
        keyword: keyword.trim(),
        page: 1,
        page_size: 6,
      })
      const authenticated = hasToken()
      const products = await Promise.all(
        response.items.map(async (item: ProductSummary) => ({
          product_id: item.product_id,
          name: item.name,
          // cover_url 为公开 file_id 字符串：已登录经 GET /files/{id} 取图；游客/失败/非数字走占位
          cover_url: await resolvePublicFileImage(item.cover_url, downloadPublicImage, authenticated),
          price_text: productPriceText(item),
          sku_unit_id: item.sku_unit_id === undefined ? null : item.sku_unit_id,
          min_order_qty:
            item.min_order_qty === undefined || item.min_order_qty === null || item.min_order_qty < 1
              ? 1
              : item.min_order_qty,
          unit_name: item.unit_name === undefined || item.unit_name === null ? '' : item.unit_name,
          can_add_to_cart: item.can_add_to_cart === true,
        })),
      )
      this.setData({ products, productsLoading: false })
    } catch (error) {
      const view = describeError(error)
      this.setData({ productsLoading: false, productsError: view.message })
    }
  },

  onKeywordInput(event: InputEvent) {
    this.setData({ keyword: event.detail.value })
  },

  onSearch() {
    void this.loadProducts(this.data.keyword)
  },

  retryProducts() {
    void this.loadProducts(this.data.keyword)
  },

  onBannerTap(event: { currentTarget: { dataset: { index?: number } } }) {
    const index = event.currentTarget.dataset.index
    if (index === undefined) return
    const banner = this.data.banners[index]
    if (banner !== undefined) this.openBannerLink(banner.link)
  },

  openBannerLink(link: MarketingLink) {
    if (link.kind === 'page') {
      wx.navigateTo({ url: link.path })
      return
    }
    if (link.kind === 'url' && link.url !== null) {
      wx.setClipboardData({ data: link.url })
      wx.showToast({ title: '链接已复制', icon: 'none' })
      return
    }
    if (link.kind !== 'none') {
      wx.showToast({ title: '请在对应业务页查看', icon: 'none' })
    }
  },

  onProductTap(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = event.currentTarget.dataset.id
    if (id === undefined || id <= 0) return
    wx.navigateTo({ url: `/pages/product/detail/index?productId=${id}` })
  },

  /** 热销卡快捷加购：直接用列表返回的默认销售单位与起订量加入购物车。 */
  async onQuickAdd(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = event.currentTarget.dataset.id
    if (id === undefined || this.data.addingProductId !== 0) return
    const product = this.data.products.find((item) => item.product_id === id)
    if (product === undefined) return
    if (!product.can_add_to_cart || product.sku_unit_id === null) {
      wx.showToast({ title: '该商品暂不可加购', icon: 'none' })
      return
    }
    this.setData({ addingProductId: id })
    try {
      const cart = await addCartItem(product.sku_unit_id, product.min_order_qty)
      const count = cart.items.reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      wx.showToast({ title: '已加入购物车', icon: 'success' })
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    } finally {
      this.setData({ addingProductId: 0 })
    }
  },

  /** 公告条：打开公告弹层（内容来自 /home-layout notices 运营位）。 */
  onNoticeTap() {
    if (this.data.notices.length === 0) return
    this.setData({ noticeVisible: true })
  },

  closeNotice() {
    this.setData({ noticeVisible: false })
  },

  noop() {
    // 阻止弹层内容区点击冒泡关闭
  },

  onNoticeItemTap(event: { currentTarget: { dataset: { index?: number } } }) {
    const index = event.currentTarget.dataset.index
    if (index === undefined) return
    const notice = this.data.notices[index]
    if (notice === undefined) return
    this.setData({ noticeVisible: false })
    this.openBannerLink(notice.link)
  },

  /** 常购清单（MP-P10 / V2-B-05）：客户历史订单聚合页。 */
  goFrequent() {
    wx.navigateTo({ url: '/pages/frequent/index' })
  },

  /** 有令牌就拉一次 `/auth/me`，令牌失效时请求层会清令牌并回到本页。 */
  async refresh() {
    const profile = getActingCustomerProfile()
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ checking: false, timedOut: true })
      },
      () => {
        this.setData({ checking: false })
      },
    )
    if (!hasToken()) {
      gate.cancel()
      this.setData({
        checking: false,
        timedOut: false,
        skeletonSlow: false,
        skeletonState: 'done',
        loaded: true,
        loggedIn: false,
        identityCode: '',
        identityText: '',
        groupName: '',
        customerName: '',
        canAssist: false,
        isSalesman: false,
        isCourier: false,
        actingCompany: profile === null ? '' : profile.company_name,
      })
      return
    }

    // 有缓存内容（loaded=true）的 onShow 静默刷新，不闪骨架；最短 300ms 只约束首次真实加载
    const firstLoad = !this.data.loaded
    if (firstLoad) {
      this.setData({ checking: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
      gate.start()
    } else {
      this.setData({ timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    }
    try {
      const me = await fetchMe()
      if (firstLoad && gate.isTimedOut()) return
      this.setData({
        loaded: true,
        loggedIn: true,
        identityCode: me.identity_code,
        identityText: identityKindText(me.identity_kind),
        groupName: me.group_name === undefined ? '' : me.group_name,
        canAssist: me.identity_kind === 'salesperson' || me.identity_kind === 'staff',
        isSalesman: me.identity_kind === 'salesperson',
        isCourier: me.identity_kind === 'courier',
        actingCompany: profile === null ? '' : profile.company_name,
        noticeMessage: '',
        noticeRequestId: '',
      })
      // 客户角色补充展示客户名（/customers/me 的 company_name）；失败静默回退到身份编码。
      void this.loadCustomerName(me.identity_kind)
      if (firstLoad) gate.finish()
    } catch (error) {
      if (firstLoad && gate.isTimedOut()) return
      const view = describeError(error)
      if (firstLoad) {
        this.setData({
          loaded: true,
          loggedIn: false,
          customerName: '',
          errorMessage: view.message,
          requestId: view.request_id,
        })
        gate.finish()
        return
      }
      // 有缓存内容的 onShow 静默刷新失败：保留身份与内容，顶部提示条给出重试，不切回 E4 登录引导。
      if (this.data.loggedIn) {
        this.setData({ noticeMessage: view.message, noticeRequestId: view.request_id })
        return
      }
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  retryLoad() {
    void this.refresh()
  },

  /**
   * 角色卡客户名：`/auth/me` 只返回身份编码/分组，客户名取自 `/customers/me` 的 `company_name`。
   * 非客户角色、开发期 Mock、无档案或请求失败时静默回退为身份编码，不阻断首页。
   */
  async loadCustomerName(identityKind: string) {
    if (identityKind !== 'customer' || isDevMockSession()) {
      if (this.data.customerName !== '') this.setData({ customerName: '' })
      return
    }
    try {
      const profile = await fetchCustomerProfile()
      this.setData({ customerName: profile.company_name === undefined ? '' : profile.company_name })
    } catch {
      this.setData({ customerName: '' })
    }
  },

  onPhoneInput(event: InputEvent) {
    this.setData({ phone: event.detail.value })
  },

  /** 统一收口登录成功后的首屏状态与三端身份分流（customer / salesperson / courier）。 */
  applyLoggedInState(me: MeInfo) {
    this.setData({
      checking: false,
      loaded: true,
      loggingIn: false,
      loggedIn: true,
      loginFocus: false,
      needBindPhone: false,
      phoneBindHint: '',
      phone: '',
      identityCode: me.identity_code,
      identityText: identityKindText(me.identity_kind),
      groupName: me.group_name === undefined ? '' : me.group_name,
      customerName: '',
      canAssist: me.identity_kind === 'salesperson' || me.identity_kind === 'staff',
      isSalesman: me.identity_kind === 'salesperson',
      isCourier: me.identity_kind === 'courier',
      actingCompany: '',
      noticeMessage: '',
      noticeRequestId: '',
      devMock: isDevMockSession(),
    })
    void this.loadCustomerName(me.identity_kind)
    wx.showToast({ title: '登录成功', icon: 'success' })
    // 业务员登录后按身份分流到业务员工作台；客户与配送员保留入口页原行为。
    if (me.identity_kind === 'salesperson') {
      wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
      return
    }
    // 开发期 Mock 无后端，不发首页运营位/商品请求。
    if (!isDevMockSession()) void this.loadHomeContent()
  },

  /** 生产微信登录主入口：`wx.login` 取 code 走 `code2Session`；未绑手机号时展示手机号授权绑定。 */
  async onWechatLogin() {
    if (this.data.loggingIn) return
    this.setData({ loggingIn: true, loginFocus: false, errorMessage: '', requestId: '' })
    try {
      const code = await wxLoginCode()
      const result = await miniWechatLogin({ code })
      const me = await persistTokenAndFetchMe(result)
      this.applyLoggedInState(me)
    } catch (error) {
      if (backendErrorCode(error) === 'WECHAT_PHONE_UNBOUND') {
        this.setData({
          loggingIn: false,
          needBindPhone: true,
          loginFocus: false,
          errorMessage: '',
          requestId: '',
          phoneBindHint: this.data.canBindPlainPhone
            ? '当前微信尚未绑定手机号，请点击下方「微信手机号授权」完成绑定（开发环境也可填写已开通手机号绑定）。'
            : '当前微信尚未绑定手机号，请点击下方「微信手机号授权」完成绑定。',
        })
        return
      }
      const view = describeError(error)
      this.setData({ loggingIn: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  /** 微信 `getPhoneNumber` 按钮回调：`e.detail.code` 作为 `phone_code` 换已验证手机号完成生产绑号。 */
  async onGetPhoneNumber(event: { detail?: { code?: string } }) {
    if (this.data.loggingIn) return
    const detail = event && event.detail ? event.detail : undefined
    const phoneCode = detail && typeof detail.code === 'string' ? detail.code.trim() : ''
    if (!phoneCode) {
      wx.showToast({ title: '未授权手机号，请重试', icon: 'none' })
      return
    }
    this.setData({ loggingIn: true, errorMessage: '', requestId: '' })
    try {
      // wx.login code 与 phone_code 均一次性且需同次会话，这里重新取新 wx.login code。
      const code = await wxLoginCode()
      const result = await miniWechatLogin({ code, phone_code: phoneCode })
      const me = await persistTokenAndFetchMe(result)
      this.applyLoggedInState(me)
    } catch (error) {
      const view = describeError(error)
      this.setData({ loggingIn: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  async onLogin() {
    if (this.data.loggingIn) return

    if (this.data.needBindPhone) {
      const bindPhone = this.data.phone.trim()
      if (!/^\d{6,20}$/.test(bindPhone)) {
        wx.showToast({ title: '请输入正确的手机号', icon: 'none' })
        return
      }
      this.setData({ loggingIn: true, loginFocus: false, errorMessage: '', requestId: '' })
      try {
        const code = await wxLoginCode()
        const result = await miniWechatLogin({ code, phone: bindPhone })
        const me = await persistTokenAndFetchMe(result)
        this.applyLoggedInState(me)
      } catch (error) {
        if (backendErrorCode(error) === 'WECHAT_PHONE_UNBOUND') {
          this.setData({
            loggingIn: false,
            errorMessage: '生产环境请使用「微信手机号授权」按钮完成绑定；明文手机号不作为生产绑号凭证。',
          })
          return
        }
        const view = describeError(error)
        this.setData({ loggingIn: false, errorMessage: view.message, requestId: view.request_id })
      }
      return
    }

    const phone = this.data.phone.trim()
    if (!/^\d{6,}$/.test(phone)) {
      wx.showToast({ title: '请输入正确的手机号', icon: 'none' })
      return
    }

    this.setData({ loggingIn: true, loginFocus: false, errorMessage: '', requestId: '' })
    try {
      const me = await fetchMeAfterLogin(phone)
      this.applyLoggedInState(me)
    } catch (error) {
      const view = describeError(error)
      this.setData({ loggingIn: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  onLogout() {
    clearToken()
    clearActingScope()
    this.setData({
      loaded: true,
      loggedIn: false,
      identityCode: '',
      identityText: '',
      groupName: '',
      customerName: '',
      canAssist: false,
      isSalesman: false,
      isCourier: false,
      actingCompany: '',
      errorMessage: '',
      requestId: '',
      noticeMessage: '',
      noticeRequestId: '',
      keyword: '',
      loginFocus: false,
      needBindPhone: false,
      phoneBindHint: '',
      banners: [],
      bannerIndex: 0,
      notices: [],
      noticeVisible: false,
      products: [],
      productsLoading: false,
      productsError: '',
      devMock: isDevMockSession(),
    })
    setCartBadge(0)
    wx.showToast({ title: '已退出登录', icon: 'none' })
    void this.loadGuestContent()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  goCart() {
    wx.switchTab({ url: '/pages/cart/index' })
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },

  goCouponCenter() {
    wx.navigateTo({ url: '/pages/coupon/center/index' })
  },

  goSalesman() {
    wx.navigateTo({ url: '/packages/salesman/pages/home/index' })
  },

  goDelivery() {
    wx.navigateTo({ url: '/packages/delivery/pages/home/index' })
  },

  goProfile() {
    wx.switchTab({ url: '/pages/profile/index' })
  },

  goRegister() {
    wx.navigateTo({ url: '/pages/register/index' })
  },
})

/** 商品列表价：未获准看价时不返回 `price_range_cent`，价格位显示「登录查看」。 */
function productPriceText(item: ProductSummary): string {
  const range = item.price_range_cent
  if (range === undefined || range === null) return '登录查看'
  if (range.min === range.max) return `¥${fenToYuan(range.min)}`
  return `¥${fenToYuan(range.min)}~${fenToYuan(range.max)}`
}

async function persistTokenAndFetchMe(result: LoginResult): Promise<MeInfo> {
  if (!isDevMockSession()) {
    clearDevMockToken()
    setToken(result.token)
  }
  // 换账号后不能沿用上一个客户的代客范围与缓存。
  clearActingScope()
  return fetchMe()
}

/** 登录后立刻取一次身份快照，避免入口页出现「已登录但不知道是谁」的空窗。 */
async function fetchMeAfterLogin(phone: string) {
  const result = await miniLogin(phone)
  return persistTokenAndFetchMe(result)
}

/** 仅微信开发者工具 `develop` 版本展示明文手机号辅助绑定入口（生产后端同样 fail-closed）。 */
function isDevelopEnv(): boolean {
  try {
    if (typeof wx === 'undefined' || typeof wx.getAccountInfoSync !== 'function') return false
    const info = wx.getAccountInfoSync()
    return info !== null && info !== undefined && info.miniProgram !== undefined && info.miniProgram.envVersion === 'develop'
  } catch {
    return false
  }
}

function backendErrorCode(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'code' in error) {
    const code = (error as { code?: unknown }).code
    if (typeof code === 'string') return code
  }
  return ''
}
