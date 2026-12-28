<script setup lang="ts">
/**
 * 结算与对账页：提成 / 配送费（明细 + 结算单 + 付款 + 导出）与客户 / 配送员对账。
 *
 * 两项结算授权严格分离（D-M4-17）：提成看 `commission.settle`，配送费看 `delivery_fee.settle`，
 * 逐页签由后端 403 判定；导出是独立授权项 `export.execute`，未授权不生成文件。
 */
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import AttachmentField from '@/components/m4/AttachmentField.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  confirmSettlement,
  createSettlement,
  exportCommissionSettlements,
  exportDeliveryFeeSettlements,
  fetchCommissionItems,
  fetchCommissionSettlementDetail,
  fetchCommissionSettlements,
  fetchCourierReconciliation,
  fetchCustomerReconciliation,
  fetchDeliveryFeeItems,
  fetchDeliveryFeeSettlementDetail,
  fetchDeliveryFeeSettlements,
  paySettlement,
  voidSettlement,
} from '@/api/m4'
import type { PaySettlementBody, Settlement } from '@/api/m4'
import { createExportJob } from '@/api/endpoints'
import { hasPermission } from '@/stores/session'
import { saveBlob } from '@/utils/download'
import { yuanToFen } from '@/utils/money'
import { money, rowCent, rowNumber, rowStatus, rowText } from '@/views/m4/common'
import { fetchSalesReceipts } from '@/api/endpoints'
import type { SalesReceiptRow } from '@/api/types'
import { formatCent } from '@/utils/money'
import {
  receiptKindLabel,
  receiptMethodLabel,
} from '@/views/finance/finance'
import {
  PAY_CLOSING_NOT_ALLOWED_TEXT,
  SETTLEMENT_PERMISSIONS,
  closingText,
  describeReconciliationError,
  describeSettlementError,
  exportEnabled,
  ledgerCoverageText,
  ledgerNoteText,
  payAmountError,
  payMethodLabel,
  payValidationText,
  receiptDrawerSumCent as receiptDrawerSumCentFn,
  settlementEmptyText,
  settlementItemKindLabel,
  settlementRowActionEnabled,
  settlementStatusLabel,
  subjectIdOf,
  summarizeItems,
} from './settlement'
import type { ItemsSummary } from './settlement'

type Tab =
  | 'commission'
  | 'commission-items'
  | 'delivery-fee'
  | 'delivery-fee-items'
  | 'customers'
  | 'couriers'
type Row = Record<string, unknown>

const PAGE_SIZE = 20
const ITEMS_SUMMARY_PAGE_SIZE = 100
const ITEMS_SUMMARY_MAX_PAGES = 50
const ITEMS_SUMMARY_MAX_ROWS = ITEMS_SUMMARY_PAGE_SIZE * ITEMS_SUMMARY_MAX_PAGES

/** 卡内块头标题：与侧栏单行页签同名，避免另造文案 */
const TAB_TITLES: Record<Tab, string> = {
  commission: '提成结算',
  'commission-items': '提成明细',
  'delivery-fee': '配送费结算',
  'delivery-fee-items': '配送费明细',
  customers: '客户净付款对账',
  couriers: '配送员代收对账',
}

/** 块头右侧说明：条数只由分页器承担，块头不再重复计数（B 片 P1 口径） */
const BLOCK_HINT = '数据范围由后端注入，条数见分页器'

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 100, bar: 55 },
  { span: 220, bar: 78 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 120, bar: 55 },
  { span: 100, bar: 52 },
  { span: 240, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 200, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]
const SETTLEMENT_TAB_KEYS: readonly Tab[] = [
  'commission',
  'commission-items',
  'delivery-fee',
  'delivery-fee-items',
  'customers',
  'couriers',
]
const activeTab = useQueryTab<Tab>(SETTLEMENT_TAB_KEYS, 'commission')
const filters = reactive({
  status: '',
  subjectId: '',
  periodStart: '',
  periodEnd: '',
  onlyUnsettled: false,
})

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')
const ledgerNote = ref('')
const ledgerCoverage = ref('')
const ledgerCovered = ref(false)
const exporting = ref(false)
const itemsSummary = ref<ItemsSummary | null>(null)
const itemsSummaryAggregated = ref(0)
const itemsSummaryTotal = ref(0)
const itemsSummaryTruncated = ref(false)

const createVisible = ref(false)
const createForm = reactive({ subjectId: '', periodStart: '', periodEnd: '' })

const payVisible = ref(false)
const payTarget = ref<Row | null>(null)
const payErrorText = ref('')
const payForm = reactive({
  amountYuan: '',
  method: 'bank',
  account: '',
  voucherFileId: '',
  note: '',
})

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<Settlement | null>(null)

// ---------------------------------------------------------------- B5 按流水展开（S12 销售收款）

