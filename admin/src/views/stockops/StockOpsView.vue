<script setup lang="ts">
/**
 * 库存作业页：盘点单 / 缺货工单 / 调拨单 / 报损与其他出库 / 在途 / 损耗指标。
 *
 * 行内动作一律读后端 `allowed_actions`（盘点 / 工单 / 调拨 / 出库响应都带）+ `stock.operate`；
 * 成本字段按 `can_view_cost` 且 `cost.view` 双条件渲染，金额与数量不做前端运算。
 */
import { onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  actionShortageTicket,
  closeTransferVariance,
  confirmStockCount,
  confirmStockOutbound,
  confirmTransferOut,
  createStockCount,
  createStockOutbound,
  createTransfer,
  fetchInTransit,
  fetchLossSummary,
  fetchShortageTickets,
  fetchStockCountDetail,
  fetchStockCounts,
  fetchStockOutboundDetail,
  fetchStockOutbounds,
  fetchTransferDetail,
  fetchTransfers,
  receiveTransfer,
  recordStockCount,
  startStockCount,
} from '@/api/m4'
import type {
  CloseVarianceBody,
  CreateStockCountBody,
  CreateStockOutboundBody,
  CreateTransferBody,
  RecordCountItemInput,
  ShortageTicketActionBody,
} from '@/api/m4'
import TableSkeleton from '@/components/TableSkeleton.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import { hasPermission, useSession } from '@/stores/session'
import { rowActions, rowDecimalText, rowNumber, rowStatus, rowText } from '@/views/m4/common'
import {
  countScopeLabel,
  countStatusLabel,
  describeStockOpsError,
  dispositionLabel,
  inTransitText,
  outboundKindLabel,
  outboundStatusLabel,
  stockActionEnabled,
  stockOpsEmptyText,
  ticketStatusLabel,
  transferStatusLabel,
  varianceKindLabel,
} from './stockOps'

type Tab = 'counts' | 'tickets' | 'transfers' | 'outbounds' | 'in-transit' | 'loss'
type Row = Record<string, unknown>

interface SkuLine {
  key: number
  skuId: string
  qty: string
}

interface CountLine {
  key: number
  skuId: number
  bookQty: number
  reservedQty: number
  countedQty: string
  reason: string
  unitCost: string
  disposition: string
  dispositionWarehouseId: string
}

const PAGE_SIZE = 20

/** 卡内块头标题：与侧栏单行页签同名，避免另造文案；首屏「库存作业」与页头/页签重名，按表名收敛为「库存盘点」 */
const TAB_TITLES: Record<Tab, string> = {
  counts: '库存盘点',
  tickets: '缺货工单',
  transfers: '调拨单',
  outbounds: '报损/其他出库',
  'in-transit': '在途',
  loss: '损耗指标',
}

/** 块头右侧说明：条数只由分页器承担，块头不再重复计数（B 片 P1 口径） */
const BLOCK_HINT = '数据范围由后端注入，条数见分页器'

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 100, bar: 55 },
  { span: 110, bar: 56 },
  { span: 120, bar: 58 },
  { span: 180, bar: 68 },
  { span: 110, bar: 55 },
  { span: 120, bar: 55 },
  { span: 100, bar: 52 },
  { span: 200, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 200, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]
const { state } = useSession()
const STOCK_TAB_KEYS: readonly Tab[] = [
  'counts',
  'tickets',
  'transfers',
  'outbounds',
  'in-transit',
  'loss',
]
const activeTab = useQueryTab<Tab>(STOCK_TAB_KEYS, 'counts')
const filters = reactive({ status: '', warehouseId: '' })

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const canOperate = () => hasPermission('stock.operate')
const costVisible = () => state.me?.can_view_cost === true && hasPermission('cost.view')

let lineKey = 1
function newSkuLine(skuId = '', qty = ''): SkuLine {
  lineKey += 1
  return { key: lineKey, skuId, qty }
}

// ---------------------------------------------------------------- 详情

const detailVisible = ref(false)
const detailLoading = ref(false)
const detailTab = ref<Tab>('counts')
const detail = ref<Row | null>(null)
const detailItems = ref<Row[]>([])
const detailVariances = ref<Row[]>([])

// ---------------------------------------------------------------- 表单

const countVisible = ref(false)
const countForm = reactive({ warehouseId: '', scope: 'all', categoryId: '', skuIds: '', remark: '' })

const recordVisible = ref(false)
const recordCountNo = ref('')
const recordLines = ref<CountLine[]>([])

const transferVisible = ref(false)
const transferForm = reactive({
  fromWarehouseId: '',
  toWarehouseId: '',
  businessDate: '',
  remark: '',
})
const transferLines = ref<SkuLine[]>([])

const receiveVisible = ref(false)
const receiveTransferNo = ref('')
const receiveLines = ref<SkuLine[]>([])

