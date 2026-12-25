/**
 * 业务员档案页纯逻辑：表单校验、展示口径、old → new 变更清单。
 *
 * 停用口径（`0024_salespeople_profile.sql`）：停用后不得再被指派新客户，
 * 既有客户归属与历史单据保持不变。
 */

import type { SalesmanStatus, Salesperson } from '@/api/salesmen'
import type { ChangeItem } from '@/utils/changes'

export const SALESMAN_STATUS_LABELS: Record<SalesmanStatus, string> = {
  active: '启用中',
  disabled: '已停用',
}

export function salesmanStatusLabel(status: string): string {
  return SALESMAN_STATUS_LABELS[status as SalesmanStatus] ?? status
}

export function salesmanStatusTagType(status: string): 'success' | 'info' {
  return status === 'active' ? 'success' : 'info'
}

/** 停用业务员（或绑定身份停用）不可再被指派新客户。 */
export function canAssignSalesman(row: Pick<Salesperson, 'status' | 'identity_status'>): boolean {
  return row.status === 'active' && row.identity_status === 'active'
}

export function assignDisabledReason(
  row: Pick<Salesperson, 'status' | 'identity_status'>,
): string {
  if (row.status === 'disabled') return '业务员已停用，不可指派新客户（既有客户归属保留）'
  if (row.identity_status === 'disabled') return '绑定身份已停用，不可指派新客户'
  return ''
}

export interface SalesmanForm {
  name: string
  phone: string
  regionText: string
  remark: string
}

export type SalesmanFormErrors = Partial<Record<'name' | 'phone' | 'region_text' | 'remark', string>>

export function validateSalesmanForm(form: SalesmanForm): SalesmanFormErrors {
  const errors: SalesmanFormErrors = {}
  const name = form.name.trim()
  const phone = form.phone.trim()
  const region = form.regionText.trim()
  const remark = form.remark.trim()
  if (!name) errors.name = '姓名不能为空'
  else if (name.length > 50) errors.name = '姓名最多 50 字'
  if (!phone) errors.phone = '手机号不能为空'
  else if (phone.length > 20) errors.phone = '手机号最多 20 位'
  if (region.length > 100) errors.region_text = '负责区域最多 100 字'
  if (remark.length > 500) errors.remark = '备注最多 500 字'
  return errors
}

export function salesmanPayload(form: SalesmanForm): {
  name: string
  phone: string
  region_text: string
  remark: string
} {
  return {
    name: form.name.trim(),
    phone: form.phone.trim(),
    region_text: form.regionText.trim(),
    remark: form.remark.trim(),
  }
}

export function salesmanFormFrom(row: Salesperson): SalesmanForm {
  return {
    name: row.name,
    phone: row.phone,
    regionText: row.region_text,
    remark: row.remark,
  }
}

export function salesmanChanges(before: Salesperson | null, form: SalesmanForm): ChangeItem[] {
  const next = salesmanPayload(form)
  if (!before) {
    return [
      { label: '姓名', oldValue: '—', newValue: next.name },
      { label: '手机号', oldValue: '—', newValue: next.phone },
      { label: '负责区域', oldValue: '—', newValue: next.region_text || '—' },
      { label: '备注', oldValue: '—', newValue: next.remark || '—' },
    ]
  }
  const changes: ChangeItem[] = []
  const push = (label: string, oldValue: string, newValue: string): void => {
    if (oldValue !== newValue) changes.push({ label, oldValue, newValue })
  }
  push('姓名', before.name, next.name)
  push('手机号', before.phone, next.phone)
  push('负责区域', before.region_text || '—', next.region_text || '—')
  push('备注', before.remark || '—', next.remark || '—')
  return changes
}

export function salesmanStatusChanges(
  row: Salesperson,
  next: SalesmanStatus,
): ChangeItem[] {
  return [
    {
      label: `状态（${row.name}）`,
      oldValue: salesmanStatusLabel(row.status),
      newValue: salesmanStatusLabel(next),
    },
  ]
}