/** 一次最多拉取多少页流水用于抽屉合计（与明细合计同口径，超出截断提示）。 */
const RECEIPT_DRAWER_MAX_PAGES = 50
const RECEIPT_DRAWER_PAGE_SIZE = 100

const receiptDrawerVisible = ref(false)
const receiptDrawerLoading = ref(false)
const receiptDrawerRows = ref<SalesReceiptRow[]>([])
const receiptDrawerTotal = ref(0)
const receiptDrawerAggregated = ref(0)
const receiptDrawerTruncated = ref(false)
/** 抽屉当前展开的订单 id（客户对账行按订单维聚合，行内无 settlement_id）。 */
const receiptDrawerOrderId = ref<number | null>(null)
/** 抽屉取数失败文案（P2-7：保留抽屉与已得数据，不再整体关闭丢数据）。 */
const receiptDrawerErrorText = ref('')
/** 抽屉行按对账口径折算的净付款合计（分）。 */
const receiptDrawerSumCent = ref(0)
/** 汇总行上的净付款金额（分），用于抽屉里对照「合计 = 汇总」。 */
const receiptDrawerSummaryCent = ref(0)

/** 抽屉合计与汇总数的偏差（分）；0 表示对平。 */
const receiptDrawerDeltaCent = computed(() => receiptDrawerSumCent.value - receiptDrawerSummaryCent.value)

/** P1-A 平账语义：偏差 0 → success 对平；非 0 → error 不对平并给说明文案。 */
const receiptDrawerBalanced = computed(() => receiptDrawerDeltaCent.value === 0)

async function openReceiptDrawer(row: Row): Promise<void> {
  // 客户对账行是「订单维」聚合（order_id + customer_id + net_paid_cent），无 settlement_id。
  const rawOrderId = rowCent(row, 'order_id')
  const orderId = typeof rawOrderId === 'number' && Number.isFinite(rawOrderId) && rawOrderId > 0
    ? rawOrderId
    : null
  const summaryRaw = rowCent(row, 'net_paid_cent') ?? rowCent(row, 'paid_cent') ?? 0
  const summaryCent = typeof summaryRaw === 'number' ? summaryRaw : 0
  receiptDrawerOrderId.value = orderId
  receiptDrawerSummaryCent.value = summaryCent
  receiptDrawerVisible.value = true
  receiptDrawerLoading.value = true
  receiptDrawerRows.value = []
  receiptDrawerTotal.value = 0
  receiptDrawerAggregated.value = 0
  receiptDrawerTruncated.value = false
  receiptDrawerSumCent.value = 0
  receiptDrawerErrorText.value = ''
  try {
    if (receiptDrawerOrderId.value === null) {
      // 保留抽屉打开，提示该行无法展开（不整体关闭）。
      receiptDrawerErrorText.value = '该行缺少 order_id，无法按流水展开'
      return
    }
    const all: SalesReceiptRow[] = []
    let reportedTotal = 0
    for (let pageNo = 1; pageNo <= RECEIPT_DRAWER_MAX_PAGES; pageNo += 1) {
      const res = await fetchSalesReceipts({
        order_id: receiptDrawerOrderId.value,
        page: pageNo,
        page_size: RECEIPT_DRAWER_PAGE_SIZE,
      })
      reportedTotal = res.meta.total
      all.push(...res.items)
      if (all.length >= reportedTotal || res.items.length === 0) break
    }
    receiptDrawerRows.value = all
    receiptDrawerTotal.value = reportedTotal
    receiptDrawerAggregated.value = all.length
    receiptDrawerTruncated.value = reportedTotal > all.length
    // 按对账口径折算净付款，而非直接累加台账原额。
    receiptDrawerSumCent.value = receiptDrawerSumCentFn(all)
  } catch (caught) {
    // P2-7：不再自抛错误被 describe() 吞文案、也不整体关闭抽屉丢已得数据；
    // 仅在抽屉内给出真实错误文案，已拉到的行保留展示。
    receiptDrawerErrorText.value = describe(caught).message
  } finally {
    receiptDrawerLoading.value = false
  }
}

const isSettlementTab = computed(
  () => activeTab.value === 'commission' || activeTab.value === 'delivery-fee',
)
const isItemsTab = computed(
  () => activeTab.value === 'commission-items' || activeTab.value === 'delivery-fee-items',
)
const kind = computed<'commission' | 'delivery-fee'>(() =>
  activeTab.value === 'delivery-fee' || activeTab.value === 'delivery-fee-items'
    ? 'delivery-fee'
    : 'commission',
)
const canSettle = () => hasPermission(SETTLEMENT_PERMISSIONS[kind.value])
const canReconcile = () => hasPermission('finance.reconcile')
const canExport = () => hasPermission('export.execute')

