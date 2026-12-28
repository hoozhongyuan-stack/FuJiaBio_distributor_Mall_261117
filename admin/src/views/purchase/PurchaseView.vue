<script setup lang="ts">
/**
 * 采购与供应商页：供应商档案、采购单 / 入库单 / 退货单、供应商付款、期间对账单与往来对账。
 *
 * 动作一律「授权项 + 行内动作集」双判定：行带 `allowed_actions` 时以行为准，否则按契约状态闭集
 * （见 `purchase.ts`）；后端仍是唯一判定（403 提示、409 读顶层状态后刷新）。
 */
import { onMounted, reactive, ref, watch } from 'vue'
import { h } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import AttachmentField from '@/components/m4/AttachmentField.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  cancelPurchaseOrder,
  closePurchaseOrder,
  confirmPurchaseReceipt,
  confirmPurchaseReturn,
  confirmSupplierPayment,
  confirmSupplierSettlement,
  createPurchaseOrder,
  createPurchaseReceipt,
  createPurchaseReturn,
  createSupplier,
  createSupplierPayment,
  createSupplierSettlement,
  fetchPurchaseOrderDetail,
  fetchPurchaseOrders,
  fetchPurchaseReceiptDetail,
  fetchPurchaseReceipts,
  fetchPurchaseReturnDetail,
  fetchPurchaseReturns,
  fetchSupplierLedger,
  fetchSupplierPayments,
  fetchSupplierReconciliation,
  fetchSuppliers,
  fetchSupplierSettlements,
  setSupplierStatus,
  submitPurchaseOrder,
  updateSupplier,
  voidSupplierSettlement,
} from '@/api/m4'
import type {
  CreatePurchaseOrderBody,
  CreatePurchaseReceiptBody,
  CreatePurchaseReturnBody,
  CreateSupplierPaymentBody,
  CreateSupplierSettlementBody,
} from '@/api/m4'
import { hasPermission, useSession } from '@/stores/session'
import { yuanToFen } from '@/utils/money'
import {
  confirmManualStockIn,
  createExportJob,
  createManualStockIn,
  fetchManualStockIn,
  fetchManualStockIns,
} from '@/api/endpoints'
import { money } from '@/views/m4/common'
import {
  PURCHASE_ORDER_ACTIONS,
  PURCHASE_RECEIPT_ACTIONS,
  PURCHASE_RETURN_ACTIONS,
  SUPPLIER_PAYMENT_ACTIONS,
  actionAllowedForRow,
  describePurchaseError,
  docStatusLabel,
  ledgerKindLabel,
  paymentKindLabel,
  paymentMethodLabel,
  purchaseEmptyText,
  purchaseOrderStatusLabel,
  rowActions,
  rowCent,
  rowDecimalText,
  rowNumber,
  rowStatus,
  rowText,
  settlementActionEnabled,
  supplierStatusLabel,
} from './purchase'

type Tab =
  | 'orders'
  | 'receipts'
  | 'returns'
  | 'manualStockIn'
  | 'payments'
  | 'settlements'
  | 'suppliers'
  | 'reconciliation'
type Row = Record<string, unknown>
interface LineForm {
  key: number
  first: string
  second: string
  third: string
  fourth: string
}

const PAGE_SIZE = 20

/** 卡内块头标题：与侧栏单行页签同名，避免另造文案 */
const TAB_TITLES: Record<Tab, string> = {
  orders: '采购与供应商',
  receipts: '入库单',
  returns: '退货单',
  manualStockIn: '手工入库',
  payments: '付款/收回退款',
  settlements: '供应商对账单',
  suppliers: '供应商档案',
  reconciliation: '往来对账',
}

/** 块头右侧说明：条数只由分页器承担，块头不再重复计数（B 片 P1 口径） */
const BLOCK_HINT = '数据范围由后端注入，条数见分页器'

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 110, bar: 55 },
  { span: 100, bar: 52 },
  { span: 120, bar: 58 },
  { span: 120, bar: 54 },
  { span: 100, bar: 52 },
  { span: 110, bar: 56 },
  { span: 110, bar: 56 },
  { span: 120, bar: 56 },
  { span: 100, bar: 52 },
  { span: 110, bar: 54 },
  { span: 200, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 200, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]
const { state } = useSession()
const PURCHASE_TAB_KEYS: readonly Tab[] = [
  'orders',
  'receipts',
  'returns',
  'manualStockIn',
  'payments',
  'settlements',
  'suppliers',
  'reconciliation',
]
const activeTab = useQueryTab<Tab>(PURCHASE_TAB_KEYS, 'orders')
const filters = reactive({ status: '', supplierId: '', warehouseId: '' })

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')
const exporting = ref(false)

const canManage = () => hasPermission('purchase.manage')
const canPay = () => hasPermission('purchase.pay')
const canReconcile = () => hasPermission('finance.reconcile')
const canExport = () => hasPermission('export.execute')
const costVisible = () => state.me?.can_view_cost === true && hasPermission('cost.view')

let lineKey = 1
function newLine(first = '', second = '', third = '', fourth = ''): LineForm {
  lineKey += 1
  return { key: lineKey, first, second, third, fourth }
}

// ---------------------------------------------------------------- 详情 / 往来明细

const detailVisible = ref(false)
const detailLoading = ref(false)
const detailTab = ref<Tab>('orders')
const detail = ref<Row | null>(null)
const detailItems = ref<Row[]>([])

const ledgerVisible = ref(false)
const ledgerLoading = ref(false)
const ledgerRows = ref<Row[]>([])
const ledgerSupplier = ref<Row | null>(null)

// ---------------------------------------------------------------- 表单

const supplierVisible = ref(false)
const supplierForm = reactive({
  id: 0,
  code: '',
  name: '',
  contactName: '',
  phone: '',
  address: '',
  note: '',
})

const orderVisible = ref(false)
const orderForm = reactive({ supplierId: '', warehouseId: '', businessDate: '', remark: '' })
const orderLines = ref<LineForm[]>([])

const closeVisible = ref(false)
const closeForm = reactive({ poNo: '', reason: '' })

const receiptVisible = ref(false)
const receiptForm = reactive({ poNo: '', businessDate: '', remark: '' })
const receiptLines = ref<LineForm[]>([])

const returnVisible = ref(false)
const returnForm = reactive({
  receiptNo: '',
  businessDate: '',
  reason: '',
  evidenceFileId: '',
})
const returnLines = ref<LineForm[]>([])

const paymentVisible = ref(false)
const paymentForm = reactive({
  supplierId: '',
  kind: 'payment',
  amountYuan: '',
  businessDate: '',
  method: 'bank',
  voucherFileId: '',
  note: '',
})