const varianceVisible = ref(false)
const varianceForm = reactive({ transferNo: '', kind: 'loss', reason: '' })
const varianceLines = ref<SkuLine[]>([])

const outboundVisible = ref(false)
const outboundForm = reactive({ warehouseId: '', kind: 'loss', reason: '' })
const outboundLines = ref<SkuLine[]>([])

const ticketVisible = ref(false)
const ticketForm = reactive({ ticketId: 0, resolution: 'reduce', toWarehouseId: '', result: '' })

// ---------------------------------------------------------------- 取值与校验

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function requireInt(raw: string, label: string): number {
  const value = positiveInt(raw.trim())
  if (value === undefined) throw new Error(`${label}必须为正整数`)
  return value
}

function parseIdList(raw: string, label: string): number[] {
  const parts = raw
    .split(/[\s,，]+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0)
  return parts.map((part) => requireInt(part, label))
}

function skuLines(lines: SkuLine[], label: string): { sku_id: number; qty: number }[] {
  if (lines.length === 0) throw new Error(`${label}至少需要一行`)
  return lines.map((line) => ({
    sku_id: requireInt(line.skuId, '规格 id'),
    qty: requireInt(line.qty, `${label}数量`),
  }))
}

function errorOf(caught: unknown): string {
  return caught instanceof Error ? caught.message : '表单填写有误'
}

