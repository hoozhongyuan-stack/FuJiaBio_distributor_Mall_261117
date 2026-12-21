/**
 * 微页面公开展示（M5-02）：按 slug 读取 `/pages/{slug}`，仅渲染已发布版本。
 *
 * 服务端已按 sanitize 契约清洗；客户端再次纯文本化，不解析 HTML。
 * 页面不存在/已下线/草稿（404）时降级为默认空页。
 */

import { downloadPublicImage, fetchPublishedPage } from '../../../utils/api'
import { buildRenderBlocks, hydrateBlockImages, RenderBlock } from '../../../utils/marketing'
import { describeError, isApiError } from '../../../utils/request'

Page({
  data: {
    loading: false,
    degraded: false,
    errorMessage: '',
    requestId: '',
    slug: '',
    title: '',
    versionNo: 0,
    blocks: [] as RenderBlock[],
  },

  onLoad(query: Record<string, string | undefined>) {
    const raw = query === undefined || query === null ? undefined : query.slug
    const slug = typeof raw === 'string' ? decodeURIComponent(raw).trim() : ''
    if (slug === '') {
      this.setData({ degraded: true, errorMessage: '缺少页面标识' })
      return
    }
    this.setData({ slug })
    void this.load(slug)
  },

  async load(slug: string) {
    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const page = await fetchPublishedPage(slug)
      const blocks = await hydrateBlockImages(buildRenderBlocks(page.components), downloadPublicImage)
      this.setData({
        loading: false,
        degraded: false,
        title: page.title,
        versionNo: page.version_no,
        blocks,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        loading: false,
        degraded: true,
        title: '',
        versionNo: 0,
        blocks: [],
        errorMessage: isApiError(error) && error.status === 404 ? '页面已下线或不存在' : view.message,
        requestId: view.request_id,
      })
    }
  },
})
