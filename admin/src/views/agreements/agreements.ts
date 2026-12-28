/**
 * 协议管理页纯逻辑：状态展示、版本号推导与 old → new 变更清单。
 *
 * 协议版本不可变（仅 status/published_at 可写）：草稿 → 发布（旧 published 自动 archived）；
 * published → 下线（archived，保留发布时间与正文）。
 */

import type { AgreementStatus, AgreementVersionSummary } from '@/api/agreements'
import type { ChangeItem } from '@/utils/changes'
import { truncateText } from '@/utils/changes'

export const AGREEMENT_STATUS_LABELS: Record<AgreementStatus, string> = {
  draft: '草稿',
  published: '已发布',
  archived: '已下线',
}

export function agreementStatusLabel(status: string): string {
  return AGREEMENT_STATUS_LABELS[status as AgreementStatus] ?? status
}

export function agreementStatusTagType(status: string): 'success' | 'warning' | 'info' {
  if (status === 'published') return 'success'
  if (status === 'draft') return 'warning'
  return 'info'
}

/** 新草稿版本号 = 当前最高版本号 + 1（最终以后端自动取号为准）。 */
export function nextVersionNo(versions: AgreementVersionSummary[]): number {
  return versions.reduce((max, item) => Math.max(max, item.version_no), 0) + 1
}

export interface DraftValidation {
  errors: Record<string, string>
}

export function validateAgreementDraft(title: string, contentHtml: string): DraftValidation {
  const errors: Record<string, string> = {}
  const trimmedTitle = title.trim()
  if (!trimmedTitle) errors.title = '协议标题不能为空'
  else if (trimmedTitle.length > 100) errors.title = '协议标题最多 100 字'
  if (!contentHtml.trim()) errors.content_html = '协议正文不能为空'
  else if (contentHtml.length > 50000) {
    errors.content_html = '正文最多 50000 字符（清洗后可能膨胀，最终以服务端校验为准）'
  }
  return { errors }
}

export function createDraftChanges(
  agreementName: string,
  versions: AgreementVersionSummary[],
  title: string,
  contentHtml: string,
): ChangeItem[] {
  const versionNo = nextVersionNo(versions)
  return [
    {
      label: `${agreementName}版本`,
      oldValue: versions.length > 0 ? `最高 v${versionNo - 1}` : '暂无版本',
      newValue: `v${versionNo} 草稿 · ${title.trim()}`,
    },
    {
      label: '正文摘要',
      oldValue: '—',
      newValue: `${truncateText(contentHtml, 60) || '（空）'}（${contentHtml.length} 字符）`,
    },
  ]
}

export function publishChanges(
  agreementName: string,
  version: AgreementVersionSummary,
): ChangeItem[] {
  return [
    {
      label: `${agreementName} v${version.version_no}`,
      oldValue: agreementStatusLabel(version.status),
      newValue: agreementStatusLabel('published'),
    },
  ]
}

export function offlineChanges(
  agreementName: string,
  version: AgreementVersionSummary,
): ChangeItem[] {
  return [
    {
      label: `${agreementName} v${version.version_no}`,
      oldValue: agreementStatusLabel(version.status),
      newValue: agreementStatusLabel('archived'),
    },
  ]
}
