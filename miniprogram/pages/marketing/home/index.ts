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
import { describeError } from '../../../utils/request'

Page({
  data: {
    loading: false,
    degraded: false,
    errorMessage: '',
    requestId: '',
    banners: [] as Array<SlotView & { image_path: string }>,
    navItems: [] as Array<SlotView & { image_path: string }>,
    popupAds: [] as Array<SlotView & { image_path: string }>,
    pages: [] as Array<{ slug: string; title: string }>,
  },

  onLoad() {
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const layout = await fetchHomeLayout()
      const view = buildHomeView(layout)
      const [banners, navItems, popupAds] = await Promise.all([
        hydrateImages(view.banners, downloadPublicImage),
        hydrateImages(view.navItems, downloadPublicImage),
        hydrateImages(view.popupAds, downloadPublicImage),
      ])
      this.setData({
        loading: false,
        degraded: false,
        banners,
        navItems,
        popupAds,
        pages: view.pages,
      })
    } catch (error) {
      const view = describeError(error)
      // 降级默认页：布局清空但页面结构保留，不拿旧缓存冒充最新配置。
      this.setData({
        loading: false,
        degraded: true,
        banners: [],
        navItems: [],
        popupAds: [],
        pages: [],
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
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
