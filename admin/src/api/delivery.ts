/**
 * 配送任务、转单与基础档案接口（M3-13）：任务列表/详情、派单/发布/转单、
 * 配送员档案、回收商品档案。
 */

import { request } from './http'
import type {
  AdminTaskQuery,
  BatchActionResult,
  Courier,
  DeliveryTask,
  DeliveryTaskDetail,
  MetaPaged,
  RecoveryProduct,
  TransferRequest,
} from './types'

/** 后台配送任务列表（`GET /admin/delivery-tasks`）。 */
export function fetchDeliveryTasks(query: AdminTaskQuery): Promise<MetaPaged<DeliveryTask>> {
  return request<MetaPaged<DeliveryTask>>('GET', '/admin/delivery-tasks', {
    query: { ...query },
  })
}

/** 后台配送任务详情（概要 + 交接历史 + 签收 + 三轴角标）。 */
export function fetchDeliveryTaskDetail(taskNo: string): Promise<DeliveryTaskDetail> {
  return request<DeliveryTaskDetail>('GET', `/admin/delivery-tasks/${encodeURIComponent(taskNo)}`)
}

/** 发布抢单（待分配 → 待抢单）。 */
export function publishTask(taskNo: string, idempotencyKey: string): Promise<DeliveryTask> {
  return request<DeliveryTask>('POST', `/delivery-tasks/${encodeURIComponent(taskNo)}/publish`, {
    idempotencyKey,
  })
}

/** 撤销发布（待抢单 → 待分配，必填原因）。 */
export function unpublishTask(
  taskNo: string,
  reason: string,
  idempotencyKey: string,
): Promise<DeliveryTask> {
  return request<DeliveryTask>('POST', `/delivery-tasks/${encodeURIComponent(taskNo)}/unpublish`, {
    body: { reason },
    idempotencyKey,
  })
}

/** 后台派单（校验配送员在用且身份启用）。 */
export function assignTask(
  taskNo: string,
  courierId: number,
  idempotencyKey: string,
): Promise<DeliveryTask> {
  return request<DeliveryTask>('POST', `/delivery-tasks/${encodeURIComponent(taskNo)}/assign`, {
    body: { courier_id: courierId },
    idempotencyKey,
  })
}

/**
 * 批量派单（`POST /admin/delivery-tasks/batch-assign`，S15）。
 * 单次上限 200 条（超限后端 422，前端先拦截）；逐条独立事务，单条失败进 `failed[]`
 * 不整批回滚；命中 5xx/锁超时由 `request` 抛 ApiError（整批中止，不是业务失败）。
 */
export function batchAssignTasks(
  taskNos: string[],
  courierId: number,
  idempotencyKey: string,
): Promise<BatchActionResult> {
  return request<BatchActionResult>('POST', '/admin/delivery-tasks/batch-assign', {
    body: { task_nos: taskNos, courier_id: courierId },
    idempotencyKey,
  })
}

/** 发起转单 / 后台强制转单（force=true 时直接生效）。 */
export function createTransferRequest(
  taskNo: string,
  toCourierId: number,
  reason: string,
  force: boolean,
  idempotencyKey: string,
): Promise<TransferRequest> {
  return request<TransferRequest>(
    'POST',
    `/delivery-tasks/${encodeURIComponent(taskNo)}/transfer-requests`,
    {
      body: { to_courier_id: toCourierId, reason, force },
      idempotencyKey,
    },
  )
}

/** 登记异常 / 拒收（action=retry 异常重派 / return 整单拒收退回）。 */
export function rejectTask(
  taskNo: string,
  reason: string,
  action: 'retry' | 'return',
  idempotencyKey: string,
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/delivery-tasks/${encodeURIComponent(taskNo)}/reject`,
    {
      body: { reason, action },
      idempotencyKey,
    },
  )
}

/** 配送员档案列表（返回数组）。 */
export function fetchCouriers(status?: string): Promise<Courier[]> {
  return request<Courier[]>('GET', '/admin/couriers', { query: { status } })
}

/** 新建配送员档案（identity_id 为空时按手机号确保 courier 身份）。 */
export function createCourier(body: {
  name: string
  phone: string
  identity_id?: number | null
}): Promise<Courier> {
  return request<Courier>('POST', '/admin/couriers', { body })
}

/** 启停配送员（停用前有在途任务返回 409）。 */
export function setCourierStatus(courierId: number, status: 'active' | 'disabled'): Promise<Courier> {
  return request<Courier>('PUT', `/admin/couriers/${courierId}/status`, { body: { status } })
}

/** 回收商品档案列表（返回数组）。 */
export function fetchRecoveryProducts(status?: string): Promise<RecoveryProduct[]> {
  return request<RecoveryProduct[]>('GET', '/admin/recovery-products', { query: { status } })
}

/** 新建回收商品（名称唯一、单价 > 0）。 */
export function createRecoveryProduct(body: {
  name: string
  unit_name: string
  unit_price_cent: number
}): Promise<RecoveryProduct> {
  return request<RecoveryProduct>('POST', '/admin/recovery-products', { body })
}

/** 启停回收商品（停用不影响历史签收快照）。 */
export function setRecoveryProductStatus(
  productId: number,
  status: 'on' | 'off',
): Promise<RecoveryProduct> {
  return request<RecoveryProduct>('PUT', `/admin/recovery-products/${productId}/status`, {
    body: { status },
  })
}
