/**
 * 微页面公开展示（M5-02）：按 slug 读取 `/pages/{slug}`，仅渲染已发布版本。
 *
 * 服务端已按 sanitize 契约清洗；客户端再次纯文本化，不解析 HTML。
 * 页面不存在/已下线/草稿（404）时降级为默认空页。
 */

import { downloadPublicImage, fetchPublishedPage } from '../../../utils/api'
import { buildRenderBlocks, hydrateBlockImages, RenderBlock } from '../../../utils/marketing'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

Page({
  data: {
    loading: false,
    loaded: false,
    degraded: false,
    errorKind: '',
    errorMessage: '',
    requestId: '',
    slug: '',
    title: '',
    versionNo: 0,
    blocks: [] as RenderBlock[],
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onLoad(query: Record<string, string | undefined>) {
    const raw = query === undefined || query === null ? undefined : query.slug
    const slug = typeof raw === 'string' ? decodeURIComponent(raw).trim() : ''
    if (slug === '') {
      this.setData({ degraded: true, errorKind: 'invalid', errorMessage: '缺少页面标识', loading: false })
      return
    }
    this.setData({ slug })
    void this.load(slug)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    if (this.data.slug === '') {
      wx.stopPullDownRefresh()
      return
    }
    void this.load(this.data.slug).then(() => wx.stopPullDownRefresh())
  },

  async load(slug: string) {
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6/E7/占位，重试时重新进入骨架。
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
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const page = await fetchPublishedPage(slug)
      if (showSkeleton && gate.isTimedOut()) return
      const blocks = await hydrateBlockImages(buildRenderBlocks(page.components), downloadPublicImage)
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        loading: false,
        degraded: false,
        errorKind: '',
        title: page.title,
        versionNo: page.version_no,
        blocks,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const is404 = isApiError(error) && error.status === 404
      const offline = isApiError(error) && error.status === 0
      const errorKind = is404 ? 'offline-page' : offline ? 'offline' : 'failed'
      const message = is404 ? '页面已下线或不存在' : view.message
      if (showSkeleton || is404) {
        if (showSkeleton) gate.cancel()
        this.setData({
          loading: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          degraded: true,
          errorKind,
          title: '',
          versionNo: 0,
          blocks: [],
          errorMessage: message,
          requestId: view.request_id,
        })
      } else {
        this.setData({
          loading: false,
          errorKind,
          errorMessage: message,
          requestId: view.request_id,
        })
      }
    }
  },

  retry() {
    if (this.data.slug !== '') void this.load(this.data.slug)
  },

  goHome() {
    wx.reLaunch({ url: '/pages/marketing/home/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
