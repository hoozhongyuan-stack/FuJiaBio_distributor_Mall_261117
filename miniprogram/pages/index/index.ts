/**
 * 入口页：登录态展示 + 功能入口。
 *
 * 未登录给手机号直登（开发期后端 `/auth/mini/login`）；已登录按身份给出
 * 购物车 / 我的订单 / 我的券 / 我的售后，非客户身份额外给「代客下单」。
 */

import {
  addCartItem,
  downloadPublicImage,
  fetchHomeLayout,
  fetchMe,
  fetchProducts,
  miniLogin,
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
    banners: [] as Array<SlotView & { image_path: string }>,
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
    this.setData({ banners: [], notices: [], noticeVisible: false })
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
      this.setData({ banners: [], notices: [] })
      return
    }
    try {
      const layout = await fetchHomeLayout()
      const view = buildHomeView(layout)
      const banners = await hydrateImages(view.banners, downloadPublicImage)
      const notices = await hydrateImages(view.notices ?? [], downloadPublicImage)
      this.setData({ banners, notices })
    } catch {
      // 营销位失败不阻断首页入口；搜索/热销独立加载。
      this.setData({ banners: [], notices: [] })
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

  /** 常购清单（N-01）属 MP-B5 全新开发，这里只做占位提示，不造演示数据。 */
  onComingSoon() {
    wx.showToast({ title: '常购清单正在准备中，敬请期待', icon: 'none' })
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
      if (firstLoad) gate.finish()
    } catch (error) {
      if (firstLoad && gate.isTimedOut()) return
      const view = describeError(error)
      if (firstLoad) {
        this.setData({
          loaded: true,
          loggedIn: false,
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

  onPhoneInput(event: InputEvent) {
    this.setData({ phone: event.detail.value })
  },

  async onLogin() {
    if (this.data.loggingIn) return
    const phone = this.data.phone.trim()
    if (!/^\d{6,}$/.test(phone)) {
      wx.showToast({ title: '请输入正确的手机号', icon: 'none' })
      return
    }

    this.setData({ loggingIn: true, loginFocus: false, errorMessage: '', requestId: '' })
    try {
      const me = await fetchMeAfterLogin(phone)
      this.setData({
        checking: false,
        loaded: true,
        loggingIn: false,
        loggedIn: true,
        loginFocus: false,
        phone: '',
        identityCode: me.identity_code,
        identityText: identityKindText(me.identity_kind),
        groupName: me.group_name === undefined ? '' : me.group_name,
        canAssist: me.identity_kind === 'salesperson' || me.identity_kind === 'staff',
        isSalesman: me.identity_kind === 'salesperson',
        isCourier: me.identity_kind === 'courier',
        actingCompany: '',
        noticeMessage: '',
        noticeRequestId: '',
        devMock: isDevMockSession(),
      })
      wx.showToast({ title: '登录成功', icon: 'success' })
      // 业务员登录后按身份分流到业务员工作台；客户与配送员保留入口页原行为。
      if (me.identity_kind === 'salesperson') {
        wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
        return
      }
      // 开发期 Mock 无后端，不发首页运营位/商品请求。
      if (!isDevMockSession()) void this.loadHomeContent()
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
      banners: [],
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

  goCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  goCouponCenter() {
    wx.navigateTo({ url: '/pages/coupon/center/index' })
  },

  goMarketing() {
    wx.navigateTo({ url: '/pages/marketing/home/index' })
  },

  goNotifications() {
    wx.navigateTo({ url: '/pages/notifications/index' })
  },

  goAfterSales() {
    wx.navigateTo({ url: '/packages/aftersale/pages/home/index' })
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

/** 登录后立刻取一次身份快照，避免入口页出现「已登录但不知道是谁」的空窗。 */
async function fetchMeAfterLogin(phone: string) {
  const result = await miniLogin(phone)
  if (!isDevMockSession()) {
    clearDevMockToken()
    setToken(result.token)
  }
  // 换账号后不能沿用上一个客户的代客范围与缓存。
  clearActingScope()
  return fetchMe()
}