/** 付款金额校验文案（非空即禁用提交）：后端要求 `amount_cent >= 1`。 */
const payAmountErrorText = computed(() => payAmountError(payForm.amountYuan))
/** 待付 ≤ 0：不支持付款结清（后端 422，这里先给同口径提示）。 */
const payClosingNotAllowed = computed(() => {
  const closing = payTarget.value ? rowCent(payTarget.value, 'closing_unpaid_cent') : null
  return typeof closing === 'number' && closing <= 0
})

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function requireInt(raw: string, label: string): number {
  const value = positiveInt(raw.trim())
  if (value === undefined) throw new Error(`${label}必须为正整数`)
  return value
}

function requireText(raw: string, label: string): string {
  const value = raw.trim()
  if (!value) throw new Error(`${label}必填`)
  return value
}

function optionalYuan(raw: string, label: string): number | null {
  if (raw.trim() === '') return null
  try {
    return yuanToFen(raw)
  } catch {
    throw new Error(`${label}格式须为 元.角分（最多两位小数）`)
  }
}

function errorOf(caught: unknown): string {
  return caught instanceof Error ? caught.message : '表单填写有误'
}

function describe(error: unknown) {
  if (isSettlementTab.value || isItemsTab.value) {
    return describeSettlementError(error, kind.value)
  }
  return describeReconciliationError(error)
}

function itemsQuery() {
  return {
    subject_id: positiveInt(filters.subjectId),
    period_start: filters.periodStart || undefined,
    period_end: filters.periodEnd || undefined,
    only_unsettled: filters.onlyUnsettled || undefined,
  }
}

async function fetchItemsPage(
  kindValue: 'commission' | 'delivery-fee',
  pageNo: number,
  pageSize: number,
): Promise<{ items: Row[]; page: { total: number } }> {
  const query = { ...itemsQuery(), page: pageNo, page_size: pageSize }
  return (kindValue === 'commission'
    ? await fetchCommissionItems(query)
    : await fetchDeliveryFeeItems(query)) as unknown as { items: Row[]; page: { total: number } }
}

/** 明细合计：筛选项变化时聚合一次（翻页不重扫全表）。 */
async function loadItemsSummary(): Promise<void> {
  const kindValue = kind.value
  const allRows: Row[] = []
  let reportedTotal = 0
  for (let summaryPage = 1; summaryPage <= ITEMS_SUMMARY_MAX_PAGES; summaryPage += 1) {
    const res = await fetchItemsPage(kindValue, summaryPage, ITEMS_SUMMARY_PAGE_SIZE)
    reportedTotal = res.page.total
    allRows.push(...res.items)
    if (allRows.length >= reportedTotal || res.items.length === 0) break
  }
  itemsSummary.value = summarizeItems(kindValue, allRows)
  itemsSummaryAggregated.value = allRows.length
  itemsSummaryTotal.value = reportedTotal
  itemsSummaryTruncated.value = reportedTotal > allRows.length
}

function clearSummary(): void {
  itemsSummary.value = null
  itemsSummaryAggregated.value = 0
  itemsSummaryTotal.value = 0
  itemsSummaryTruncated.value = false
}

function applyLoadError(caught: unknown): void {
  const failure = describe(caught)
  items.value = []
  total.value = 0
  if (failure.kind === 'forbidden') {
    forbiddenText.value = failure.message
  } else if (caught instanceof ApiError) {
    errorText.value = `${failure.message}（request_id：${caught.requestId}）`
  } else {
    errorText.value = failure.message
  }
}

/** 只取当前页（翻页仅调用此函数，不触发合计聚合）。 */
async function loadPage(): Promise<void> {
  const paged = { page: page.value, page_size: PAGE_SIZE }
  let data: { items: Row[]; page: { total: number } }
  if (activeTab.value === 'commission') {
    data = (await fetchCommissionSettlements({
      status: filters.status || undefined,
      subject_id: positiveInt(filters.subjectId),
      ...paged,
    })) as unknown as { items: Row[]; page: { total: number } }
  } else if (activeTab.value === 'delivery-fee') {
    data = (await fetchDeliveryFeeSettlements({
      status: filters.status || undefined,
      subject_id: positiveInt(filters.subjectId),
      ...paged,
    })) as unknown as { items: Row[]; page: { total: number } }
  } else if (activeTab.value === 'commission-items' || activeTab.value === 'delivery-fee-items') {
    data = await fetchItemsPage(kind.value, page.value, PAGE_SIZE)
  } else if (activeTab.value === 'customers') {
    const response = await fetchCustomerReconciliation({
      period_start: filters.periodStart || undefined,
      period_end: filters.periodEnd || undefined,
      subject_id: positiveInt(filters.subjectId),
      ...paged,
    })
    data = response as unknown as { items: Row[]; page: { total: number } }
    ledgerNote.value = ledgerNoteText(response.ledger)
    ledgerCoverage.value = ledgerCoverageText(response.ledger)
    ledgerCovered.value = response.ledger?.period_covered === true
  } else {
    const response = await fetchCourierReconciliation({
      period_start: filters.periodStart || undefined,
      period_end: filters.periodEnd || undefined,
      ...paged,
    })
    data = response as unknown as { items: Row[]; page: { total: number } }
    ledgerNote.value = ledgerNoteText(response.ledger)
    ledgerCoverage.value = ledgerCoverageText(response.ledger)
    ledgerCovered.value = response.ledger?.period_covered === true
  }
  items.value = data.items
  total.value = data.page.total
}

