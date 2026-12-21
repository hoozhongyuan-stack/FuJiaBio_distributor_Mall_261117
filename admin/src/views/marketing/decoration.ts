import { ApiError } from '@/api/http'
import type { PageComponent, PageComponentInput, PageRollbackResult } from '@/api/types'

export type SlotResource = 'banners' | 'nav-items' | 'popup-ads'

export const PAGE_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  published: '已发布',
  offline: '已下线',
}

export const VERSION_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  published: '已发布',
  archived: '已归档',
  offline: '已下线',
}

export const SLOT_STATUS_LABELS: Record<string, string> = {
  enabled: '已上线',
  disabled: '已停用',
}

export const SLOT_RESOURCE_LABELS: Record<SlotResource, string> = {
  banners: 'Banner',
  'nav-items': '导航',
  'popup-ads': '弹窗广告',
}

export const LINK_TYPES = ['none', 'page', 'product', 'category', 'coupon', 'url'] as const

export function pageStatusLabel(status: string): string {
  return PAGE_STATUS_LABELS[status] ?? status
}

export function versionStatusLabel(status: string): string {
  return VERSION_STATUS_LABELS[status] ?? status
}

export function slotStatusLabel(status: string): string {
  return SLOT_STATUS_LABELS[status] ?? status
}

/** 可回滚的历史版本（归档/下线版本才能作为回滚来源）。 */
export function canRollbackVersion(status: string): boolean {
  return status === 'archived' || status === 'offline'
}

/** 可下线：页面当前处于已发布状态。 */
export function canOfflinePage(status: string): boolean {
  return status === 'published'
}

/** 可发布：最新版本中没有已发布内容且存在草稿，或存在草稿版本。 */
export function canPublishPage(versions: { status: string }[]): boolean {
  return versions.some((version) => version.status === 'draft')
}

/** 取草稿版本；没有草稿时回退到最新版本（用于编辑表单回显）。 */
export function editableVersion<T extends { status: string; version_no: number }>(
  versions: T[],
): T | null {
  if (versions.length === 0) return null
  const draft = versions.find((version) => version.status === 'draft')
  if (draft) return draft
  return [...versions].sort((a, b) => b.version_no - a.version_no)[0] ?? null
}

export function componentsToJson(components: PageComponent[]): string {
  return JSON.stringify(
    components.map((component) => ({
      component_type: component.component_type,
      sort_no: component.sort_no,
      title: component.title,
      config: component.config,
      ref_ids: component.ref_ids,
    })),
    null,
    2,
  )
}

/** 解析组件 JSON；必须是非空对象数组，元素至少含 `component_type` 与 `sort_no`。 */
export function parseComponentsJson(text: string): PageComponentInput[] {
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    throw new Error('组件配置不是合法 JSON')
  }
  if (!Array.isArray(parsed) || parsed.length === 0) {
    throw new Error('组件配置必须是非空数组')
  }
  return parsed.map((raw, index) => {
    if (!raw || typeof raw !== 'object') {
      throw new Error(`第 ${index + 1} 个组件必须是对象`)
    }
    const item = raw as Record<string, unknown>
    if (typeof item.component_type !== 'string' || item.component_type.trim() === '') {
      throw new Error(`第 ${index + 1} 个组件缺少 component_type`)
    }
    if (typeof item.sort_no !== 'number' || !Number.isInteger(item.sort_no)) {
      throw new Error(`第 ${index + 1} 个组件 sort_no 必须为整数`)
    }
    const config =
      item.config && typeof item.config === 'object' && !Array.isArray(item.config)
        ? (item.config as Record<string, unknown>)
        : {}
    const refIds = Array.isArray(item.ref_ids)
      ? item.ref_ids.filter((value): value is number => typeof value === 'number')
      : []
    return {
      component_type: item.component_type,
      sort_no: item.sort_no,
      title: typeof item.title === 'string' ? item.title : '',
      config,
      ref_ids: refIds,
    }
  })
}

export interface DecoratorErrorView {
  message: string
  forbidden: boolean
  conflict: boolean
  fields: string[]
}

/** 统一把后端错误翻译成页面提示（403 无权限 / 409 顶层状态与动作 / 422 details 定位）。 */
export function describeApiError(caught: unknown): DecoratorErrorView {
  if (caught instanceof ApiError) {
    if (caught.status === 403) {
      return { message: '无权限：需要“营销装修”授权（marketing.decorate）', forbidden: true, conflict: false, fields: [] }
    }
    if (caught.status === 409) {
      const current = caught.currentStatus ?? '未知'
      const actions = caught.allowedActions.length > 0 ? caught.allowedActions.join(' / ') : '无'
      return {
        message: `状态冲突：当前状态 ${current}，可执行动作：${actions}`,
        forbidden: false,
        conflict: true,
        fields: [],
      }
    }
    if (caught.status === 422) {
      const fields = caught.details.map((detail) => detail.field).filter(Boolean)
      const detailText = caught.details
        .map((detail) => (detail.field ? `${detail.field}：${detail.reason}` : detail.reason))
        .filter(Boolean)
        .join('；')
      const suffix = detailText
        ? `（${detailText}）`
        : fields.length > 0
          ? `（${fields.join('、')}）`
          : ''
      return {
        message: `${caught.message || '参数校验失败'}${suffix}`,
        forbidden: false,
        conflict: false,
        fields,
      }
    }
    return { message: caught.message || `请求失败（${caught.status}）`, forbidden: false, conflict: false, fields: [] }
  }
  if (caught instanceof Error) {
    return { message: caught.message, forbidden: false, conflict: false, fields: [] }
  }
  return { message: '请求失败', forbidden: false, conflict: false, fields: [] }
}

/** 上线/停用按钮应切换到的目标状态。 */
export function nextSlotStatus(status: string): 'enabled' | 'disabled' {
  return status === 'enabled' ? 'disabled' : 'enabled'
}


/** 回滚成功提示：显式列出被归档的遗留草稿版本（M5-01 遗留收口）。 */
export function rollbackSuccessMessage(saved: PageRollbackResult, versionNo: number): string {
  const ids = new Set(saved.superseded_draft_version_ids ?? [])
  const archived = saved.versions
    .filter((version) => ids.has(version.version_id))
    .sort((a, b) => a.version_no - b.version_no)
    .map((version) => `v${version.version_no}`)
  if (archived.length === 0) return `已回滚到 v${versionNo} 并生成新版本`
  return `已回滚到 v${versionNo} 并生成新版本（已归档草稿版本：${archived.join('、')}）`
}

/** 素材大小展示（字节 → KB/MB，1 位小数）。 */
export function materialSizeText(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${bytes} B`
}


/** 追加一个图片组件到页面组件 JSON（素材库选择器使用，避免手抄 file_id）。 */
export function appendImageComponent(
  componentsJson: string,
  material: { file_id: number; name: string },
): string {
  const list = parseComponentsJson(componentsJson)
  const maxSort = list.reduce(
    (max, item) => (typeof item.sort_no === 'number' && item.sort_no > max ? item.sort_no : max),
    0,
  )
  list.push({
    component_type: 'image',
    sort_no: maxSort + 1,
    title: material.name,
    config: { file_id: material.file_id },
    ref_ids: [material.file_id],
  })
  return JSON.stringify(list, null, 2)
}