const settlementVisible = ref(false)
const settlementForm = reactive({
  supplierId: '',
  periodStart: '',
  periodEnd: '',
  expectedClosingYuan: '',
})

// ---------------------------------------------------------------- B5 手工入库（S13/0028）

const manualVisible = ref(false)
const manualForm = reactive({ warehouseId: '', businessDate: '', remark: '' })
/** P2-8：手工入库建单/确认的防连点锁。 */
const manualSubmitting = ref(false)
const confirmManualBusy = ref(false)
const manualLines = ref<LineForm[]>([newLine()])
const canOperateStock = () => hasPermission('stock.operate')

function manualLineEmpty(line: LineForm): boolean {
  return !line.first.trim() && !line.second.trim() && !line.third.trim()
}

function openManualCreate(): void {
  manualForm.warehouseId = ''
  manualForm.businessDate = new Date().toISOString().slice(0, 10)
  manualForm.remark = ''
  manualLines.value = [newLine()]
  manualVisible.value = true
}

function addManualLine(): void {
  manualLines.value = [...manualLines.value, newLine()]
}

function removeManualLine(key: number): void {
  if (manualLines.value.length <= 1) return
  manualLines.value = manualLines.value.filter((line) => line.key !== key)
}

async function submitManualCreate(): Promise<void> {
  let warehouseId = 0
  let businessDate: string | null = null
  try {
    warehouseId = requireInt(manualForm.warehouseId, '仓库 id')
    const date = manualForm.businessDate.trim()
    businessDate = date || null
    const items = manualLines.value
      .filter((line) => !manualLineEmpty(line))
      .map((line) => {
        const skuUnitId = requireInt(line.first, '规格单位 id')
        const qtyBase = requireInt(line.second, '基础数量')
        const unitCostCent = requireYuan(line.third, '成本单价（元/基础单位）')
        if (unitCostCent <= 0) throw new Error('成本单价必须为正')
        return { sku_unit_id: skuUnitId, qty_base: qtyBase, unit_cost_cent: unitCostCent }
      })
    if (items.length === 0) throw new Error('至少填写一行入库明细')
    // P2-8：防连点 + 同一次提交复用同一幂等键（连点/重试不换新键，保证后端只过一次账）。
    if (manualSubmitting.value) return
    manualSubmitting.value = true
    const idemKey = newIdempotencyKey('manual-stock-in')
    try {
      await submitDialog(
        () =>
          createManualStockIn(
            {
              warehouse_id: warehouseId,
              business_date: businessDate,
              remark: manualForm.remark.trim(),
              items,
            },
            idemKey,
          ),
        '手工入库单已建（草稿）',
        () => {
          manualVisible.value = false
        },
      )
    } finally {
      manualSubmitting.value = false
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
  }
}

async function confirmManual(row: Row): Promise<void> {
  // P2-8：确认同样防连点 + 复用幂等键（同一次提交重复点击只过一次账）。
  if (confirmManualBusy.value) return
  // P1-8：过账前二次确认，展示单号 + 成本合计 + 行数（成本不可见时给口径说明）。
  const docNo = rowText(row, 'doc_no')
  const costCent = rowCent(row, 'total_cost_cent')
  // P2-7：无成本权限时不拼「—（…） 元」——单位按条件拼接
  const costText = costCent === null ? '—（当前账号无成本查看权限）' : `${money(costCent)} 元`
  const totalQty = rowNumber(row, 'total_qty_base')
  try {
    await ElMessageBox.confirm(
      () => h('div', [
        h('p', `确认手工入库单「${docNo}」过账吗？过账后立即写库存台账，不可撤销。`),
        h('p', `成本合计：${costText}`),
        h('p', `基础数量合计：${totalQty}`),
      ]),
      '确认过账',
      { confirmButtonText: '确认过账', cancelButtonText: '再想想', type: 'warning' },
    )
  } catch (caught) {
    // 用户点取消/关闭不算错误；其余异常走统一提示。
    if (caught !== 'cancel' && caught !== 'close') {
      ElMessage.warning(describePurchaseError(caught).message)
    }
    return
  }
  confirmManualBusy.value = true
  const idemKey = newIdempotencyKey('manual-stock-in-confirm')
  try {
    await run(
      () => confirmManualStockIn(docNo, idemKey),
      '手工入库已确认过账',
    )
  } finally {
    confirmManualBusy.value = false
  }
}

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

function requireYuan(raw: string, label: string): number {
  try {
    return yuanToFen(raw)
  } catch {
    throw new Error(`${label}格式须为 元.角分（最多两位小数）`)
  }
}

function requireText(raw: string, label: string): string {
  const value = raw.trim()
  if (!value) throw new Error(`${label}必填`)
  return value
}

function rowHasCost(row: Row): boolean {
  return row.total_cost_value !== null && row.total_cost_value !== undefined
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
      case 'suppliers':
        data = (await fetchSuppliers({
          status: filters.status || undefined,
          page: page.value,
          page_size: PAGE_SIZE,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'orders':
        data = (await fetchPurchaseOrders({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'receipts':
        data = (await fetchPurchaseReceipts({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'returns':
        data = (await fetchPurchaseReturns({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'manualStockIn': {
        const manualStatus = filters.status === 'draft' || filters.status === 'confirmed' ? filters.status : undefined
        data = (await fetchManualStockIns({
          status: manualStatus,
          warehouse_id: positiveInt(filters.warehouseId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      }
      case 'payments':
        data = (await fetchSupplierPayments({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'settlements':
        data = (await fetchSupplierSettlements({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      default:
        data = (await fetchSupplierReconciliation({
          supplier_id: positiveInt(filters.supplierId),
          ...paged,
        })) as unknown as { items: Row[]; page: { total: number } }
    }
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describePurchaseError(caught)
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
  filters.supplierId = ''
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

async function run(action: () => Promise<unknown>, successText: string): Promise<unknown> {
  try {
    const result = await action()
    ElMessage.success(successText)
    await load()
    return result
  } catch (caught) {
    const failure = describePurchaseError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
    return null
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
    const failure = describePurchaseError(caught)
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
  try {
    let record: Row
    switch (activeTab.value) {
      case 'orders':
        record = (await fetchPurchaseOrderDetail(rowText(row, 'po_no'))) as unknown as Row
        detailItems.value = (record.items as Row[] | undefined) ?? []
        break
      case 'receipts':
        record = (await fetchPurchaseReceiptDetail(rowText(row, 'receipt_no'))) as unknown as Row
        detailItems.value = (record.items as Row[] | undefined) ?? []
        break
      case 'returns':
        record = (await fetchPurchaseReturnDetail(rowText(row, 'return_no'))) as unknown as Row
        detailItems.value = (record.items as Row[] | undefined) ?? []
        break
      case 'manualStockIn':
        record = (await fetchManualStockIn(rowText(row, 'doc_no'))) as unknown as Row
        detailItems.value = (record.items as Row[] | undefined) ?? []
        break
      default:
        record = row
    }
    detail.value = record
  } catch (caught) {
    ElMessage.warning(describePurchaseError(caught).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

async function openLedger(row: Row): Promise<void> {
  ledgerSupplier.value = row
  ledgerVisible.value = true
  ledgerLoading.value = true
  ledgerRows.value = []
  try {
    const data = await fetchSupplierLedger(Number(row.supplier_id), { page: 1, page_size: 50 })
    ledgerRows.value = data.items as unknown as Row[]
  } catch (caught) {
    ElMessage.warning(describePurchaseError(caught).message)
    ledgerVisible.value = false
  } finally {
    ledgerLoading.value = false
  }
}

async function exportReconciliation(): Promise<void> {
  exporting.value = true
  try {
    // B5 第二批：统一导出入口——创建异步任务，到「数据 → 导出任务」页签下载
    const job = await createExportJob(
      {
        export_type: 'reconciliation_suppliers',
        filters: { supplier_id: positiveInt(filters.supplierId) },
      },
      newIdempotencyKey('export-supplier-reconciliation'),
    )
    ElMessage.success(`导出任务已创建：${job.job_no}，请到「数据 → 导出任务」页签下载`)
  } catch (caught) {
    ElMessage.warning(describePurchaseError(caught).message)
  } finally {
    exporting.value = false
  }
}

// ---- 供应商

function openSupplier(row?: Row): void {
  supplierForm.id = row ? Number(row.id) : 0
  supplierForm.code = row ? rowText(row, 'code') : ''
  supplierForm.name = row ? rowText(row, 'name') : ''
  supplierForm.contactName = row && row.contact_name ? String(row.contact_name) : ''
  supplierForm.phone = row && row.phone ? String(row.phone) : ''
  supplierForm.address = row && row.address ? String(row.address) : ''
  supplierForm.note = row && row.note ? String(row.note) : ''
  supplierVisible.value = true
}

async function submitSupplier(): Promise<void> {
  try {
    const name = requireText(supplierForm.name, '供应商名称')
    if (supplierForm.id > 0) {
      const id = supplierForm.id
      await submitDialog(
        () =>
          updateSupplier(id, {
            name,
            contact_name: supplierForm.contactName,
            phone: supplierForm.phone,
            address: supplierForm.address,
            note: supplierForm.note,
          }),
        '供应商已更新',
        () => {
          supplierVisible.value = false
        },
      )
      return
    }
    const code = requireText(supplierForm.code, '供应商编码')
    await submitDialog(
      () =>
        createSupplier({
          code,
          name,
          contact_name: supplierForm.contactName,
          phone: supplierForm.phone,
          address: supplierForm.address,
          note: supplierForm.note,
        }),
      '供应商已创建',
      () => {
        supplierVisible.value = false
      },
    )
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
  }
}

function toggleSupplierStatus(row: Row): void {
  const next = rowStatus(row) === 'active' ? 'disabled' : 'active'
  void run(() => setSupplierStatus(Number(row.id), next), next === 'active' ? '已启用' : '已停用')
}

// ---- 采购单

function openOrder(): void {
  orderForm.supplierId = filters.supplierId
  orderForm.warehouseId = filters.warehouseId
  orderForm.businessDate = ''
  orderForm.remark = ''
  orderLines.value = [newLine()]
  orderVisible.value = true
}

function addOrderLine(): void {
  orderLines.value = [...orderLines.value, newLine()]
}

function removeOrderLine(index: number): void {
  orderLines.value = orderLines.value.filter((_, position) => position !== index)
}

async function submitOrder(): Promise<void> {
  let body: CreatePurchaseOrderBody
  try {
    if (orderLines.value.length === 0) throw new Error('至少需要一行商品')
    body = {
      supplier_id: requireInt(orderForm.supplierId, '供应商 id'),
      warehouse_id: requireInt(orderForm.warehouseId, '仓库 id'),
      business_date: orderForm.businessDate.trim() || undefined,
      remark: orderForm.remark,
      items: orderLines.value.map((line) => ({
        sku_code: requireText(line.first, '商品编码'),
        unit_name: requireText(line.second, '采购单位'),
        qty_ordered: requireInt(line.third, '采购数量'),
        unit_price_cent: requireYuan(line.fourth, '采购单价'),
      })),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createPurchaseOrder(body, newIdempotencyKey('po-create')),
    '采购单已创建',
    () => {
      orderVisible.value = false
    },
  )
}

function openClose(row: Row): void {
  closeForm.poNo = rowText(row, 'po_no')
  closeForm.reason = ''
  closeVisible.value = true
}

async function submitClose(): Promise<void> {
  let reason: string
  try {
    reason = requireText(closeForm.reason, '关闭原因')
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const poNo = closeForm.poNo
  await submitDialog(
    () => closePurchaseOrder(poNo, reason, newIdempotencyKey('po-close')),
    '采购单已关闭剩余',
    () => {
      closeVisible.value = false
    },
  )
}

// ---- 入库单

async function openReceipt(row?: Row): Promise<void> {
  receiptForm.poNo = row ? rowText(row, 'po_no') : ''
  receiptForm.businessDate = ''
  receiptForm.remark = ''
  receiptLines.value = [newLine()]
  receiptVisible.value = true
  if (!row) return
  // 从采购单带入还有剩余可收的明细（`open_base`），减少手抄 id。
  try {
    const order = await fetchPurchaseOrderDetail(rowText(row, 'po_no'))
    const open = order.items.filter((item) => item.open_base > 0)
    if (open.length > 0) {
      receiptLines.value = open.map((item) => newLine(String(item.id), String(item.open_base)))
    }
  } catch {
    // 详情取不到就退回手填，不阻断建单。
  }
}

function addReceiptLine(): void {
  receiptLines.value = [...receiptLines.value, newLine()]
}

function removeReceiptLine(index: number): void {
  receiptLines.value = receiptLines.value.filter((_, position) => position !== index)
}

async function submitReceipt(): Promise<void> {
  let body: CreatePurchaseReceiptBody
  try {
    if (receiptLines.value.length === 0) throw new Error('至少需要一行明细')
    body = {
      po_no: requireText(receiptForm.poNo, '采购单号'),
      business_date: receiptForm.businessDate.trim() || undefined,
      remark: receiptForm.remark,
      items: receiptLines.value.map((line) => ({
        po_item_id: requireInt(line.first, '采购明细 id'),
        qty_base: requireInt(line.second, '入库数量（基础单位）'),
      })),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createPurchaseReceipt(body, newIdempotencyKey('rk-create')),
    '入库单已创建',
    () => {
      receiptVisible.value = false
    },
  )
}

// ---- 退货单

async function openReturn(row?: Row): Promise<void> {
  returnForm.receiptNo = row ? rowText(row, 'receipt_no') : ''
  returnForm.businessDate = ''
  returnForm.reason = ''
  returnForm.evidenceFileId = ''
  returnLines.value = [newLine()]
  returnVisible.value = true
  if (!row) return
  try {
    const receipt = await fetchPurchaseReceiptDetail(rowText(row, 'receipt_no'))
    const open = receipt.items.filter((item) => item.returnable_base > 0)
    if (open.length > 0) {
      returnLines.value = open.map((item) => newLine(String(item.id), String(item.returnable_base)))
    }
  } catch {
    // 详情取不到就退回手填。
  }
}

function addReturnLine(): void {
  returnLines.value = [...returnLines.value, newLine()]
}

function removeReturnLine(index: number): void {
  returnLines.value = returnLines.value.filter((_, position) => position !== index)
}

async function submitReturn(): Promise<void> {
  let body: CreatePurchaseReturnBody
  try {
    if (returnLines.value.length === 0) throw new Error('至少需要一行明细')
    const evidence = returnForm.evidenceFileId.trim()
    body = {
      receipt_no: requireText(returnForm.receiptNo, '入库单号'),
      business_date: returnForm.businessDate.trim() || undefined,
      reason: requireText(returnForm.reason, '退货原因'),
      evidence_file_id: evidence ? requireInt(evidence, '退货证据附件 id') : null,
      items: returnLines.value.map((line) => ({
        receipt_item_id: requireInt(line.first, '入库明细 id'),
        qty_base: requireInt(line.second, '退货数量（基础单位）'),
      })),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createPurchaseReturn(body, newIdempotencyKey('th-create')),
    '退货单已创建',
    () => {
      returnVisible.value = false
    },
  )
}

// ---- 付款 / 收回退款

function openPayment(): void {
  paymentForm.supplierId = filters.supplierId
  paymentForm.kind = 'payment'
  paymentForm.amountYuan = ''
  paymentForm.businessDate = ''
  paymentForm.method = 'bank'
  paymentForm.voucherFileId = ''
  paymentForm.note = ''
  paymentVisible.value = true
}

async function submitPayment(): Promise<void> {
  let body: CreateSupplierPaymentBody
  try {
    const voucher = paymentForm.voucherFileId.trim()
    body = {
      supplier_id: requireInt(paymentForm.supplierId, '供应商 id'),
      kind: paymentForm.kind === 'supplier_refund' ? 'supplier_refund' : 'payment',
      amount_cent: requireYuan(paymentForm.amountYuan, '金额'),
      business_date: paymentForm.businessDate.trim() || undefined,
      method:
        paymentForm.method === 'cash' || paymentForm.method === 'offset'
          ? paymentForm.method
          : 'bank',
      voucher_file_id: voucher ? requireInt(voucher, '付款凭证附件 id') : null,
      note: paymentForm.note,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createSupplierPayment(body, newIdempotencyKey('fk-create')),
    '付款单已登记',
    () => {
      paymentVisible.value = false
    },
  )
}

async function confirmPayment(row: Row): Promise<void> {
  const result = (await run(
    () => confirmSupplierPayment(rowText(row, 'payment_no'), newIdempotencyKey('fk-confirm')),
    '付款已确认',
  )) as Row | null
  if (!result) return
  if (result.overpaid === true) ElMessage.warning('确认后应付余额为负（预付），已按超付记账并留审计')
  if (result.duplicate_suspect === true) ElMessage.warning('存在同供应商同金额同业务日的已确认付款，请人工核实')
}

// ---- 对账单

function openSettlement(): void {
  settlementForm.supplierId = filters.supplierId
  settlementForm.periodStart = ''
  settlementForm.periodEnd = ''
  settlementForm.expectedClosingYuan = ''
  settlementVisible.value = true
}

async function submitSettlement(): Promise<void> {
  let body: CreateSupplierSettlementBody
  try {
    const expected = settlementForm.expectedClosingYuan.trim()
    body = {
      supplier_id: requireInt(settlementForm.supplierId, '供应商 id'),
      period_start: requireText(settlementForm.periodStart, '期间起'),
      period_end: requireText(settlementForm.periodEnd, '期间止'),
      expected_closing_cent: expected ? requireYuan(expected, '预期期末余额') : null,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  await submitDialog(
    () => createSupplierSettlement(body, newIdempotencyKey('ss-create')),
    '对账单已生成',
    () => {
      settlementVisible.value = false
    },
  )
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader
      title="采购与结算"
      description="采购单、入库单、退货单、供应商付款、对账单、供应商档案与往来对账"
    />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">{{ TAB_TITLES[activeTab] }}</span>
        <span class="blockhead__hint">{{ BLOCK_HINT }}</span>
      </div>

      <el-form :model="filters" inline class="card-toolbar">
        <!-- P1-7：手工入库接口无 supplier_id 参数，隐藏供应商 id 筛选（与仓库 id 同款 v-if 口径） -->
        <el-form-item
          v-if="activeTab !== 'manualStockIn'"
          label="供应商 id"
        >
          <el-input v-model="filters.supplierId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item v-if="activeTab !== 'settlements' && activeTab !== 'suppliers' && activeTab !== 'payments' && activeTab !== 'reconciliation'" label="仓库 id">
          <el-input v-model="filters.warehouseId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item v-if="activeTab !== 'reconciliation'" label="状态">
          <el-input v-model="filters.status" clearable placeholder="如 draft" style="width: 150px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
          <el-button
            v-if="activeTab === 'orders' && canManage()"
            type="success"
            data-test="open-order"
            @click="openOrder"
          >
            新建采购单
          </el-button>
          <el-button
            v-if="activeTab === 'receipts' && canManage()"
            type="success"
            data-test="open-receipt"
            @click="openReceipt()"
          >
            新建入库单
          </el-button>
          <el-button
            v-if="activeTab === 'returns' && canManage()"
            type="success"
            data-test="open-return"
            @click="openReturn()"
          >
            新建退货单
          </el-button>
          <el-button
            v-if="activeTab === 'manualStockIn' && canOperateStock()"
            type="success"
            data-test="open-manual-create"
            @click="openManualCreate()"
          >
            新建手工入库单
          </el-button>
          <el-button
            v-if="activeTab === 'payments' && canPay()"
            type="success"
            data-test="open-payment"
            @click="openPayment"
          >
            登记付款/收回退款
          </el-button>
          <el-button
            v-if="activeTab === 'settlements' && canReconcile()"
            type="success"
            data-test="open-settlement"
            @click="openSettlement"
          >
            生成对账单
          </el-button>
          <el-button
            v-if="activeTab === 'suppliers' && canManage()"
            type="success"
            data-test="open-supplier"
            @click="openSupplier()"
          >
            新建供应商
          </el-button>
          <el-button
            v-if="activeTab === 'reconciliation' && canExport() && canReconcile()"
            type="warning"
            :loading="exporting"
            data-test="export-reconciliation"
            @click="exportReconciliation"
          >
            导出往来对账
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
            <p>{{ purchaseEmptyText(activeTab) }}</p>
            <p class="el-empty__desc">试试调整筛选条件或清空筛选后查看全部单据</p>
          </template>
          <el-button type="primary" @click="resetFilters">清空筛选</el-button>
        </el-empty>
      </div>

      <template v-else>
        <el-table
 v-if="activeTab === 'orders'"
 :data="items" v-loading="loading"


 data-test="orders-table">
          <el-table-column label="采购单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'po_no') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'total_amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="待收量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'open_base') }}</span></template>
          </el-table-column>
          <el-table-column label="状态" min-width="110">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ purchaseOrderStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="280" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'submit_purchase', canManage(), PURCHASE_ORDER_ACTIONS)"
                link
                type="primary"
                size="small"
                data-test="submit-order"
                @click="
                  run(
                    () => submitPurchaseOrder(rowText(row, 'po_no'), newIdempotencyKey('po-submit')),
                    '已提交',
                  )
                "
              >
                提交
              </el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'receive_purchase', canManage(), PURCHASE_ORDER_ACTIONS)"
                link
                type="success"
                size="small"
                data-test="receive-order"
                @click="openReceipt(row)"
              >
                建入库单
              </el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'close_purchase', canManage(), PURCHASE_ORDER_ACTIONS)"
                link
                type="warning"
                size="small"
                data-test="close-order"
                @click="openClose(row)"
              >
                关闭剩余
              </el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'cancel_purchase', canManage(), PURCHASE_ORDER_ACTIONS)"
                link
                type="danger"
                size="small"
                data-test="cancel-order"
                @click="
                  run(
                    () => cancelPurchaseOrder(rowText(row, 'po_no'), newIdempotencyKey('po-cancel')),
                    '采购单已取消',
                  )
                "
              >
                取消
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'receipts'"
 :data="items" v-loading="loading"


 data-test="receipts-table">
          <el-table-column label="入库单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'receipt_no') }}</template>
          </el-table-column>
          <el-table-column label="采购单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'po_no') }}</template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="数量（基础单位）" min-width="140" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'total_qty_base') }}</span></template>
          </el-table-column>
          <el-table-column label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'total_amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="220" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'receive_purchase', canManage(), PURCHASE_RECEIPT_ACTIONS)"
                link
                type="primary"
                size="small"
                data-test="confirm-receipt"
                @click="
                  run(
                    () =>
                      confirmPurchaseReceipt(
                        rowText(row, 'receipt_no'),
                        newIdempotencyKey('rk-confirm'),
                      ),
                    '入库已确认',
                  )
                "
              >
                确认入库
              </el-button>
              <el-button
                v-if="rowStatus(row) === 'confirmed' && canManage()"
                link
                type="success"
                size="small"
                data-test="return-from-receipt"
                @click="openReturn(row)"
              >
                建退货单
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'returns'"
 :data="items" v-loading="loading"


 data-test="returns-table">
          <el-table-column label="退货单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'return_no') }}</template>
          </el-table-column>
          <el-table-column label="入库单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'receipt_no') }}</template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="退货量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'total_qty_base') }}</span></template>
          </el-table-column>
          <el-table-column label="退货金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'total_amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="退货成本" min-width="140" align="right">
            <template #default="{ row }">
              <span class="num">{{ rowHasCost(row) ? rowDecimalText(row, 'total_cost_value') : '—' }}</span>
            </template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="价差" min-width="110" align="right">
            <template #default="{ row }">
              <span class="num">{{
                rowCent(row, 'price_diff_cent') === null ? '—' : money(rowCent(row, 'price_diff_cent'))
              }}</span>
            </template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'return_purchase', canManage(), PURCHASE_RETURN_ACTIONS)"
                link
                type="primary"
                size="small"
                data-test="confirm-return"
                @click="
                  run(
                    () =>
                      confirmPurchaseReturn(
                        rowText(row, 'return_no'),
                        newIdempotencyKey('th-confirm'),
                      ),
                    '退货已确认',
                  )
                "
              >
                确认退货
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <!-- B5 手工入库（S13/0028）：成本列双条件缺一展示「—」 -->
        <el-table
 v-else-if="activeTab === 'manualStockIn'"
 :data="items" v-loading="loading"
 data-test="manual-stock-in-table">
          <el-table-column label="入库单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'doc_no') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="数量（基础单位）" min-width="130" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'total_qty_base') }}</span></template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="成本合计" min-width="130" align="right">
            <template #default="{ row }">
              <span class="num">{{ rowCent(row, 'total_cost_cent') === null ? '—' : money(rowCent(row, 'total_cost_cent')) }}</span>
            </template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="备注" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'remark') }}</template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-manual" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="rowStatus(row) === 'draft' && canOperateStock()"
                link
                type="primary"
                size="small"
                data-test="confirm-manual"
                :loading="confirmManualBusy"
                @click="confirmManual(row)"
              >
                确认过账
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'payments'"
 :data="items" v-loading="loading"


 data-test="payments-table">
          <el-table-column label="付款单号" min-width="170">
            <template #default="{ row }">{{ rowText(row, 'payment_no') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="类型" min-width="100">
            <template #default="{ row }">{{ paymentKindLabel(rowText(row, 'kind')) }}</template>
          </el-table-column>
          <el-table-column label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="方式" min-width="100">
            <template #default="{ row }">{{ paymentMethodLabel(rowText(row, 'method')) }}</template>
          </el-table-column>
          <el-table-column label="凭证" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'voucher_file_id') }}</template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="150" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="actionAllowedForRow(row, 'pay_supplier', canPay(), SUPPLIER_PAYMENT_ACTIONS)"
                link
                type="primary"
                size="small"
                data-test="confirm-payment"
                @click="confirmPayment(row)"
              >
                确认
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'settlements'"
 :data="items" v-loading="loading"


 data-test="settlements-table">
          <el-table-column label="对账单 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'id') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="期间" min-width="220">
            <template #default="{ row }">
              {{ rowText(row, 'period_start') }} ~ {{ rowText(row, 'period_end') }}
            </template>
          </el-table-column>
          <el-table-column label="期初" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'opening_balance_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="入库" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'receipt_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="退货" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'return_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="付款" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'payment_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="期末" min-width="120" align="right">
            <template #default="{ row }">
              <strong class="num">{{ money(rowCent(row, 'closing_balance_cent')) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="220" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="settlementActionEnabled(rowActions(row), 'confirm_settlement', canReconcile())"
                link
                type="primary"
                size="small"
                data-test="confirm-settlement"
                @click="
                  run(
                    () =>
                      confirmSupplierSettlement(Number(row.id), newIdempotencyKey('ss-confirm')),
                    '对账单已确认',
                  )
                "
              >
                确认
              </el-button>
              <el-button
                v-if="settlementActionEnabled(rowActions(row), 'void_settlement', canReconcile())"
                link
                type="danger"
                size="small"
                data-test="void-settlement"
                @click="
                  run(
                    () => voidSupplierSettlement(Number(row.id), newIdempotencyKey('ss-void')),
                    '对账单已作废',
                  )
                "
              >
                作废
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table
 v-else-if="activeTab === 'suppliers'"
 :data="items" v-loading="loading"


 data-test="suppliers-table">
          <el-table-column label="编码" min-width="140">
            <template #default="{ row }">{{ rowText(row, 'code') }}</template>
          </el-table-column>
          <el-table-column label="名称" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'name') }}</template>
          </el-table-column>
          <el-table-column label="联系人" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'contact_name') }}</template>
          </el-table-column>
          <el-table-column label="电话" min-width="140">
            <template #default="{ row }">{{ rowText(row, 'phone') }}</template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ supplierStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="canManage()"
                link
                type="primary"
                size="small"
                data-test="edit-supplier"
                @click="openSupplier(row)"
              >
                编辑
              </el-button>
              <el-button
                v-if="canManage()"
                link
                type="warning"
                size="small"
                data-test="toggle-supplier"
                @click="toggleSupplierStatus(row)"
              >
                {{ rowStatus(row) === 'active' ? '停用' : '启用' }}
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" v-loading="loading" data-test="reconciliation-table">
          <el-table-column label="供应商 id" min-width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="编码" min-width="140">
            <template #default="{ row }">{{ rowText(row, 'code') }}</template>
          </el-table-column>
          <el-table-column label="名称" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'name') }}</template>
          </el-table-column>
          <el-table-column label="应付余额" min-width="130" align="right">
            <template #default="{ row }">
              <strong class="num">{{ money(rowCent(row, 'balance_cent')) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="入库" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'receipt_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="退货" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'return_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="付款" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'payment_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="收回退款" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'supplier_refund_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-ledger" @click="openLedger(row)">
                往来明细
              </el-button>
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

    <!-- 详情抽屉 -->
    <el-drawer v-model="detailVisible" title="单据详情" size="720px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small">
          <template v-if="detailTab === 'orders'">
            <el-descriptions-item label="采购单号">{{ rowText(detail, 'po_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">
              {{ purchaseOrderStatusLabel(rowStatus(detail)) }}
            </el-descriptions-item>
            <el-descriptions-item label="供应商 id">{{ rowNumber(detail, 'supplier_id') }}</el-descriptions-item>
            <el-descriptions-item label="仓库 id">{{ rowNumber(detail, 'warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="业务日">{{ rowText(detail, 'business_date') }}</el-descriptions-item>
            <el-descriptions-item label="金额">{{ money(rowCent(detail, 'total_amount_cent')) }}</el-descriptions-item>
            <el-descriptions-item label="已收 / 待收">
              {{ rowNumber(detail, 'received_base') }} / {{ rowNumber(detail, 'open_base') }}
            </el-descriptions-item>
            <el-descriptions-item label="关闭原因">{{ rowText(detail, 'close_reason') }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'remark') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'receipts'">
            <el-descriptions-item label="入库单号">{{ rowText(detail, 'receipt_no') }}</el-descriptions-item>
            <el-descriptions-item label="采购单号">{{ rowText(detail, 'po_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ docStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="业务日">{{ rowText(detail, 'business_date') }}</el-descriptions-item>
            <el-descriptions-item label="数量（基础单位）">{{ rowNumber(detail, 'total_qty_base') }}</el-descriptions-item>
            <el-descriptions-item label="金额">{{ money(rowCent(detail, 'total_amount_cent')) }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'remark') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'returns'">
            <el-descriptions-item label="退货单号">{{ rowText(detail, 'return_no') }}</el-descriptions-item>
            <el-descriptions-item label="入库单号">{{ rowText(detail, 'receipt_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ docStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="原因">{{ rowText(detail, 'reason') }}</el-descriptions-item>
            <el-descriptions-item label="退货量">{{ rowNumber(detail, 'total_qty_base') }}</el-descriptions-item>
            <el-descriptions-item label="退货金额">{{ money(rowCent(detail, 'total_amount_cent')) }}</el-descriptions-item>
            <el-descriptions-item v-if="costVisible()" label="退货成本">
              {{ rowDecimalText(detail, 'total_cost_value') }}
            </el-descriptions-item>
            <el-descriptions-item v-if="costVisible()" label="价差">
              {{ rowCent(detail, 'price_diff_cent') === null ? '—' : money(rowCent(detail, 'price_diff_cent')) }}
            </el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'manualStockIn'">
            <el-descriptions-item label="入库单号">{{ rowText(detail, 'doc_no') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ docStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="仓库 id">{{ rowNumber(detail, 'warehouse_id') }}</el-descriptions-item>
            <el-descriptions-item label="业务日">{{ rowText(detail, 'business_date') }}</el-descriptions-item>
            <el-descriptions-item label="数量（基础单位）">{{ rowNumber(detail, 'total_qty_base') }}</el-descriptions-item>
            <el-descriptions-item v-if="costVisible()" label="成本合计">
              {{ rowCent(detail, 'total_cost_cent') === null ? '—' : money(rowCent(detail, 'total_cost_cent')) }}
            </el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'remark') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'payments'">
            <el-descriptions-item label="付款单号">{{ rowText(detail, 'payment_no') }}</el-descriptions-item>
            <el-descriptions-item label="类型">{{ paymentKindLabel(rowText(detail, 'kind')) }}</el-descriptions-item>
            <el-descriptions-item label="金额">{{ money(rowCent(detail, 'amount_cent')) }}</el-descriptions-item>
            <el-descriptions-item label="方式">{{ paymentMethodLabel(rowText(detail, 'method')) }}</el-descriptions-item>
            <el-descriptions-item label="凭证附件 id">{{ rowNumber(detail, 'voucher_file_id') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ docStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'note') }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'settlements'">
            <el-descriptions-item label="对账单 id">{{ rowNumber(detail, 'id') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ docStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="期间">
              {{ rowText(detail, 'period_start') }} ~ {{ rowText(detail, 'period_end') }}
            </el-descriptions-item>
            <el-descriptions-item label="期末">{{ money(rowCent(detail, 'closing_balance_cent')) }}</el-descriptions-item>
            <el-descriptions-item label="调整">{{ money(rowCent(detail, 'adjustment_cent')) }}</el-descriptions-item>
            <el-descriptions-item label="收回退款">{{ money(rowCent(detail, 'supplier_refund_cent')) }}</el-descriptions-item>
          </template>
          <template v-else-if="detailTab === 'suppliers'">
            <el-descriptions-item label="编码">{{ rowText(detail, 'code') }}</el-descriptions-item>
            <el-descriptions-item label="名称">{{ rowText(detail, 'name') }}</el-descriptions-item>
            <el-descriptions-item label="联系人">{{ rowText(detail, 'contact_name') }}</el-descriptions-item>
            <el-descriptions-item label="电话">{{ rowText(detail, 'phone') }}</el-descriptions-item>
            <el-descriptions-item label="状态">{{ supplierStatusLabel(rowStatus(detail)) }}</el-descriptions-item>
            <el-descriptions-item label="地址" :span="2">{{ rowText(detail, 'address') }}</el-descriptions-item>
            <el-descriptions-item label="备注" :span="2">{{ rowText(detail, 'note') }}</el-descriptions-item>
          </template>
        </el-descriptions>

        <el-table
 v-if="detailItems.length> 0"
 :data="detailItems"

 size="small"
 class="detail-items"
 data-test="detail-items">
          <el-table-column label="明细 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'id') }}</template>
          </el-table-column>
          <el-table-column label="规格 id" min-width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'orders'" label="采购量" min-width="100" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty_ordered') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'orders'" label="单价" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'unit_price_cent')) }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'orders'" label="待收" min-width="90" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'open_base') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab !== 'orders'" label="数量（基础单位）" min-width="140" align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'qty_base') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab !== 'orders'" label="金额" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column
 v-if="detailTab === 'receipts'"
 label="可退量"
 min-width="90"
 align="right">
            <template #default="{ row }"><span class="num">{{ rowNumber(row, 'returnable_base') }}</span></template>
          </el-table-column>
          <el-table-column v-if="detailTab === 'returns' && costVisible()" label="成本" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ rowDecimalText(row, 'cost_value') }}</span></template>
          </el-table-column>
        </el-table>
      </template>
    </el-drawer>

    <!-- 往来明细抽屉 -->
    <el-drawer v-model="ledgerVisible" title="供应商往来明细" size="720px">
      <TableSkeleton v-if="ledgerLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else>
        <el-alert
          v-if="ledgerSupplier"
          type="info"
          :closable="false"
          show-icon
          :title="`${rowText(ledgerSupplier, 'name')}（应付余额 ${money(rowCent(ledgerSupplier, 'balance_cent'))}）`"
        />
        <el-table :data="ledgerRows" size="small" class="detail-items" data-test="ledger-table">
          <el-table-column label="业务日" min-width="120">
            <template #default="{ row }">{{ rowText(row, 'entry_date') }}</template>
          </el-table-column>
          <el-table-column label="类型" min-width="110">
            <template #default="{ row }">{{ ledgerKindLabel(rowText(row, 'kind')) }}</template>
          </el-table-column>
          <el-table-column label="金额" min-width="120" align="right">
            <template #default="{ row }"><span class="num">{{ money(rowCent(row, 'amount_cent')) }}</span></template>
          </el-table-column>
          <el-table-column label="来源单号" min-width="150">
            <template #default="{ row }">{{ rowText(row, 'source_no') }}</template>
          </el-table-column>
          <el-table-column label="备注" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'note') }}</template>
          </el-table-column>
        </el-table>
      </template>
    </el-drawer>

    <!-- 供应商 -->
    <el-dialog v-model="supplierVisible" :title="supplierForm.id > 0 ? '编辑供应商' : '新建供应商'" width="520px">
      <el-form :model="supplierForm" label-width="110px">
        <el-form-item label="编码">
          <el-input v-model="supplierForm.code" :disabled="supplierForm.id > 0" data-test="supplier-code" />
        </el-form-item>
        <el-form-item label="名称">
          <el-input v-model="supplierForm.name" data-test="supplier-name" />
        </el-form-item>
        <el-form-item label="联系人">
          <el-input v-model="supplierForm.contactName" />
        </el-form-item>
        <el-form-item label="电话">
          <el-input v-model="supplierForm.phone" />
        </el-form-item>
        <el-form-item label="地址">
          <el-input v-model="supplierForm.address" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="supplierForm.note" type="textarea" :rows="2" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="supplierVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-supplier" @click="submitSupplier">提交</el-button>
      </template>
    </el-dialog>

    <!-- 新建采购单 -->
    <el-dialog v-model="orderVisible" title="新建采购单" width="760px">
      <el-form :model="orderForm" label-width="110px">
        <el-form-item label="供应商 id">
          <el-input v-model="orderForm.supplierId" data-test="order-supplier" />
        </el-form-item>
        <el-form-item label="仓库 id">
          <el-input v-model="orderForm.warehouseId" data-test="order-warehouse" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="orderForm.businessDate" placeholder="YYYY-MM-DD（可空，取当天）" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="orderForm.remark" />
        </el-form-item>
      </el-form>
      <el-table :data="orderLines" size="small" data-test="order-lines">
        <el-table-column label="商品编码" min-width="130">
          <template #default="{ row }">
            <el-input v-model="row.first" placeholder="sku_code" data-test="order-line-sku" />
          </template>
        </el-table-column>
        <el-table-column label="采购单位" min-width="110">
          <template #default="{ row }">
            <el-input v-model="row.second" placeholder="如 箱" data-test="order-line-unit" />
          </template>
        </el-table-column>
        <el-table-column label="数量" min-width="100">
          <template #default="{ row }">
            <el-input v-model="row.third" placeholder="2" data-test="order-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="单价（元）" min-width="120">
          <template #default="{ row }">
            <el-input v-model="row.fourth" placeholder="120.00" data-test="order-line-price" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeOrderLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addOrderLine">添加一行</el-button>
      <template #footer>
        <el-button @click="orderVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-order" @click="submitOrder">创建</el-button>
      </template>
    </el-dialog>

    <!-- 关闭采购单剩余 -->
    <el-dialog v-model="closeVisible" title="关闭采购单剩余" width="460px">
      <el-form :model="closeForm" label-width="110px">
        <el-form-item label="采购单号">
          <el-input v-model="closeForm.poNo" disabled />
        </el-form-item>
        <el-form-item label="关闭原因">
          <el-input v-model="closeForm.reason" type="textarea" :rows="2" data-test="close-reason" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="closeVisible = false">取消</el-button>
        <el-button type="warning" data-test="submit-close" @click="submitClose">关闭剩余</el-button>
      </template>
    </el-dialog>

    <!-- 新建入库单 -->
    <el-dialog v-model="receiptVisible" title="新建入库单" width="640px">
      <el-form :model="receiptForm" label-width="110px">
        <el-form-item label="采购单号">
          <el-input v-model="receiptForm.poNo" data-test="receipt-po" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="receiptForm.businessDate" placeholder="YYYY-MM-DD（可空）" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="receiptForm.remark" />
        </el-form-item>
      </el-form>
      <el-table :data="receiptLines" size="small" data-test="receipt-lines">
        <el-table-column label="采购明细 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.first" placeholder="po_item_id" data-test="receipt-line-item" />
          </template>
        </el-table-column>
        <el-table-column label="入库量（基础单位）" min-width="160">
          <template #default="{ row }">
            <el-input v-model="row.second" data-test="receipt-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeReceiptLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addReceiptLine">添加一行</el-button>
      <template #footer>
        <el-button @click="receiptVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-receipt" @click="submitReceipt">创建</el-button>
      </template>
    </el-dialog>

    <!-- 新建退货单 -->
    <el-dialog v-model="returnVisible" title="新建退货单" width="640px">
      <el-form :model="returnForm" label-width="110px">
        <el-form-item label="入库单号">
          <el-input v-model="returnForm.receiptNo" data-test="return-receipt" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="returnForm.businessDate" placeholder="YYYY-MM-DD（可空）" />
        </el-form-item>
        <el-form-item label="退货原因">
          <el-input v-model="returnForm.reason" type="textarea" :rows="2" data-test="return-reason" />
        </el-form-item>
        <el-form-item label="证据附件">
          <AttachmentField v-model="returnForm.evidenceFileId" />
        </el-form-item>
      </el-form>
      <el-table :data="returnLines" size="small" data-test="return-lines">
        <el-table-column label="入库明细 id" min-width="140">
          <template #default="{ row }">
            <el-input v-model="row.first" placeholder="receipt_item_id" data-test="return-line-item" />
          </template>
        </el-table-column>
        <el-table-column label="退货量（基础单位）" min-width="160">
          <template #default="{ row }">
            <el-input v-model="row.second" data-test="return-line-qty" />
          </template>
        </el-table-column>
        <el-table-column label="操作" min-width="80">
          <template #default="{ $index }">
            <el-button link type="danger" size="small" @click="removeReturnLine($index)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-button class="add-line" size="small" @click="addReturnLine">添加一行</el-button>
      <template #footer>
        <el-button @click="returnVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-return" @click="submitReturn">创建</el-button>
      </template>
    </el-dialog>

    <!-- 登记付款 / 收回退款 -->
    <el-dialog v-model="paymentVisible" title="登记供应商付款 / 收回退款" width="520px">
      <el-form :model="paymentForm" label-width="110px">
        <el-form-item label="供应商 id">
          <el-input v-model="paymentForm.supplierId" data-test="payment-supplier" />
        </el-form-item>
        <el-form-item label="类型">
          <el-radio-group v-model="paymentForm.kind">
            <el-radio-button value="payment">付款</el-radio-button>
            <el-radio-button value="supplier_refund">收回退款</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="金额（元）">
          <el-input v-model="paymentForm.amountYuan" placeholder="如 1200.00" data-test="payment-amount" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="paymentForm.businessDate" placeholder="YYYY-MM-DD（可空）" />
        </el-form-item>
        <el-form-item label="方式">
          <el-radio-group v-model="paymentForm.method">
            <el-radio-button value="bank">银行转账</el-radio-button>
            <el-radio-button value="cash">现金</el-radio-button>
            <el-radio-button value="offset">抵扣</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="凭证附件">
          <AttachmentField v-model="paymentForm.voucherFileId" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="paymentForm.note" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="paymentVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-payment" @click="submitPayment">登记</el-button>
      </template>
    </el-dialog>

    <!-- 生成供应商对账单 -->
    <el-dialog v-model="settlementVisible" title="生成供应商对账单" width="460px">
      <el-form :model="settlementForm" label-width="130px">
        <el-form-item label="供应商 id">
          <el-input v-model="settlementForm.supplierId" data-test="settlement-supplier" />
        </el-form-item>
        <el-form-item label="期间起">
          <el-input v-model="settlementForm.periodStart" placeholder="YYYY-MM-DD" data-test="settlement-start" />
        </el-form-item>
        <el-form-item label="期间止">
          <el-input v-model="settlementForm.periodEnd" placeholder="YYYY-MM-DD" data-test="settlement-end" />
        </el-form-item>
        <el-form-item label="预期期末（元）">
          <el-input v-model="settlementForm.expectedClosingYuan" placeholder="可空；与台账不符 422" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="settlementVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-settlement" @click="submitSettlement">生成</el-button>
      </template>
    </el-dialog>

    <!-- B5 新建手工入库单（S13/0028；建单幂等键由前端每次提交新生成） -->
    <el-dialog v-model="manualVisible" title="新建手工入库单" width="720px">
      <el-form :model="manualForm" label-width="110px">
        <el-form-item label="仓库 id">
          <el-input v-model="manualForm.warehouseId" placeholder="目标仓库 id" data-test="manual-warehouse" />
        </el-form-item>
        <el-form-item label="业务日">
          <el-input v-model="manualForm.businessDate" placeholder="YYYY-MM-DD（可空）" data-test="manual-date" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="manualForm.remark" data-test="manual-remark" />
        </el-form-item>
        <el-form-item label="入库明细">
          <div class="manual-lines">
            <div v-for="line in manualLines" :key="line.key" class="manual-line">
              <el-input v-model="line.first" placeholder="规格单位 id" style="width: 170px" data-test="manual-sku-unit" />
              <el-input v-model="line.second" placeholder="基础数量" style="width: 130px" data-test="manual-qty" />
              <el-input v-model="line.third" placeholder="成本单价（元/基础单位）" style="width: 220px" data-test="manual-unit-cost" />
              <el-button link type="danger" size="small" data-test="manual-remove-line" @click="removeManualLine(line.key)">删除行</el-button>
            </div>
            <el-button link type="primary" size="small" class="add-line" data-test="manual-add-line" @click="addManualLine">增加一行</el-button>
          </div>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="manualVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-manual-create" :loading="manualSubmitting" @click="submitManualCreate">建单（草稿）</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.detail-items {
  margin-top: 12px;
}

.add-line {
  margin-top: 8px;
}

.manual-lines {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.manual-line {
  display: flex;
  gap: 8px;
  align-items: center;
}
</style>