// ---------------------------------------------------------------- 列表

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  const paged = { page: page.value, page_size: PAGE_SIZE }
  try {
    let data: { items: Row[]; page: { total: number } }
    switch (activeTab.value) {
      case 'counts':
        data = (await fetchStockCounts({
          status: filters.status || undefined,
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'tickets':
        data = (await fetchShortageTickets({
          status: filters.status || undefined,
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'transfers':
        data = (await fetchTransfers({
          status: filters.status || undefined,
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'outbounds':
        data = (await fetchStockOutbounds({
          status: filters.status || undefined,
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'in-transit':
        data = (await fetchInTransit({
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      default:
        data = (await fetchLossSummary({
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
    }
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describeStockOpsError(caught)
    items.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
    } else if (caught instanceof ApiError) {
      errorText.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      errorText.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  await load()
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.warehouseId = ''
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

watch(activeTab, () => {
  items.value = []
  total.value = 0
  void search()
})

// ---------------------------------------------------------------- 动作

async function run(action: () => Promise<unknown>, successText: string): Promise<void> {
  try {
    await action()
    ElMessage.success(successText)
    await load()
  } catch (caught) {
    const failure = describeStockOpsError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
  }
}

async function submitDialog(
  action: () => Promise<unknown>,
  successText: string,
  close: () => void,
): Promise<void> {
  try {
    await action()
    ElMessage.success(successText)
    close()
    await load()
  } catch (caught) {
    const failure = describeStockOpsError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      close()
      await load()
    }
  }
}

async function openDetail(row: Row): Promise<void> {
  detailTab.value = activeTab.value
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  detailItems.value = []
  detailVariances.value = []
  try {
    let record: Row
    if (activeTab.value === 'counts') {
      record = (await fetchStockCountDetail(rowText(row, 'count_no'))) as unknown as Row
      detailItems.value = (record.items as Row[] | undefined) ?? []
    } else if (activeTab.value === 'transfers') {
      record = (await fetchTransferDetail(rowText(row, 'transfer_no'))) as unknown as Row
      detailItems.value = (record.items as Row[] | undefined) ?? []
      detailVariances.value = (record.variances as Row[] | undefined) ?? []
    } else if (activeTab.value === 'outbounds') {
      record = (await fetchStockOutboundDetail(rowText(row, 'outbound_no'))) as unknown as Row
      detailItems.value = (record.items as Row[] | undefined) ?? []
    } else {
      // 缺货工单没有详情端点：列表行即全量字段。
      record = row
    }
    detail.value = record
  } catch (caught) {
    ElMessage.warning(describeStockOpsError(caught).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

// ---- 盘点

function openCount(): void {
  countForm.warehouseId = filters.warehouseId
  countForm.scope = 'all'
  countForm.categoryId = ''
  countForm.skuIds = ''
  countForm.remark = ''
  countVisible.value = true
}

async function submitCount(): Promise<void> {
  let body: CreateStockCountBody
  try {
    const scope =
      countForm.scope === 'category' || countForm.scope === 'sku' ? countForm.scope : 'all'
    body = {
      warehouse_id: requireInt(countForm.warehouseId, '仓库 id'),
      scope,
      category_id:
        scope === 'category' ? requireInt(countForm.categoryId, '分类 id') : null,
      sku_ids: scope === 'sku' ? parseIdList(countForm.skuIds, '规格 id') : [],
      remark: countForm.remark,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createStockCount(body, newIdempotencyKey('count-create')),
    '盘点单已创建',
    () => {
      countVisible.value = false
    },
  )
}

async function openRecord(row: Row): Promise<void> {
  recordCountNo.value = rowText(row, 'count_no')
  recordLines.value = []
  recordVisible.value = true
  try {
    const count = await fetchStockCountDetail(recordCountNo.value)
    lineKey = 1
    recordLines.value = count.items.map((item) => {
      lineKey += 1
      return {
        key: lineKey,
        skuId: item.sku_id,
        bookQty: item.book_qty,
        reservedQty: item.reserved_qty_snapshot,
        countedQty: item.counted_qty === null ? '' : String(item.counted_qty),
        reason: item.reason ?? '',
        unitCost: item.unit_cost ?? '',
        disposition: item.disposition ?? '',
        dispositionWarehouseId:
          item.disposition_warehouse_id === null ? '' : String(item.disposition_warehouse_id),
      }
    })
  } catch (caught) {
    ElMessage.warning(describeStockOpsError(caught).message)
    recordVisible.value = false
  }
}

async function submitRecord(): Promise<void> {
  let payload: RecordCountItemInput[]
  try {
    const lines = recordLines.value.filter((line) => line.countedQty.trim() !== '')
    if (lines.length === 0) throw new Error('至少需要录入一行实盘')
    payload = lines.map((line) => {
      const disposition = line.disposition.trim()
      const unitCost = line.unitCost.trim()
      const warehouse = line.dispositionWarehouseId.trim()
      return {
        sku_id: line.skuId,
        counted_qty: requireInt(line.countedQty, '实存数量'),
        reason: line.reason,
        unit_cost: unitCost === '' ? null : unitCost,
        disposition:
          disposition === 'none' || disposition === 'transfer' || disposition === 'shortage_ticket'
            ? disposition
            : null,
        disposition_warehouse_id:
          disposition === 'transfer' ? requireInt(warehouse, '换仓目标仓 id') : null,
      }
    })
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const countNo = recordCountNo.value
  await submitDialog(
    () => recordStockCount(countNo, payload, newIdempotencyKey('count-record')),
    '实盘已录入',
    () => {
      recordVisible.value = false
    },
  )
}

// ---- 缺货工单

function contactTicket(row: Row): void {
  void run(
    () =>
      actionShortageTicket(
        Number(row.id),
        { action: 'contact', result: '' },
        newIdempotencyKey('ticket-contact'),
      ),
    '已标记为联系中',
  )
}

function closeTicket(row: Row): void {
  void run(
    () =>
      actionShortageTicket(
        Number(row.id),
        { action: 'close', result: '' },
        newIdempotencyKey('ticket-close'),
      ),
    '工单已归档',
  )
}

function openTicketResolve(row: Row): void {
  ticketForm.ticketId = Number(row.id)
  ticketForm.resolution = 'reduce'
  ticketForm.toWarehouseId = ''
  ticketForm.result = ''
  ticketVisible.value = true
}

async function submitTicketResolve(): Promise<void> {
  let body: ShortageTicketActionBody
  try {
    const resolution =
      ticketForm.resolution === 'cancel' || ticketForm.resolution === 'transfer'
        ? ticketForm.resolution
        : 'reduce'
    body = {
      action: 'resolve',
      resolution,
      to_warehouse_id:
        resolution === 'transfer' ? requireInt(ticketForm.toWarehouseId, '补货目标仓 id') : null,
      result: ticketForm.result,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const ticketId = ticketForm.ticketId
  await submitDialog(
    () => actionShortageTicket(ticketId, body, newIdempotencyKey('ticket-resolve')),
    '工单已处置',
    () => {
      ticketVisible.value = false
    },
  )
}

// ---- 调拨

function openTransfer(): void {
  transferForm.fromWarehouseId = filters.warehouseId
  transferForm.toWarehouseId = ''
  transferForm.businessDate = ''
  transferForm.remark = ''
  transferLines.value = [newSkuLine()]
  transferVisible.value = true
}

async function submitTransfer(): Promise<void> {
  let body: CreateTransferBody
  try {
    body = {
      from_warehouse_id: requireInt(transferForm.fromWarehouseId, '调出仓 id'),
      to_warehouse_id: requireInt(transferForm.toWarehouseId, '调入仓 id'),
      business_date: transferForm.businessDate.trim() || undefined,
      remark: transferForm.remark,
      items: skuLines(transferLines.value, '调拨'),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createTransfer(body, newIdempotencyKey('transfer-create')),
    '调拨单已创建',
    () => {
      transferVisible.value = false
    },
  )
}

async function openReceive(row: Row): Promise<void> {
  receiveTransferNo.value = rowText(row, 'transfer_no')
  receiveLines.value = []
  receiveVisible.value = true
  try {
    const transfer = await fetchTransferDetail(receiveTransferNo.value)
    const open = transfer.items.filter((item) => item.in_transit_base > 0 && item.qty_received === 0)
    if (open.length > 0) {
      receiveLines.value = open.map((item) => newSkuLine(String(item.sku_id), String(item.in_transit_base)))
    }
  } catch {
    // 详情取不到就退回手填；留空表示一次接收全部在途。
  }
}

function addReceiveLine(): void {
  receiveLines.value = [...receiveLines.value, newSkuLine()]
}

function removeReceiveLine(index: number): void {
  receiveLines.value = receiveLines.value.filter((_, position) => position !== index)
}

async function submitReceive(): Promise<void> {
  let lines: { sku_id: number; qty: number }[]
  try {
    lines =
      receiveLines.value.length === 0
        ? []
        : receiveLines.value.map((line) => ({
            sku_id: requireInt(line.skuId, '规格 id'),
            qty: requireInt(line.qty, '接收数量'),
          }))
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const transferNo = receiveTransferNo.value
  await submitDialog(
    () => receiveTransfer(transferNo, lines, newIdempotencyKey('transfer-receive')),
    '调拨已接收',
    () => {
      receiveVisible.value = false
    },
  )
}

async function openVariance(row: Row): Promise<void> {
  varianceForm.transferNo = rowText(row, 'transfer_no')
  varianceForm.kind = 'loss'
  varianceForm.reason = ''
  varianceLines.value = []
  varianceVisible.value = true
  try {
    const transfer = await fetchTransferDetail(varianceForm.transferNo)
    const open = transfer.items.filter((item) => item.in_transit_base > 0)
    if (open.length > 0) {
      varianceLines.value = open.map((item) => newSkuLine(String(item.sku_id), String(item.in_transit_base)))
    }
  } catch {
    // 退回手填。
  }
}

function addVarianceLine(): void {
  varianceLines.value = [...varianceLines.value, newSkuLine()]
}

function removeVarianceLine(index: number): void {
  varianceLines.value = varianceLines.value.filter((_, position) => position !== index)
}

async function submitVariance(): Promise<void> {
  let body: CloseVarianceBody
  try {
    body = {
      kind: varianceForm.kind === 'return' ? 'return' : 'loss',
      reason: varianceForm.reason,
      items: skuLines(varianceLines.value, '核销'),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const transferNo = varianceForm.transferNo
  await submitDialog(
    () => closeTransferVariance(transferNo, body, newIdempotencyKey('transfer-variance')),
    '差异已核销',
    () => {
      varianceVisible.value = false
    },
  )
}

// ---- 报损 / 其他出库

function openOutbound(): void {
  outboundForm.warehouseId = filters.warehouseId
  outboundForm.kind = 'loss'
  outboundForm.reason = ''
  outboundLines.value = [newSkuLine()]
  outboundVisible.value = true
}

function addOutboundLine(): void {
  outboundLines.value = [...outboundLines.value, newSkuLine()]
}

function removeOutboundLine(index: number): void {
  outboundLines.value = outboundLines.value.filter((_, position) => position !== index)
}

async function submitOutbound(): Promise<void> {
  let body: CreateStockOutboundBody
  try {
    body = {
      warehouse_id: requireInt(outboundForm.warehouseId, '仓库 id'),
      kind: outboundForm.kind === 'other' ? 'other' : 'loss',
      reason: outboundForm.reason,
      items: skuLines(outboundLines.value, '出库'),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createStockOutbound(body, newIdempotencyKey('outbound-create')),
    '出库单已创建',
    () => {
      outboundVisible.value = false
    },
  )
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader
      title="库存作业"
      description="盘点单、缺货工单、调拨单、报损与其他出库、在途与损耗指标"
    />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">{{ TAB_TITLES[activeTab] }}</span>
        <span class="blockhead__hint">{{ BLOCK_HINT }}</span>
      </div>

      <el-form :model="filters" inline class="card-toolbar">
        <el-form-item label="仓库 id">
          <el-input v-model="filters.warehouseId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item v-if="activeTab !== 'in-transit' && activeTab !== 'loss'" label="状态">
          <el-input v-model="filters.status" clearable placeholder="如 draft" style="width: 150px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
          <el-button
            v-if="activeTab === 'counts' && canOperate()"
            type="success"
            data-test="open-count"
            @click="openCount"
          >
            新建盘点单
          </el-button>
          <el-button
            v-if="activeTab === 'transfers' && canOperate()"
            type="success"
            data-test="open-transfer"
            @click="openTransfer"
          >
            新建调拨单
          </el-button>
          <el-button
            v-if="activeTab === 'outbounds' && canOperate()"
            type="success"
            data-test="open-outbound"
            @click="openOutbound"
          >
            新建报损/其他出库
          </el-button>
        </el-form-item>
      </el-form>

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />
      <div v-else-if="forbiddenText" class="card-pad">
        <el-alert type="error" :closable="false" show-icon :title="forbiddenText" />
      </div>
      <div v-else-if="errorText" class="card-pad">
        <el-alert type="error" :closable="false" show-icon :title="errorText" />
      </div>
      <div v-else-if="items.length === 0" class="card-pad">
        <el-empty>
          <template #description>
            <p>{{ stockOpsEmptyText(activeTab) }}</p>
            <p class="el-empty__desc">试试调整筛选条件或清空筛选后查看全部单据</p>
          </template>
          <el-button type="primary" @click="resetFilters">清空筛选</el-button>
        </el-empty>
      </div>

      <template v-else>
        <el-table v-if="activeTab === 'counts'" :data="items" v-loading="loading" data-test="counts-table">
          <el-table-column label="盘点单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'count_no') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="范围" min-width="110">
            <template #default="{ row }">{{ countScopeLabel(rowText(row, 'scope')) }}</template>
          </el-table-column>
          <el-table-column label="状态" min-width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ countStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="快照时间" min-width="180">
            <template #default="{ row }">{{ rowText(row, 'snapshot_at') }}</template>
          </el-table-column>
          <el-table-column label="操作" width="320" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'start_count', canOperate())"
                link
                type="primary"
                size="small"
                data-test="start-count"
                @click="
                  run(
                    () => startStockCount(rowText(row, 'count_no'), newIdempotencyKey('count-start')),
                    '已开始盘点',
                  )
                "
              >
                开始盘点
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'restart_count', canOperate())"
                link
                type="warning"
                size="small"
                data-test="restart-count"
                @click="
                  run(
                    () => startStockCount(rowText(row, 'count_no'), newIdempotencyKey('count-restart')),
                    '已重新取快照',
                  )
                "
              >
                重取快照
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'record_count', canOperate())"
                link
                type="primary"
                size="small"
                data-test="record-count"
                @click="openRecord(row)"
              >
                录入实盘
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_count', canOperate())"
                link
                type="success"
                size="small"
                data-test="confirm-count"
                @click="
                  run(
                    () =>
                      confirmStockCount(rowText(row, 'count_no'), newIdempotencyKey('count-confirm')),
                    '盘点已确认',
                  )
                "
              >
                确认盘点
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'tickets'" :data="items" v-loading="loading" data-test="tickets-table">
          <el-table-column label="工单 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'id') }}</template>
          </el-table-column>
          <el-table-column label="订单 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'order_id') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="规格 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column label="缺口量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'shortage_qty') }}</span></template>
          </el-table-column>
          <el-table-column label="状态" min-width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ ticketStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="处理结果" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'result') }}</template>
          </el-table-column>
          <el-table-column label="操作" width="260" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'contact_ticket', canOperate())"
                link
                type="primary"
                size="small"
                data-test="contact-ticket"
                @click="contactTicket(row)"
              >
                标记联系中
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'resolve_ticket', canOperate())"
                link
                type="success"
                size="small"
                data-test="resolve-ticket"
                @click="openTicketResolve(row)"
              >
                处置
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'close_ticket', canOperate())"
                link
                type="danger"
                size="small"
                data-test="close-ticket"
                @click="closeTicket(row)"
              >
                归档
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'transfers'" :data="items" v-loading="loading" data-test="transfers-table">
          <el-table-column label="调拨单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'transfer_no') }}</template>
          </el-table-column>
          <el-table-column label="调出仓" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'from_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="调入仓" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'to_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="在途量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'in_transit_base') }}</span></template>
          </el-table-column>
          <el-table-column label="状态" min-width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ transferStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="300" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_transfer_out', canOperate())"
                link
                type="primary"
                size="small"
                data-test="confirm-transfer-out"
                @click="
                  run(
                    () =>
                      confirmTransferOut(
                        rowText(row, 'transfer_no'),
                        newIdempotencyKey('transfer-out'),
                      ),
                    '调出已确认',
                  )
                "
              >
                调出确认
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'receive_transfer', canOperate())"
                link
                type="success"
                size="small"
                data-test="receive-transfer"
                @click="openReceive(row)"
              >
                接收
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'close_variance', canOperate())"
                link
                type="warning"
                size="small"
                data-test="close-variance"
                @click="openVariance(row)"
              >
                核销差异
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'outbounds'" :data="items" v-loading="loading" data-test="outbounds-table">
          <el-table-column label="出库单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'outbound_no') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="类型" min-width="110">
            <template #default="{ row }">{{ outboundKindLabel(rowText(row, 'kind')) }}</template>
          </el-table-column>
          <el-table-column label="原因" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'reason') }}</template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="总成本" min-width="140" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'total_cost') }}</span></template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ outboundStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_stock_outbound', canOperate())"
                link
                type="primary"
                size="small"
                data-test="confirm-outbound"
                @click="
                  run(
                    () =>
                      confirmStockOutbound(
                        rowText(row, 'outbound_no'),
                        newIdempotencyKey('outbound-confirm'),
                      ),
                    '出库已确认',
                  )
                "
              >
                确认出库
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'in-transit'" :data="items" v-loading="loading" data-test="in-transit-table">
          <el-table-column label="调拨单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'transfer_no') }}</template>
          </el-table-column>
          <el-table-column label="调出仓" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'from_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="调入仓" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'to_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="规格 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column label="在途（天数）" min-width="180">
            <template #default="{ row }">{{ inTransitText(row) }}</template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" v-loading="loading" data-test="loss-table">
          <el-table-column label="仓库 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="月份" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'month') }}</template>
          </el-table-column>
          <el-table-column label="单据数" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'doc_count') }}</span></template>
          </el-table-column>
          <el-table-column label="损耗量（基础单位）" min-width="160" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'loss_qty_base') }}</span></template>
          </el-table-column>
          <el-table-column label="损耗金额" min-width="140" align="right">
            <template #default="{ row }"><span class="num">{{ rowDecimalText(row, 'loss_value') }}</span></template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next"
            @current-change="changePage"
          />
        </div>
      </template>
    </el-card>

    <!-- 详情抽屉 -->
    <el-drawer v-model="detailVisible" title="单据详情" size="760px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small">
          <template v-if="detailTab === 'counts'">
            <el-descriptions-item label="盘点单号">{{ rowText(detail, 'count_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ countStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="仓库 id">{{ rowNumber(detail, 'warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="范围">{{ countScopeLabel(rowText(detail, 'scope')) }}</el-descriptions-item>
            <el-descriptions-item label="快照时间">{{ rowText(detail, 'snapshot_at') }}</el-descriptions-item>
            <el-descriptions-item label="确认时间">{{ rowText(detail, 'confirmed_at') }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'remark') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'transfers'">
            <el-descriptions-item label="调拨单号">{{ rowText(detail, 'transfer_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ transferStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="调出仓">{{ rowNumber(detail, 'from_warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="调入仓">{{ rowNumber(detail, 'to_warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="在途量">{{ rowNumber(detail, 'in_transit_base') }}</el-descriptions-item>
            <el-descriptions-item label="业务日">{{ rowText(detail, 'business_date') }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'remark') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'outbounds'">
            <el-descriptions-item label="出库单号">{{ rowText(detail, 'outbound_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ outboundStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="仓库 id">{{ rowNumber(detail, 'warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="类型">{{ outboundKindLabel(rowText(detail, 'kind')) }}</el-descriptions-item>
            <el-descriptions-item v-if="costVisible()" label="总成本">
              {{ rowText(detail, 'total_cost') }}
            </el-descriptions-item>
            <el-descriptions-item label="原因" :span="2">{{ rowText(detail, 'reason') }}</el-descriptions-item>
          </template>
          <template v-else>
            <el-descriptions-item label="工单 id">{{ rowNumber(detail, 'id') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ ticketStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="订单 id">{{ rowNumber(detail, 'order_id') }}</el-descriptions-item>
            <el-descriptions-item label="仓库 id">{{ rowNumber(detail, 'warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="规格 id">{{ rowNumber(detail, 'sku_id') }}</el-descriptions-item>
            <el-descriptions-item label="缺口量">{{ rowNumber(detail, 'shortage_qty') }}</el-descriptions-item>
            <el-descriptions-item label="处理结果" :span="2">{{ rowText(detail, 'result') }}</el-descriptions-item>
          </template>
        </el-descriptions>

        <el-table
 v-if="detailItems.length> 0"
 :data="detailItems"

 size="small"
 class="detail-items"
 data-test="detail-items">
          <el-table-column label="规格 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts'" label="账面" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'book_qty') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts'" label="锁定快照" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'reserved_qty_snapshot') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts'" label="实存" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'counted_qty') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts'" label="差异" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'diff_qty') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts'" label="处置" min-width="120">
            <template #default="{ row }">{{ dispositionLabel(rowText(row, 'disposition')) }}</template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'counts' && costVisible()" label="单位成本" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'unit_cost') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'transfers'" label="调拨量" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'transfers'" label="已接收" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty_received') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'transfers'" label="在途" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'in_transit_base') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'transfers' && costVisible()" label="成本" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'unit_cost') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'transfers' && costVisible()" label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'amount') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'outbounds'" label="数量" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'outbounds' && costVisible()" label="单位成本" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'unit_cost') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'outbounds' && costVisible()" label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowText(row, 'amount') }}</span></template>
          </el-table-column>
        </el-table>

        <template v-if="detailTab === 'transfers' && detailVariances.length > 0">
          <div class="detail-title">差异核销</div>
          <el-table :data="detailVariances" size="small" data-test="detail-variances">
            <el-table-column label="方式" min-width="110">
              <template #default="{ row }">{{ varianceKindLabel(rowText(row, 'kind')) }}</template>
            </el-table-column>
            <el-table-column label="规格 id" min-width="90">
              <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
            </el-table-column>
            <el-table-column label="数量" min-width="90" align="right">
              <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty') }}</span></template>
            </el-table-column>
            <el-table-column v-if="costVisible()" label="金额" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ rowText(row, 'amount') }}</span></template>
            </el-table-column>
            <el-table-column label="原因" min-width="140" show-overflow-tooltip>
              <template #default="{ row }">{{ rowText(row, 'reason') }}</template>
            </el-table-column>
          </el-table>
        </template>
      </template>
    </el-drawer>

    <!-- 新建盘点单 -->
    <el-dialog v-model="countVisible" title="新建盘点单" width="520px">
      <el-form :model="countForm" label-width="110px">
        <el-form-item label="仓库 id">
          <el-input v-model="countForm.warehouseId" data-test="count-warehouse" />
        </el-form-item>
        <el-form-item label="范围">
          <el-radio-group v-model="countForm.scope">
            <el-radio-button value="all">全仓</el-radio-button>
            <el-radio-button value="category">按分类</el-radio-button>
            <el-radio-button value="sku">按规格</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item v-if="countForm.scope === 'category'" label="分类 id">
          <el-input v-model="countForm.categoryId" data-test="count-category" />
        </el-form-item>
        <el-form-item v-if="countForm.scope === 'sku'" label="规格 id 列表">
          <el-input v-model="countForm.skuIds" placeholder="逗号或空格分隔" data-test="count-skus" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="countForm.remark" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="countVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-count" @click="submitCount">创建</el-button>
      </template>
    </el-dialog>

    <!-- 录入实盘 -->
    <el-dialog v-model="recordVisible" title="录入实盘" width="900px">
      <el-alert
        type="info"
        :closable="false"
        show-icon
        title="只提交填了实存的行；实存小于锁定量时必须选择处置（换仓 / 缺货工单），否则确认盘点会被后端拦下。"
      />
      <el-table :data="recordLines" size="small" class="detail-items" data-test="record-lines">
        <el-table-column label="规格 id" min-width="90">
          <template #default="{ row }">{{ row.skuId }}</template>
        </el-table-column>
        <el-table-column label="账面 / 锁定" min-width="120">
          <template #default="{ row }">{{ row.bookQty }} / {{ row.reservedQty }}</template>
        </el-table-column>
        <el-table-column label="实存" min-width="120">
          <template #default="{ row }">
            <el-input v-model="row.countedQty" data-test="record-counted" />
          </template>
        </el-table-column>
        <el-table-column label="原因" min-width="120">
          <template #default="{ row }">
            <el-input v-model="row.reason" />
          </template>
        </el-table-column>
        <el-table-column label="单位成本（元）" min-width="130">
          <template #default="{ row }">
            <el-input v-model="row.unitCost" placeholder="可空" />
          </template>
        </el-table-column>
        <el-table-column label="处置" min-width="260">
          <template #default="{ row }">
            <el-radio-group v-model="row.disposition" size="small">
              <el-radio-button value="">暂不处置</el-radio-button>
              <el-radio-button value="none">不处置</el-radio-button>
              <el-radio-button value="transfer">换仓</el-radio-button>
              <el-radio-button value="shortage_ticket">缺货工单</el-radio-button>
            </el-radio-group>
          </template>
        </el-table-column>
        <el-table-column label="换仓目标仓" min-width="120">
          <template #default="{ row }">
            <el-input
              v-model="row.dispositionWarehouseId"
              :disabled="row.disposition !== 'transfer'"
              data-test="record-warehouse"
            />
          </template>
        </el-table-column>
      </el-table>
      <template #footer>
        <el-button @click="recordVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-record" @click="submitRecord">提交实盘</el-button>
      </template>
    </el-dialog>

    <!-- 缺货工单处置 -->
    <el-dialog v-model="ticketVisible" title="处置缺货工单" width="480px">
      <el-form :model="ticketForm" label-width="120px">
        <el-form-item label="处置结论">
          <el-radio-group v-model="ticketForm.resolution">
            <el-radio-button value="reduce">减量</el-radio-button>
            <el-radio-button value="cancel">取消订单</el-radio-button>
            <el-radio-button value="transfer">换仓补货</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item v-if="ticketForm.resolution === 'transfer'" label="补货目标仓 id">
          <el-input v-model="ticketForm.toWarehouseId" data-test="ticket-warehouse" />
        </el-form-item>
        <el-form-item label="处理结果">
          <el-input v-model="ticketForm.result" type="textarea" :rows="2" data-test="ticket-result" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="ticketVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-ticket" @click="submitTicketResolve">提交处置</el-button>
      </template>
    </el-dialog>

    <!-- 新建调拨单 -->
    <el-dialog v-model="transferVisible" title="新建调拨单" width="640px">
      <el-form :model="transferForm" label-width="110px">
        <el-form-item label="调出仓 id">
          <el-input v-model="transferForm.fromWarehouseId" data-test="transfer-from" />
        </el-form-item>
        <el-form-item label="调入仓 id">
          <el-input v-model="transferForm.toWarehouseId" data-test="transfer-to" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="transferForm.businessDate" placeholder="YYYY-MM-DD（可空）" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="transferForm.remark" />
        </el-form-item>
      </el-form>
      <el-table :data="transferLines" size="small" data-test="transfer-lines">
        <el-table-column label="规格 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.skuId" data-test="transfer-line-sku" />
          </template>
        </el-table-column>
        <el-table-column label="数量（基础单位）" min-width="160">
          <template #default="{ row }">
            <el-input v-model="row.qty" data-test="transfer-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button
              v-if="transferLines.length > 1"
              link
              type="danger"
              size="small"
              @click="transferLines.splice($index, 1)"
            >
              删除
            </el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="transferLines = [...transferLines, newSkuLine()]">
        添加一行
      </el-button>
      <template #footer>
        <el-button @click="transferVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-transfer" @click="submitTransfer">创建</el-button>
      </template>
    </el-dialog>

    <!-- 接收调拨 -->
    <el-dialog v-model="receiveVisible" title="接收调拨" width="640px">
      <el-alert
        type="info"
        :closable="false"
        show-icon
        title="不填明细表示一次接收全部未接收的在途数量；同一明细只允许接收一次，剩余在途走差异核销。"
      />
      <el-table :data="receiveLines" size="small" class="detail-items" data-test="receive-lines">
        <el-table-column label="规格 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.skuId" data-test="receive-line-sku" />
          </template>
        </el-table-column>
        <el-table-column label="接收数量" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.qty" data-test="receive-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeReceiveLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addReceiveLine">添加一行</el-button>
      <template #footer>
        <el-button @click="receiveVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-receive" @click="submitReceive">确认接收</el-button>
      </template>
    </el-dialog>

    <!-- 核销调拨差异 -->
    <el-dialog v-model="varianceVisible" title="核销调拨差异" width="640px">
      <el-form :model="varianceForm" label-width="110px">
        <el-form-item label="调拨单号">
          <el-input v-model="varianceForm.transferNo" disabled />
        </el-form-item>
        <el-form-item label="核销方式">
          <el-radio-group v-model="varianceForm.kind">
            <el-radio-button value="loss">报损</el-radio-button>
            <el-radio-button value="return">退回原仓</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="原因">
          <el-input v-model="varianceForm.reason" type="textarea" :rows="2" data-test="variance-reason" />
        </el-form-item>
      </el-form>
      <el-table :data="varianceLines" size="small" data-test="variance-lines">
        <el-table-column label="规格 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.skuId" data-test="variance-line-sku" />
          </template>
        </el-table-column>
        <el-table-column label="核销数量" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.qty" data-test="variance-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeVarianceLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addVarianceLine">添加一行</el-button>
      <template #footer>
        <el-button @click="varianceVisible = false">取消</el-button>
        <el-button type="warning" data-test="submit-variance" @click="submitVariance">确认核销</el-button>
      </template>
    </el-dialog>

    <!-- 新建报损 / 其他出库 -->
    <el-dialog v-model="outboundVisible" title="新建报损 / 其他出库" width="640px">
      <el-form :model="outboundForm" label-width="110px">
        <el-form-item label="仓库 id">
          <el-input v-model="outboundForm.warehouseId" data-test="outbound-warehouse" />
        </el-form-item>
        <el-form-item label="类型">
          <el-radio-group v-model="outboundForm.kind">
            <el-radio-button value="loss">报损</el-radio-button>
            <el-radio-button value="other">其他出库</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="原因">
          <el-input v-model="outboundForm.reason" type="textarea" :rows="2" data-test="outbound-reason" />
        </el-form-item>
      </el-form>
      <el-table :data="outboundLines" size="small" data-test="outbound-lines">
        <el-table-column label="规格 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.skuId" data-test="outbound-line-sku" />
          </template>
        </el-table-column>
        <el-table-column label="数量（基础单位）" min-width="160">
          <template #default="{ row }">
            <el-input v-model="row.qty" data-test="outbound-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeOutboundLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addOutboundLine">添加一行</el-button>
      <template #footer>
        <el-button @click="outboundVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-outbound" @click="submitOutbound">创建</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.m4-page {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.detail-items {
  margin-top: 12px;
}

.detail-title {
  margin: 16px 0 8px;
  color: var(--color-text-primary);
  font-size: var(--font-heading-size);
  font-weight: var(--font-heading-weight);
  line-height: var(--font-heading-line-height);
}

.add-line {
  margin-top: 8px;
}
</style>
