/**
 * 协议管理接口（B3/S10 `0026_agreements.sql`，B4 前端接线）。
 *
 * 授权项 `agreement.manage`（读写统一 + 仅 Staff 身份）；
 * 版本仅 `status`/`published_at` 可写，正文与标题不可改（要改只能新建版本）。
 */

import { request } from './http'

export type AgreementCode = 'register' | 'privacy'
export type AgreementStatus = 'draft' | 'published' | 'archived'

export interface AgreementVersionSummary {
  version_id: number
  code: AgreementCode
  version_no: number
  title: string
  status: AgreementStatus
  published_at: string | null
  created_at: string
}

export interface AgreementVersion extends AgreementVersionSummary {
  content_html: string
  created_by: number | null
}

export interface AgreementListItem {
  code: AgreementCode
  name: string
  created_at: string
  current: AgreementVersionSummary | null
}

export interface AgreementDetail {
  code: AgreementCode
  name: string
  created_at: string
  current: AgreementVersion | null
  versions: AgreementVersionSummary[]
}

export interface AgreementVersionList {
  code: AgreementCode
  name: string
  items: AgreementVersionSummary[]
}

/** 协议列表（含各协议当前生效版本摘要）。 */
export function fetchAgreements(): Promise<{ items: AgreementListItem[] }> {
  return request<{ items: AgreementListItem[] }>('GET', '/admin/agreements')
}

/** 协议详情（主档 + 当前生效版本含正文 + 版本摘要列表）。 */
export function fetchAgreementDetail(code: string): Promise<AgreementDetail> {
  return request<AgreementDetail>('GET', `/admin/agreements/${encodeURIComponent(code)}`)
}

/** 协议版本历史列表（按版本号倒序）。 */
export function fetchAgreementVersions(code: string): Promise<AgreementVersionList> {
  return request<AgreementVersionList>(
    'GET',
    `/admin/agreements/${encodeURIComponent(code)}/versions`,
  )
}

/** 协议版本详情（含完整正文；回显经服务端只读清洗）。 */
export function fetchAgreementVersion(
  code: string,
  versionNo: number,
): Promise<AgreementVersion> {
  return request<AgreementVersion>(
    'GET',
    `/admin/agreements/${encodeURIComponent(code)}/versions/${versionNo}`,
  )
}

/** 新建协议草稿版本（版本号由后端自动递增，201）。 */
export function createAgreementVersion(
  code: string,
  body: { title: string; content_html: string },
  idempotencyKey: string,
): Promise<AgreementVersion> {
  return request<AgreementVersion>(
    'POST',
    `/admin/agreements/${encodeURIComponent(code)}/versions`,
    { body, idempotencyKey },
  )
}

/** 发布版本（仅 draft 可发布；同事务把旧 published 置 archived）。 */
export function publishAgreementVersion(
  code: string,
  versionNo: number,
  idempotencyKey: string,
): Promise<AgreementVersion> {
  return request<AgreementVersion>(
    'POST',
    `/admin/agreements/${encodeURIComponent(code)}/versions/${versionNo}/publish`,
    { idempotencyKey },
  )
}

/** 下线版本（published → archived；保留 published_at 与正文）。 */
export function offlineAgreementVersion(
  code: string,
  versionNo: number,
  idempotencyKey: string,
): Promise<AgreementVersion> {
  return request<AgreementVersion>(
    'POST',
    `/admin/agreements/${encodeURIComponent(code)}/versions/${versionNo}/offline`,
    { idempotencyKey },
  )
}