/** 筛选 / 页签 / 动作后刷新：取当前页 + 明细页签聚合一次。 */
async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  ledgerNote.value = ''
  ledgerCoverage.value = ''
  ledgerCovered.value = false
  clearSummary()
  try {
    await loadPage()
    if (isItemsTab.value) {
      if (total.value <= PAGE_SIZE) {
        itemsSummary.value = summarizeItems(kind.value, items.value)
        itemsSummaryAggregated.value = items.value.length
        itemsSummaryTotal.value = total.value
        itemsSummaryTruncated.value = false
      } else {
        await loadItemsSummary()
      }
    }
  } catch (caught) {
    clearSummary()
    applyLoadError(caught)
  } finally {
    loading.value = false
  }
}

/** 翻页只取当前页；合计沿用上次筛选聚合结果。 */
async function loadCurrentPage(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  try {
    await loadPage()
  } catch (caught) {
    applyLoadError(caught)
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
  filters.subjectId = ''
  filters.periodStart = ''
  filters.periodEnd = ''
  filters.onlyUnsettled = false
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await loadCurrentPage()
}

watch(activeTab, () => {
  items.value = []
  total.value = 0
  void search()
})

async function run(action: () => Promise<unknown>, successText: string): Promise<void> {
  try {
    await action()
    ElMessage.success(successText)
    await load()
  } catch (caught) {
    const failure = describe(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
  }
}

// ---------------------------------------------------------------- 生成结算单

function openCreate(): void {
  createForm.subjectId = filters.subjectId
  createForm.periodStart = filters.periodStart
  createForm.periodEnd = filters.periodEnd
  createVisible.value = true
}

async function submitCreate(): Promise<void> {
  let body: { subject_id: number; period_start: string; period_end: string }
  try {
    body = {
      subject_id: requireInt(createForm.subjectId, '结算对象 id'),
      period_start: requireText(createForm.periodStart, '期间起'),
      period_end: requireText(createForm.periodEnd, '期间止'),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  try {
    await createSettlement(kind.value, body, newIdempotencyKey('settlement-create'))
    ElMessage.success('结算单已生成')
    createVisible.value = false
    await load()
  } catch (caught) {
    const failure = describe(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      createVisible.value = false
      await load()
    }
  }
}

// ---------------------------------------------------------------- 付款

function openPay(row: Row): void {
  payTarget.value = row
  const closing = row.closing_unpaid_cent
  // 待付 ≤ 0 不支持付款结清：金额留空，由后端 422 给出「请人工结转」的可见提示。
  payForm.amountYuan =
    typeof closing === 'number' && closing > 0 ? (closing / 100).toFixed(2) : ''
  payForm.method = 'bank'
  payForm.account = ''
  payForm.voucherFileId = ''
  payForm.note = ''
  payErrorText.value = ''
  payVisible.value = true
}

async function submitPay(): Promise<void> {
  const target = payTarget.value
  if (!target) return
  const amountError = payAmountError(payForm.amountYuan)
  if (amountError) {
    ElMessage.warning(amountError)
    return
  }
  let body: PaySettlementBody
  try {
    const voucher = payForm.voucherFileId.trim()
    body = {
      amount_cent: optionalYuan(payForm.amountYuan, '付款金额'),
      method:
        payForm.method === 'cash' ||
        payForm.method === 'wechat' ||
        payForm.method === 'alipay' ||
        payForm.method === 'other'
          ? payForm.method
          : 'bank',
      account: payForm.account,
      voucher_file_id: voucher ? requireInt(voucher, '付款凭证附件 id') : null,
      note: payForm.note,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const settlementNo = rowText(target, 'settlement_no')
  try {
    const result = await paySettlement(
      kind.value,
      settlementNo,
      body,
      newIdempotencyKey('settlement-pay'),
    )
    ElMessage.success(`付款已登记（${result.payment.payment_no}，${money(result.payment.amount_cent)}）`)
    if (result.payment.duplicate_suspect) {
      ElMessage.warning('同结算单同方式同金额同业务日已有付款记录，请人工复核')
    }
    payVisible.value = false
    payErrorText.value = ''
    await load()
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 422) {
      // 422（含「待付 ≤ 0 不支持付款结清，请人工结转」）必须在弹窗里可见，弹窗不关。
      payErrorText.value = payValidationText(caught)
      ElMessage.warning(payErrorText.value)
      return
    }
    const failure = describe(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      payVisible.value = false
      await load()
    }
  }
}

// ---------------------------------------------------------------- 详情与导出

async function openDetail(row: Row): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    const settlementNo = rowText(row, 'settlement_no')
    detail.value =
      kind.value === 'commission'
        ? await fetchCommissionSettlementDetail(settlementNo)
        : await fetchDeliveryFeeSettlementDetail(settlementNo)
  } catch (caught) {
    ElMessage.warning(describe(caught).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

async function exportCurrent(): Promise<void> {
  exporting.value = true
  try {
    if (activeTab.value === 'customers') {
      // 客户对账：统一异步入口（9 类契约已含 reconciliation_customers）
      const job = await createExportJob(
        {
          export_type: 'reconciliation_customers',
          filters: {
            period_start: filters.periodStart || undefined,
            period_end: filters.periodEnd || undefined,
            subject_id: positiveInt(filters.subjectId),
          },
        },
        newIdempotencyKey('export-settlement'),
      )
      ElMessage.success(`导出任务已创建：${job.job_no}，请到「数据 → 导出任务」页签下载`)
    } else {
      // 提成/配送费结算：P1-1 拍板保留同步下载（契约 9 类暂未承接，待扩类型后再切异步）
      const file =
        kind.value === 'commission'
          ? await exportCommissionSettlements({
              status: filters.status || undefined,
              subject_id: positiveInt(filters.subjectId),
              page: 1,
              page_size: 1000,
            })
          : await exportDeliveryFeeSettlements({
              status: filters.status || undefined,
              subject_id: positiveInt(filters.subjectId),
              page: 1,
              page_size: 1000,
            })
      saveBlob(file.blob, file.fileName)
      ElMessage.success('导出已生成')
    }
  } catch (caught) {
    ElMessage.warning(describe(caught).message)
  } finally {
    exporting.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader
      title="结算与对账"
      description="提成结算、配送费结算、客户净付款对账与配送员代收对账"
    />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">{{ TAB_TITLES[activeTab] }}</span>
        <span class="blockhead__hint">{{ BLOCK_HINT }}</span>
      </div>

      <el-form :model="filters" inline class="card-toolbar">
        <el-form-item v-if="isSettlementTab" label="状态">
          <el-input v-model="filters.status" clearable placeholder="draft/confirmed/paid" style="width: 170px" />
        </el-form-item>
        <el-form-item v-if="isSettlementTab || isItemsTab || activeTab === 'customers'" label="对象 id">
          <el-input v-model="filters.subjectId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item v-if="!isSettlementTab" label="期间起">
          <el-input v-model="filters.periodStart" clearable placeholder="YYYY-MM-DD" style="width: 140px" />
        </el-form-item>
        <el-form-item v-if="!isSettlementTab" label="期间止">
          <el-input v-model="filters.periodEnd" clearable placeholder="YYYY-MM-DD" style="width: 140px" />
        </el-form-item>
        <el-form-item v-if="isItemsTab" label="只看未结算">
          <el-switch v-model="filters.onlyUnsettled" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
          <el-button
            v-if="isSettlementTab && canSettle()"
            type="success"
            data-test="open-create"
            @click="openCreate"
          >
            生成结算单
          </el-button>
          <el-button
            v-if="isSettlementTab && exportEnabled(canExport(), canSettle())"
            type="warning"
            :loading="exporting"
            data-test="export-settlements"
            @click="exportCurrent"
          >
            导出结算单
          </el-button>
          <el-button
            v-if="activeTab === 'customers' && exportEnabled(canExport(), canReconcile())"
            type="warning"
            :loading="exporting"
            data-test="export-customers"
            @click="exportCurrent"
          >
            导出客户对账
          </el-button>
        </el-form-item>
      </el-form>

      <div class="card-pad">
        <el-alert
          v-if="!isSettlementTab && !isItemsTab && !canReconcile()"
          type="warning"
          :closable="false"
          show-icon
          title="当前账号无 finance.reconcile 授权项，对账列表将由后端按 403 处理"
        />
        <el-alert
          v-if="ledgerNote"
          type="info"
          :closable="false"
          show-icon
          :title="ledgerNote"
          data-test="ledger-note"
        />
        <el-alert
          v-if="ledgerCoverage"
          :type="ledgerCovered ? 'success' : 'warning'"
          :closable="false"
          show-icon
          :title="ledgerCoverage"
          data-test="ledger-coverage"
        />
      </div>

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
            <p>{{ settlementEmptyText(activeTab) }}</p>
            <p class="el-empty__desc">试试调整期间、状态或对象条件后再查询</p>
          </template>
          <el-button type="primary" @click="resetFilters">清空筛选</el-button>
        </el-empty>
      </div>

      <template v-else>
        <div v-if="isItemsTab && itemsSummary" class="bulk-bar" data-test="items-summary">
          <template v-if="activeTab === 'commission-items'">
            <span>筛选合计：提成 <strong class="num">{{ money(itemsSummary.totalCent) }}</strong> 元</span>
          </template>
          <template v-else>
            <span>
              筛选合计：工资 <strong class="num">{{ money(itemsSummary.totalCent) }}</strong> 元 · 未结算
              <strong class="num" data-test="summary-unsettled">{{ money(itemsSummary.unsettledCent) }}</strong> 元 · 已结算
              <strong class="num" data-test="summary-settled">{{ money(itemsSummary.settledCent) }}</strong> 元
            </span>
          </template>
          <span
            v-if="itemsSummaryTruncated"
            class="summary-warning"
            data-test="items-summary-truncated"
          >
            已聚合 {{ itemsSummaryAggregated }} 条 / 共 {{ itemsSummaryTotal }} 条，超出单次合计上限（{{ ITEMS_SUMMARY_MAX_ROWS }} 条）的部分未计入
          </span>
        </div>
        <el-table v-if="isSettlementTab" :data="items" v-loading="loading" data-test="settlements-table">
          <el-table-column label="结算单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'settlement_no') }}</template>
          </el-table-column>
          <el-table-column label="对象 id" min-width="100">
            <template #default="{ row }">{{ subjectIdOf(row, kind) ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="期间" min-width="220">
            <template #default="{ row }">
              {{ rowText(row, 'period_start') }} ~ {{ rowText(row, 'period_end') }}
            </template>
          </el-table-column>
          <el-table-column label="计提" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'accrual_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="冲减" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'reversal_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="调整" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'adjustment_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="已付" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'paid_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="待付" min-width="120" align="right">
            <template #default="{ row }">
              <strong class="num">{{ closingText(row) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ settlementStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="260" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-detail" @click="openDetail(row)">
                详情
              </el-button>
              <el-button
                v-if="settlementRowActionEnabled(row, 'confirm_settlement', canSettle())"
                link
                type="primary"
                size="small"
                data-test="confirm-settlement"
                @click="
                  run(
                    () =>
                      confirmSettlement(
                        kind,
                        rowText(row, 'settlement_no'),
                        newIdempotencyKey('settlement-confirm'),
                      ),
                    '结算单已确认',
                  )
                "
              >
                确认
              </el-button>
              <el-button
                v-if="settlementRowActionEnabled(row, 'pay_settlement', canSettle())"
                link
                type="success"
                size="small"
                data-test="pay-settlement"
                @click="openPay(row)"
              >
                登记付款
              </el-button>
              <el-button
                v-if="settlementRowActionEnabled(row, 'void_settlement', canSettle())"
                link
                type="danger"
                size="small"
                data-test="void-settlement"
                @click="
                  run(
                    () =>
                      voidSettlement(
                        kind,
                        rowText(row, 'settlement_no'),
                        newIdempotencyKey('settlement-void'),
                      ),
                    '草稿已作废',
                  )
                "
              >
                作废
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'commission-items'"
 :data="items" v-loading="loading"


 data-test="commission-items-table">
          <el-table-column label="订单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'order_no') }}</template>
          </el-table-column>
          <el-table-column label="订单行 id" min-width="110">
            <template #default="{ row }">{{ rowNumber(row, 'order_item_id') }}</template>
          </el-table-column>
          <el-table-column label="业务员 id" min-width="110">
            <template #default="{ row }">{{ rowNumber(row, 'salesperson_id') }}</template>
          </el-table-column>
          <el-table-column label="提成方式" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'commission_kind') }}</template>
          </el-table-column>
          <el-table-column label="提成" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'commission_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="结算状态" min-width="100">
            <template #default="{ row }">{{ row.settled ? '已结算' : '未结算' }}</template>
          </el-table-column>
          <el-table-column label="签收时间" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'signed_at') }}</template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'delivery-fee-items'"
 :data="items" v-loading="loading"


 data-test="delivery-fee-items-table">
          <el-table-column label="任务号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'task_no') }}</template>
          </el-table-column>
          <el-table-column label="订单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'order_no') }}</template>
          </el-table-column>
          <el-table-column label="配送员 id" min-width="110">
            <template #default="{ row }">{{ rowNumber(row, 'courier_id') }}</template>
          </el-table-column>
          <el-table-column label="配送费" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'courier_fee_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="实收量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty_received_base') }}</span></template>
          </el-table-column>
          <el-table-column label="结算状态" min-width="100">
            <template #default="{ row }">{{ row.settled ? '已结算' : '未结算' }}</template>
          </el-table-column>
          <el-table-column label="签收时间" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'signed_at') }}</template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'customers'"
 :data="items" v-loading="loading"


 data-test="customers-table">
          <el-table-column label="订单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'order_no') }}</template>
          </el-table-column>
          <el-table-column label="客户 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'customer_id') }}</template>
          </el-table-column>
          <el-table-column label="已收款" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'paid_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="已退款" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'refunded_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="净付款" min-width="130" align="right">
            <template #default="{ row }">
              <strong class="num">{{ money(rowCent(row, 'net_paid_cent')) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="170" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-receipt-drawer" @click="openReceiptDrawer(row)">
                按流水展开
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" v-loading="loading" data-test="couriers-table">
          <el-table-column label="配送员 id" min-width="110">
            <template #default="{ row }">{{ rowNumber(row, 'courier_id') }}</template>
          </el-table-column>
          <el-table-column label="姓名" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'name') }}</template>
          </el-table-column>
          <el-table-column label="代收" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'collected_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="已上交" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'remitted_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="退款抵扣" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'refund_offset_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="结算付款" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'settlement_paid_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="待上交" min-width="130" align="right">
            <template #default="{ row }">
              <strong class="num">{{ money(rowCent(row, 'outstanding_cent')) }}</strong>
            </template>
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

    <!-- B5 按流水展开抽屉（S12 销售收款；合计须与净付款汇总对平） -->
    <el-drawer v-model="receiptDrawerVisible" title="按流水展开：销售收款" size="820px">
      <TableSkeleton v-if="receiptDrawerLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else>
        <el-alert
          :type="receiptDrawerBalanced ? 'success' : 'error'"
          :closable="false"
          show-icon
          data-test="receipt-drawer-summary"
        >
          <template #title>
            汇总净付款 <span class="num">{{ formatCent(receiptDrawerSummaryCent) }}</span> 元
            · 流水合计 <span class="num">{{ formatCent(receiptDrawerSumCent) }}</span> 元
            · 偏差 <span class="num">{{ formatCent(receiptDrawerDeltaCent) }}</span> 元
            （{{ receiptDrawerBalanced ? '对平' : '不对平' }}）
          </template>
          <template #default v-if="!receiptDrawerBalanced">
            流水折算合计与订单汇总不一致，常见原因：未登记的收款/上缴/退款冲抵，或部分流水不在本次查询窗口内。
          </template>
        </el-alert>
        <el-alert
          v-if="receiptDrawerErrorText"
          type="error"
          :closable="false"
          show-icon
          class="drawer-gap"
          data-test="receipt-drawer-error"
          :title="receiptDrawerErrorText"
        />
        <el-alert
          v-if="receiptDrawerTruncated"
          type="warning"
          :closable="false"
          show-icon
          class="drawer-gap"
          :title="`已聚合 ${receiptDrawerAggregated} 条 / 共 ${receiptDrawerTotal} 条，超出单次上限的部分未计入`"
        />
        <el-table
          :data="receiptDrawerRows"
          size="small"
          class="detail-items"
          data-test="receipt-drawer-table">
          <el-table-column label="发生时间" min-width="160">
            <template #default="{ row }">{{ row.occurred_at?.replace('T', ' ').slice(0, 16) || '—' }}</template>
          </el-table-column>
          <el-table-column label="类型" min-width="110">
            <template #default="{ row }">{{ receiptKindLabel(row.kind) }}</template>
          </el-table-column>
          <el-table-column label="方向" min-width="80">
            <template #default="{ row }">{{ row.direction === 'in' ? '收入' : '付出' }}</template>
          </el-table-column>
          <el-table-column label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ formatCent(row.amount_cent) }}</span></template>
          </el-table-column>
          <el-table-column label="方式" min-width="110">
            <template #default="{ row }">{{ receiptMethodLabel(row.method) }}</template>
          </el-table-column>
          <el-table-column label="订单号" min-width="150">
            <template #default="{ row }">{{ row.order_no || '—' }}</template>
          </el-table-column>
          <el-table-column label="客户" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ row.customer_name || '—' }}</template>
          </el-table-column>
        </el-table>
      </template>
    </el-drawer>

    <!-- 结算单详情 -->
    <el-drawer v-model="detailVisible" title="结算单详情" size="820px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small" data-test="settlement-detail">
          <el-descriptions-item label="结算单号">{{ detail.settlement_no }}</el-descriptions-item>
          <el-descriptions-item label="状态">{{ settlementStatusLabel(detail.status) }}</el-descriptions-item>
          <el-descriptions-item label="期间">
            {{ detail.period_start }} ~ {{ detail.period_end }}
          </el-descriptions-item>
          <el-descriptions-item label="待付">{{ money(detail.closing_unpaid_cent) }}</el-descriptions-item>
          <el-descriptions-item label="计提">{{ money(detail.accrual_cent) }}</el-descriptions-item>
          <el-descriptions-item label="冲减">{{ money(detail.reversal_cent) }}</el-descriptions-item>
          <el-descriptions-item label="调整">{{ money(detail.adjustment_cent) }}</el-descriptions-item>
          <el-descriptions-item label="已付">{{ money(detail.paid_cent) }}</el-descriptions-item>
        </el-descriptions>

        <div class="detail-title">结算明细</div>
        <el-table :data="detail.items" size="small" data-test="settlement-items">
          <el-table-column label="类型" min-width="110">
            <template #default="{ row }">{{ settlementItemKindLabel(row.kind) }}</template>
          </el-table-column>
          <el-table-column label="金额" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(row.amount_cent) }}</span></template>
          </el-table-column>
          <el-table-column label="来源" min-width="150">
            <template #default="{ row }">{{ row.source_type }} #{{ row.source_id ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="备注" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ row.note || '—' }}</template>
          </el-table-column>
        </el-table>

        <div class="detail-title">付款记录</div>
        <div v-if="detail.payments === null" data-test="settlement-payments-hidden">—</div>
        <el-table v-else :data="detail.payments ?? []" size="small" data-test="settlement-payments">
          <el-table-column prop="payment_no" label="付款单号" min-width="150" />
          <el-table-column label="金额" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(row.amount_cent) }}</span></template>
          </el-table-column>
          <el-table-column label="方式" min-width="110">
            <template #default="{ row }">{{ payMethodLabel(row.method) }}</template>
          </el-table-column>
          <el-table-column label="账户" min-width="120" show-overflow-tooltip>
            <template #default="{ row }">{{ row.account || '—' }}</template>
          </el-table-column>
          <el-table-column label="凭证 id" min-width="90">
            <template #default="{ row }">{{ row.voucher_file_id ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="付款时间" min-width="170">
            <template #default="{ row }">{{ row.paid_at }}</template>
          </el-table-column>
        </el-table>
      </template>
    </el-drawer>

    <!-- 生成结算单 -->
    <el-dialog v-model="createVisible" title="生成结算单" width="460px">
      <el-form :model="createForm" label-width="110px">
        <el-form-item label="结算对象 id">
          <el-input v-model="createForm.subjectId" placeholder="业务员 / 配送员 id" data-test="create-subject" />
        </el-form-item>
        <el-form-item label="期间起">
          <el-input v-model="createForm.periodStart" placeholder="YYYY-MM-DD" data-test="create-start" />
        </el-form-item>
        <el-form-item label="期间止">
          <el-input v-model="createForm.periodEnd" placeholder="YYYY-MM-DD" data-test="create-end" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="createVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-create" @click="submitCreate">生成</el-button>
      </template>
    </el-dialog>

    <!-- 登记付款 -->
    <el-dialog v-model="payVisible" title="登记结算付款" width="520px">
      <el-alert
        v-if="payClosingNotAllowed"
        type="warning"
        :closable="false"
        show-icon
        :title="PAY_CLOSING_NOT_ALLOWED_TEXT"
        data-test="pay-closing-hint"
      />
      <el-alert
        v-if="payErrorText"
        type="error"
        :closable="false"
        show-icon
        :title="payErrorText"
        data-test="pay-error"
      />
      <el-alert
        v-if="payAmountErrorText"
        type="error"
        :closable="false"
        show-icon
        :title="payAmountErrorText"
        data-test="pay-amount-error"
      />
      <el-form :model="payForm" label-width="120px">
        <el-form-item label="付款金额（元）">
          <el-input v-model="payForm.amountYuan" placeholder="留空按待付全额结清" data-test="pay-amount" />
        </el-form-item>
        <el-form-item label="付款方式">
          <el-radio-group v-model="payForm.method">
            <el-radio-button value="bank">银行转账</el-radio-button>
            <el-radio-button value="cash">现金</el-radio-button>
            <el-radio-button value="wechat">微信</el-radio-button>
            <el-radio-button value="alipay">支付宝</el-radio-button>
            <el-radio-button value="other">其他</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="付款账户">
          <el-input v-model="payForm.account" placeholder="如 6222 **** 1234" data-test="pay-account" />
        </el-form-item>
        <el-form-item label="付款凭证">
          <AttachmentField v-model="payForm.voucherFileId" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="payForm.note" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="payVisible = false">取消</el-button>
        <el-button
          type="success"
          :disabled="payAmountErrorText !== null"
          data-test="submit-pay"
          @click="submitPay"
        >
          登记付款
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.detail-title {
  margin: 16px 0 8px;
  color: var(--color-text-primary);
  font-size: var(--font-heading-size);
  font-weight: var(--font-heading-weight);
  line-height: var(--font-heading-line-height);
}

.summary-warning {
  /* P2-c：--color-warning 全树未定义，改用 --el-color-warning（已映射到 --color-pc-warning-500） */
  color: var(--el-color-warning);
  font-weight: 500;
}
</style>
