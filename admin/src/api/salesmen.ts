/**
 * 业务员档案接口（B3/S3 `0024_salespeople_profile.sql`，B4 前端接线）。
 *
 * 复用员工身份体系（`identities.kind='salesperson'`），不建独立账号体系。
 * 读写统一授权项 `salesman.manage`。
 */

import { request } from './http'
import type { MetaPaged } from './types'

export type SalesmanStatus = 'active' | 'disabled'

export interface Salesperson {
  salesperson_id: number
  identity_id: number
  name: string
  phone: string
  region_text: string
  remark: string
  status: SalesmanStatus
  identity_status: SalesmanStatus
  created_at: string
  updated_at: string
}

export interface SalesmanQuery {
  status?: SalesmanStatus
  page?: number
  page_size?: number
}

export interface SalesmanProfilePayload {
  name: string
  phone: string
  region_text?: string
  remark?: string
}

export interface CreateSalesmanPayload extends SalesmanProfilePayload {
  identity_id?: number | null
}

/** 业务员档案列表（分页 + 数据范围收窄）。 */
export function fetchSalesmen(query: SalesmanQuery = {}): Promise<MetaPaged<Salesperson>> {
  return request<MetaPaged<Salesperson>>('GET', '/admin/salesmen', {
    query: { ...query },
  })
}

/** 业务员档案详情。 */
export function fetchSalesman(salesmanId: number): Promise<Salesperson> {
  return request<Salesperson>('GET', `/admin/salesmen/${salesmanId}`)
}

/** 新建业务员档案（identity_id 留空时按手机号确保 salesperson 身份）。 */
export function createSalesman(
  body: CreateSalesmanPayload,
  idempotencyKey: string,
): Promise<Salesperson> {
  return request<Salesperson>('POST', '/admin/salesmen', { body, idempotencyKey })
}

/** 修改业务员档案资料（姓名/手机号/区域/备注）。 */
export function updateSalesman(
  salesmanId: number,
  body: SalesmanProfilePayload,
  idempotencyKey: string,
): Promise<Salesperson> {
  return request<Salesperson>('PUT', `/admin/salesmen/${salesmanId}`, {
    body,
    idempotencyKey,
  })
}

/** 启用/停用业务员档案（停用同步身份状态并 bump auth_version；既有归属保留）。 */
export function setSalesmanStatus(
  salesmanId: number,
  status: SalesmanStatus,
  idempotencyKey: string,
): Promise<Salesperson> {
  return request<Salesperson>('PUT', `/admin/salesmen/${salesmanId}/status`, {
    body: { status },
    idempotencyKey,
  })
}
