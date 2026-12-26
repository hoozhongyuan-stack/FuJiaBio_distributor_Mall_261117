/**
 * 营销首页（M5-02）：读取 `/home-layout` 渲染 Banner / 导航 / 弹窗 / 活动页入口。
 *
 * 服务端只返回启用且在时间窗内的运营位与已发布微页面；加载失败或下线时展示降级默认页。
 */

import { downloadPublicImage, fetchHomeLayout } from '../../../utils/api'
import {
  buildHomeView,
  hydrateImages,
  MarketingLink,
  SlotView,
} from '../../../utils/marketing'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { hasToken } from '../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

Page({
  data: {
    loading: false,
    loaded: false,
    guest: false,
    degraded: false,
    errorKind: '',
    errorMessage: '',
    requestId: '',
    banners: [] as Array<SlotView & { image_path: string }>,
    navItems: [] as Array<SlotView & { image_path: string }>,
    popupAds: [] as Array<SlotView & { image_path: string }>,
    pages: [] as Array<{ slug: string; title: string }>,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onLoad() {
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    if (!hasToken()) {
      this.applyGuest()
      return
    }
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6/E7，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.degraded) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    this.setData({
      loading: true,
      guest: false,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const layout = await fetchHomeLayout()
      if (showSkeleton && gate.isTimedOut()) return
      const view = buildHomeView(layout)
      const [banners, navItems, popupAds] = await Promise.all([
        hydrateImages(view.banners, downloadPublicImage),
        hydrateImages(view.navItems, downloadPublicImage),
        hydrateImages(view.popupAds, downloadPublicImage),
      ])
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        loading: false,
        degraded: false,
        errorKind: '',
        banners,
        navItems,
        popupAds,
        pages: view.pages,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const offline = isApiError(error) && error.status === 0
      const errorKind = offline ? 'offline' : 'failed'
      if (showSkeleton) {
        // 降级默认页：布局清空但页面结构保留，不拿旧缓存冒充最新配置。
        gate.cancel()
        this.setData({
          loading: false,
          skeletonState: 'done',
          degraded: true,
          errorKind,
          banners: [],
          navItems: [],
          popupAds: [],
          pages: [],
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        // 已有内容时静默刷新失败：保留内容 + 顶部提示条。
        this.setData({
          loading: false,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  /** 游客态（E4）：`/home-layout` 仅客户会话可读（匿名 401），无令牌不发请求。 */
  applyGuest() {
    this.setData({
      guest: true,
      loading: false,
      loaded: false,
      degraded: false,
      errorKind: '',
      errorMessage: '',
      requestId: '',
      banners: [],
      navItems: [],
      popupAds: [],
      pages: [],
      skeletonState: 'done',
      skeletonSlow: false,
      timedOut: false,
    })
  },

  goLogin() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  retry() {
    void this.load()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  onSlotTap(event: { currentTarget: { dataset: { scope?: string; index?: number } } }) {
    const { scope, index } = event.currentTarget.dataset
    if (index === undefined) return
    const list =
      scope === 'banners'
        ? this.data.banners
        : scope === 'popup'
          ? this.data.popupAds
          : this.data.navItems
    const slot = list[index]
    if (slot !== undefined) this.openLink(slot.link)
  },

  onPageTap(event: { currentTarget: { dataset: { slug?: string } } }) {
    const slug = event.currentTarget.dataset.slug
    if (slug === undefined || slug === '') return
    wx.navigateTo({ url: `/pages/marketing/page/index?slug=${encodeURIComponent(slug)}` })
  },

  openLink(link: MarketingLink) {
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
})
