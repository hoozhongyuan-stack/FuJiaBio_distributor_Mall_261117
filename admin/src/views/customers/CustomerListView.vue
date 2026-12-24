<script setup lang="ts">
/**
 * 客户管理（PC 后台客户模块 · 客户管理）：
 * 列表（关键词/状态/等级筛选 + 分页）、详情（档案 + 地址 + 归属变更记录）、
 * 基础资料编辑、启用/停用、调整等级。写操作需 `customer.edit`，只读需 `customer.view`。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  fetchAdminCustomerDetail,
  fetchAdminCustomers,
  fetchCustomerPrices,
  fetchLevels,
  fetchSalesFollowUps,
  replaceCustomerPaymentMethods,
  setAdminCustomerLevel,
  setAdminCustomerStatus,
  transferAdminCustomer,
  updateAdminCustomer,
} from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type {
  AdminCustomerQuery,
  CustomerDetail,
  CustomerLevel,
  CustomerSummary,
  SalesFollowUp,
} from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { describeConflict } from '@/utils/errors'
import CustomerPricePanel from './CustomerPricePanel.vue'
import {
  ACCOUNT_STATUS_FILTERS,
  PAYMENT_METHOD_OPTIONS,
  accountActionable,
  accountStatusText,
  assignableLevels,
  batchOutcomeSummary,
  commonPaymentMethods,
  customerStatusTagType,
  describeCustomerActionError,
  fieldErrorsOf,
  formatDateTime,
  paymentMethodsText,
  positiveIdText,
  profileFormIssues,
  salespersonText,
  selectableForBulk,
} from './customers'

const PAGE_SIZE = 20
// 默认只列已通过客户：待审核/已驳回只在注册审核页处理，避免误出现启停/调等级操作。
const DEFAULT_STATUS = 'approved'

const filters = reactive({ keyword: '', status: DEFAULT_STATUS, levelId: '' as number | '' })
const page = ref(1)
const pageSize = ref(PAGE_SIZE)
const total = ref(0)
const items = ref<CustomerSummary[]>([])
const levels = ref<CustomerLevel[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const canEdit = () => hasPermission('customer.edit')
const canViewFollowUps = () => hasPermission('sales.edit')
const canViewPrices = () => hasPermission('price.view')

// 骨架列数与真实表列数对齐：勾选列/专属价列随权限显隐。
const skeletonColumns = computed(() => {
  const columns: { span: number; bar: number }[] = []
  if (canEdit()) columns.push({ span: 46, bar: 16 })
  columns.push(
    { span: 220, bar: 70 },
    { span: 110, bar: 60 },
    { span: 140, bar: 75 },
    { span: 110, bar: 55 },
  )
  if (canViewPrices()) columns.push({ span: 90, bar: 46 })
  columns.push(
    { span: 100, bar: 50 },
    { span: 140, bar: 70 },
    { span: 100, bar: 50 },
    { span: 220, bar: 65 },
  )
  return columns
})

// 专属价条数：既有 GET /prices 无列表批量端点，按客户 id 缓存 + 并发上限 4；
// 翻页/筛选时清空缓存；无 price.view 或列不可见时不发请求（已知限制登记在文档）。
const PRICE_COUNT_CONCURRENCY = 4
const priceCounts = ref<Record<number, number>>({})
const priceCountLoaded = ref<Set<number>>(new Set())
let priceCountSeq = 0

function priceCountOf(customerId: number): number {
  return priceCounts.value[customerId] ?? 0
}

function clearPriceCountCache(): void {
  priceCountSeq += 1
  priceCounts.value = {}
  priceCountLoaded.value = new Set()
}

function setPriceCount(customerId: number, count: number): void {
  priceCounts.value = { ...priceCounts.value, [customerId]: count }
  const next = new Set(priceCountLoaded.value)
  next.add(customerId)
  priceCountLoaded.value = next
}

async function loadPriceCounts(rows: CustomerSummary[]): Promise<void> {
  if (!canViewPrices()) {
    clearPriceCountCache()
    return
  }
  const pending = rows.filter((row) => !priceCountLoaded.value.has(row.customer_id))
  if (pending.length === 0) return
  const seq = priceCountSeq
  let cursor = 0
  const worker = async (): Promise<void> => {
    while (cursor < pending.length) {
      const row = pending[cursor]!
      cursor += 1
      try {
        const res = await fetchCustomerPrices(row.customer_id)
        if (seq !== priceCountSeq) return
        setPriceCount(row.customer_id, res.customer_prices.length)
      } catch {
        if (seq !== priceCountSeq) return
        setPriceCount(row.customer_id, 0)
      }
    }
  }
  await Promise.all(
    Array.from({ length: Math.min(PRICE_COUNT_CONCURRENCY, pending.length) }, () => worker()),
  )
}

function onPriceCountChanged(customerId: number, count: number): void {
  setPriceCount(customerId, count)
}

const selectedRows = ref<CustomerSummary[]>([])
const tableRef = ref<{ clearSelection?: () => void } | null>(null)

function onSelectionChange(rows: CustomerSummary[]): void {
  selectedRows.value = rows
}

function selectableCustomer(row: CustomerSummary): boolean {
  return accountActionable(row.status)
}

/** 空态主操作按有无筛选切换：有筛选给「清空筛选」，无筛选给「刷新」。 */
const hasActiveFilters = computed(
  () =>
    Boolean(filters.keyword.trim()) ||
    filters.levelId !== '' ||
    filters.status !== DEFAULT_STATUS,
)

// 详情
const detailVisible = ref(false)
const detailLoading = ref(false)
const detailTab = ref<'profile' | 'prices'>('profile')
const detail = ref<CustomerDetail | null>(null)

function onDetailTabChange(name: string | number): void {
  if (name === 'profile' || name === 'prices') {
    detailTab.value = name
    if (name === 'profile') ensureFollowUpsLoaded()
  }
}
const followUps = ref<SalesFollowUp[]>([])
const followUpsLoading = ref(false)
const followUpsError = ref('')
// 跟进记录按当前详情客户懒加载一次；从 prices 等非 profile 入口打开后切回档案时补拉。
const followUpsLoadedForId = ref<number | null>(null)

function ensureFollowUpsLoaded(): void {
  const current = detail.value
  if (!current || !canViewFollowUps()) return
  if (followUpsLoadedForId.value === current.customer_id) return
  followUpsLoadedForId.value = current.customer_id
  void loadFollowUps(current.customer_id)
}

async function loadFollowUps(customerId: number): Promise<void> {
  followUps.value = []
  followUpsError.value = ''
  if (!canViewFollowUps()) return
  followUpsLoading.value = true
  try {
    const res = await fetchSalesFollowUps({ customer_id: customerId, limit: 50 })
    followUps.value = res.items
  } catch (caught) {
    if (caught instanceof ApiError) {
      followUpsError.value =
        caught.status === 403
          ? '无 sales.edit 授权，无法查看跟进记录'
          : `${caught.message}（${caught.code}）`
      return
    }
    throw caught
  } finally {
    followUpsLoading.value = false
  }
}

// 编辑资料
const editVisible = ref(false)
const editSaving = ref(false)
const editTarget = ref<CustomerSummary | null>(null)
const editForm = reactive({
  companyName: '',
  storeShortName: '',
  groupName: '',
  contactName: '',
  phone: '',
})
const editFieldErrors = reactive<Record<string, string>>({})

// 调整等级（单个 / 批量）
const levelVisible = ref(false)
const levelSaving = ref(false)
const levelTargets = ref<CustomerSummary[]>([])
const levelChoice = ref<number | null>(null)
const levelError = ref('')

// 变更归属（单个 / 批量）
const transferVisible = ref(false)
const transferSaving = ref(false)
const transferTargets = ref<CustomerSummary[]>([])
const transferError = ref('')
const transferForm = reactive({ toSalespersonId: '', reason: '' })

// 设置支付方式（单个 / 批量）
const payMethodsVisible = ref(false)
const payMethodsSaving = ref(false)
const payMethodsTargets = ref<CustomerSummary[]>([])
const payMethodsChoice = ref<string[]>([])
const payMethodsError = ref('')

async function refreshDetailIfNeeded(targets: CustomerSummary[]): Promise<void> {
  if (!detailVisible.value || !detail.value) return
  const ids = new Set(targets.map((item) => item.customer_id))
  if (!ids.has(detail.value.customer_id)) return
  try {
    detail.value = await fetchAdminCustomerDetail(detail.value.customer_id)
  } catch {
    // 详情刷新失败不阻断列表操作结果
  }
}

function requireSelection(): CustomerSummary[] | null {
  if (selectedRows.value.length === 0) {
    ElMessage.warning('请先勾选客户')
    return null
  }
  return selectedRows.value
}

function clearErrors(target: Record<string, string>): void {
  for (const key of Object.keys(target)) delete target[key]
}

async function loadLevels(): Promise<void> {
  try {
    const res = await fetchLevels(false)
    levels.value = res.items
  } catch {
    levels.value = []
  }
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  selectedRows.value = []
  tableRef.value?.clearSelection?.()
  try {
    const query: AdminCustomerQuery = {
      keyword: filters.keyword.trim() || undefined,
      status: filters.status || undefined,
      level_id: filters.levelId === '' ? undefined : Number(filters.levelId),
      page: page.value,
      page_size: pageSize.value,
    }
    const res = await fetchAdminCustomers(query)
    items.value = res.items
    total.value = res.page.total
    void loadPriceCounts(res.items)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      items.value = []
      total.value = 0
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  clearPriceCountCache()
  await load()
}

async function reset(): Promise<void> {
  filters.keyword = ''
  filters.status = DEFAULT_STATUS
  filters.levelId = ''
  page.value = 1
  clearPriceCountCache()
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  clearPriceCountCache()
  await load()
}

async function changePageSize(next: number): Promise<void> {
  pageSize.value = next
  page.value = 1
  clearPriceCountCache()
  await load()
}

async function openDetail(row: CustomerSummary, tab: 'profile' | 'prices' = 'profile'): Promise<void> {
  detailVisible.value = true
  detailTab.value = tab
  detailLoading.value = true
  detail.value = null
  followUps.value = []
  followUpsError.value = ''
  followUpsLoadedForId.value = null
  try {
    detail.value = await fetchAdminCustomerDetail(row.customer_id)
    if (tab === 'profile') ensureFollowUpsLoaded()
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(describeCustomerActionError(caught))
      detailVisible.value = false
      return
    }
    throw caught
  } finally {
    detailLoading.value = false
  }
}

function openEdit(row: CustomerSummary): void {
  editTarget.value = row
  editForm.companyName = row.company_name
  editForm.storeShortName = row.store_short_name
  editForm.groupName = row.group_name
  editForm.contactName = row.contact_name
  editForm.phone = row.phone
  clearErrors(editFieldErrors)
  editVisible.value = true
}

async function submitEdit(): Promise<void> {
  if (!editTarget.value) return
  clearErrors(editFieldErrors)
  const issues = profileFormIssues({
    companyName: editForm.companyName,
    contactName: editForm.contactName,
    phone: editForm.phone,
  })
  for (const issue of issues) editFieldErrors[issue.field] = issue.reason
  if (issues.length > 0) return
  editSaving.value = true
  try {
    await updateAdminCustomer(editTarget.value.customer_id, {
      company_name: editForm.companyName.trim(),
      store_short_name: editForm.storeShortName.trim(),
      group_name: editForm.groupName.trim(),
      contact_name: editForm.contactName.trim(),
      phone: editForm.phone.trim(),
    })
    ElMessage.success('客户资料已更新')
    editVisible.value = false
    await load()
  } catch (caught) {
    const fields = fieldErrorsOf(caught)
    if (Object.keys(fields).length > 0) {
      Object.assign(editFieldErrors, fields)
      ElMessage.warning('请检查表单填写')
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(describeCustomerActionError(caught))
      return
    }
    throw caught
  } finally {
    editSaving.value = false
  }
}

function openLevelFor(targets: CustomerSummary[]): void {
  levelTargets.value = [...targets]
  levelChoice.value = null
  levelError.value = ''
  levelVisible.value = true
}

function openLevel(row: CustomerSummary): void {
  openLevelFor([row])
}

function openBatchLevel(): void {
  const targets = requireSelection()
  if (!targets) return
  openLevelFor(targets)
}

async function submitLevel(): Promise<void> {
  if (levelTargets.value.length === 0) return
  levelError.value = ''
  if (!levelChoice.value) {
    levelError.value = '请选择目标等级'
    return
  }
  levelSaving.value = true
  try {
    if (levelTargets.value.length === 1) {
      const target = levelTargets.value[0]!
      try {
        await setAdminCustomerLevel(target.customer_id, levelChoice.value)
        ElMessage.success('客户等级已调整')
        levelVisible.value = false
        await load()
      } catch (caught) {
        const conflict = describeConflict(caught)
        if (conflict) {
          levelError.value = conflict.message
          await load()
          return
        }
        const fields = fieldErrorsOf(caught)
        if (fields.level_id) {
          levelError.value = fields.level_id
          return
        }
        if (caught instanceof ApiError) {
          ElMessage.error(describeCustomerActionError(caught))
          return
        }
        levelError.value = caught instanceof Error ? caught.message : '请求失败，请稍后重试'
        ElMessage.error(levelError.value)
        await load()
        return
      }
      return
    }

    const outcomes: { label: string; ok: boolean; message?: string }[] = []
    for (const target of levelTargets.value) {
      try {
        await setAdminCustomerLevel(target.customer_id, levelChoice.value)
        outcomes.push({ label: target.company_name, ok: true })
      } catch (caught) {
        const conflict = describeConflict(caught)
        if (conflict) {
          outcomes.push({ label: target.company_name, ok: false, message: conflict.message })
        } else if (caught instanceof ApiError) {
          const field = fieldErrorsOf(caught).level_id
          outcomes.push({
            label: target.company_name,
            ok: false,
            message: field ?? describeCustomerActionError(caught),
          })
        } else {
          outcomes.push({
            label: target.company_name,
            ok: false,
            message: caught instanceof Error ? caught.message : '请求失败，请稍后重试',
          })
        }
      }
    }
    const summary = batchOutcomeSummary(outcomes)
    if (summary.failures.length > 0) {
      levelError.value = summary.text
      ElMessage.warning(summary.text)
      await load()
      return
    }
    ElMessage.success(`已为 ${summary.okCount} 个客户调整等级`)
    levelVisible.value = false
    await load()
  } finally {
    levelSaving.value = false
  }
}

// ---------------------------------------------------------------- 变更归属

function openTransferFor(targets: CustomerSummary[]): void {
  transferTargets.value = [...targets]
  transferForm.toSalespersonId =
    targets.length === 1 && targets[0]?.salesperson_id
      ? String(targets[0].salesperson_id)
      : ''
  transferForm.reason = ''
  transferError.value = ''
  transferVisible.value = true
}

function openTransfer(row: CustomerSummary): void {
  openTransferFor([row])
}

function openBatchTransfer(): void {
  const targets = requireSelection()
  if (!targets) return
  const actionable = targets.filter((row) => selectableForBulk(row.status))
  if (actionable.length === 0) {
    ElMessage.warning('停用客户不支持批量变更归属，请先启用或改选已通过客户')
    return
  }
  if (actionable.length < targets.length) {
    ElMessage.warning(
      `已忽略 ${targets.length - actionable.length} 个停用客户（批量变更归属仅支持已通过客户）`,
    )
  }
  openTransferFor(actionable)
}

async function submitTransfer(): Promise<void> {
  if (transferTargets.value.length === 0) return
  transferError.value = ''
  const targetId = positiveIdText(transferForm.toSalespersonId)
  if (targetId === null) {
    transferError.value = '目标业务员 id 必须为正整数'
    return
  }
  transferSaving.value = true
  const outcomes: { label: string; ok: boolean; message?: string }[] = []
  try {
    for (const target of transferTargets.value) {
      try {
        await transferAdminCustomer(target.customer_id, {
          to_salesperson_id: targetId,
          reason: transferForm.reason.trim(),
        })
        outcomes.push({ label: target.company_name, ok: true })
      } catch (caught) {
        const conflict = describeConflict(caught)
        if (conflict) {
          outcomes.push({ label: target.company_name, ok: false, message: conflict.message })
        } else if (caught instanceof ApiError) {
          const field = fieldErrorsOf(caught).to_salesperson_id
          outcomes.push({
            label: target.company_name,
            ok: false,
            message: field ?? describeCustomerActionError(caught),
          })
        } else {
          outcomes.push({
            label: target.company_name,
            ok: false,
            message: caught instanceof Error ? caught.message : '请求失败，请稍后重试',
          })
        }
      }
    }
    const summary = batchOutcomeSummary(outcomes)
    if (summary.failures.length > 0) {
      transferError.value = summary.text
      ElMessage.warning(summary.text)
      await load()
      await refreshDetailIfNeeded(transferTargets.value)
      return
    }
    ElMessage.success(`已变更 ${summary.okCount} 个客户归属`)
    transferVisible.value = false
    await load()
    await refreshDetailIfNeeded(transferTargets.value)
  } finally {
    transferSaving.value = false
  }
}

// ---------------------------------------------------------------- 支付方式

function openPaymentFor(targets: CustomerSummary[]): void {
  payMethodsTargets.value = [...targets]
  payMethodsChoice.value = commonPaymentMethods(targets)
  payMethodsError.value = ''
  payMethodsVisible.value = true
}

function openPayment(row: CustomerSummary): void {
  openPaymentFor([row])
}

function openBatchPayment(): void {
  const targets = requireSelection()
  if (!targets) return
  openPaymentFor(targets)
}

async function submitPaymentMethods(): Promise<void> {
  if (payMethodsTargets.value.length === 0) return
  payMethodsError.value = ''
  if (payMethodsChoice.value.length === 0) {
    payMethodsError.value = '至少选择一种支付方式'
    return
  }
  payMethodsSaving.value = true
  try {
    const result = await replaceCustomerPaymentMethods({
      customer_ids: payMethodsTargets.value.map((item) => item.customer_id),
      payment_methods: payMethodsChoice.value,
    })
    ElMessage.success(`已更新 ${result.affected} 个客户支付方式`)
    payMethodsVisible.value = false
    await load()
    await refreshDetailIfNeeded(payMethodsTargets.value)
  } catch (caught) {
    const conflict = describeConflict(caught)
    if (conflict) {
      payMethodsError.value = conflict.message
      await load()
      return
    }
    const fields = fieldErrorsOf(caught)
    if (fields.payment_methods) {
      payMethodsError.value = fields.payment_methods
      return
    }
    if (caught instanceof ApiError) {
      payMethodsError.value = describeCustomerActionError(caught)
      return
    }
    throw caught
  } finally {
    payMethodsSaving.value = false
  }
}

async function toggleStatus(row: CustomerSummary): Promise<void> {
  const next = row.status === 'approved' ? 'disabled' : 'approved'
  if (next === 'disabled') {
    try {
      await ElMessageBox.confirm(
        `确认停用客户「${row.company_name}」？停用后该客户不可看价与采购，可随时重新启用。`,
        '停用客户',
        { type: 'warning' },
      )
    } catch {
      return
    }
  }
  try {
    await setAdminCustomerStatus(row.customer_id, next)
    ElMessage.success(next === 'disabled' ? '客户已停用' : '客户已启用')
    await load()
  } catch (caught) {
    const conflict = describeConflict(caught)
    if (conflict) {
      ElMessage.warning(`${conflict.message}，已刷新列表`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(describeCustomerActionError(caught))
      return
    }
    throw caught
  }
}

onMounted(async () => {
  await Promise.all([loadLevels(), load()])
})
</script>

<template>
  <div class="customer-list-view">
    <PageHeader title="客户管理" description="客户列表、详情、基础资料与启停；本人客户范围自动收窄">
      <template #actions>
        <el-button :loading="loading" data-test="customers-refresh" @click="load">刷新</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">客户列表</span>
        <span class="blockhead__hint">
          数据范围由后端注入，条数见分页器
          <template v-if="canViewPrices()">
            ；专属价列展示当前页客户的专属价条数（仅作提示）
          </template>
        </span>
      </div>

      <el-form class="card-toolbar" inline @submit.prevent="search">
        <el-form-item label="关键词">
          <el-input
            v-model="filters.keyword"
            placeholder="公司 / 门店 / 分组 / 联系人 / 手机号"
            clearable
            style="width: 240px"
            data-test="customers-keyword"
          />
        </el-form-item>
        <el-form-item label="账号状态">
          <el-select
            v-model="filters.status"
            placeholder="全部状态"
            style="width: 130px"
            data-test="customers-status"
          >
            <el-option
              v-for="option in ACCOUNT_STATUS_FILTERS"
              :key="option.value"
              :label="option.label"
              :value="option.value"
            />
          </el-select>
        </el-form-item>
        <el-form-item label="客户等级">
          <el-select
            v-model="filters.levelId"
            clearable
            placeholder="全部等级"
            style="width: 150px"
            data-test="customers-level"
          >
            <el-option
              v-for="level in levels"
              :key="level.level_id"
              :label="level.name"
              :value="level.level_id"
            />
          </el-select>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" data-test="customers-search" @click="search">
            查询
          </el-button>
          <el-button data-test="customers-reset" @click="reset">重置</el-button>
        </el-form-item>
      </el-form>

      <div v-if="forbidden || error" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看客户列表（需要 customer.view 授权项）"
          data-test="customers-forbidden"
        />
        <el-alert
          v-else-if="error"
          type="error"
          :closable="false"
          show-icon
          :title="error.message"
          data-test="customers-error"
        >
          <div class="error-body">
            <span>{{ error.code }}</span>
            <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
          </div>
        </el-alert>
      </div>

      <TableSkeleton
        v-if="loading && items.length === 0 && !forbidden && !error"
        :rows="8"
        :columns="skeletonColumns"
      />

      <div v-else-if="!forbidden && !error && items.length === 0" class="card-pad">
        <el-empty data-test="customers-empty">
          <template #description>
            <template v-if="hasActiveFilters">
              <p>没有符合条件的客户</p>
              <p class="el-empty__desc">试试调整关键词、账号状态或客户等级</p>
            </template>
            <template v-else>
              <p>还没有已通过的客户</p>
              <p class="el-empty__desc">客户注册审核通过后会显示在这里</p>
            </template>
          </template>
          <el-button v-if="hasActiveFilters" type="primary" @click="reset">清空筛选条件</el-button>
          <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
        </el-empty>
      </div>

      <template v-else-if="!forbidden && !error">
        <div v-if="canEdit()" class="bulk-bar" data-test="customers-bulk-bar">
          <span class="bulk-hint">已选 {{ selectedRows.length }} 个客户</span>
          <el-button
            size="small"
            :disabled="selectedRows.length === 0"
            data-test="customers-batch-level"
            @click="openBatchLevel"
          >
            批量调整等级
          </el-button>
          <el-button
            size="small"
            :disabled="selectedRows.length === 0"
            data-test="customers-batch-transfer"
            @click="openBatchTransfer"
          >
            批量变更归属
          </el-button>
          <el-button
            size="small"
            :disabled="selectedRows.length === 0"
            data-test="customers-batch-payment"
            @click="openBatchPayment"
          >
            批量设置支付方式
          </el-button>
        </div>
        <el-table
          ref="tableRef"
          :data="items"
          v-loading="loading"
          row-key="customer_id"
          data-test="customers-table"
          @selection-change="onSelectionChange"
        >
          <el-table-column
            v-if="canEdit()"
            type="selection"
            width="46"
            :selectable="selectableCustomer"
          />
          <el-table-column label="客户名称" min-width="180">
            <template #default="{ row }">
              <div class="customer-name">
                <span class="customer-company">{{ row.company_name }}</span>
                <span v-if="row.store_short_name" class="customer-store">{{ row.store_short_name }}</span>
              </div>
            </template>
          </el-table-column>
          <el-table-column prop="contact_name" label="联系人" min-width="80" />
          <el-table-column prop="phone" label="手机号" min-width="120" />
          <el-table-column label="客户等级" min-width="100">
            <template #default="{ row }">
              <el-tag v-if="row.level_name" size="small">{{ row.level_name }}</el-tag>
              <span v-else class="muted">—</span>
            </template>
          </el-table-column>
          <el-table-column v-if="canViewPrices()" label="专属价" min-width="90" align="right">
            <template #default="{ row }">
              <el-button
                v-if="priceCountOf(row.customer_id) > 0"
                link
                type="primary"
                size="small"
                class="price-badge-btn"
                data-test="customer-price-badge"
                @click="openDetail(row, 'prices')"
              >
                <span class="price-badge num">{{ priceCountOf(row.customer_id) }}</span>
              </el-button>
              <span v-else class="muted" data-test="customer-price-none">—</span>
            </template>
          </el-table-column>
          <el-table-column label="所属业务员" min-width="90">
            <template #default="{ row }">{{ salespersonText(row) }}</template>
          </el-table-column>
          <el-table-column label="支付方式" min-width="150">
            <template #default="{ row }">
              <span class="nowrap">{{ paymentMethodsText(row.payment_methods) }}</span>
            </template>
          </el-table-column>
          <el-table-column label="账号状态" min-width="80">
            <template #default="{ row }">
              <el-tag size="small" :type="customerStatusTagType(row.status)">
                {{ accountStatusText(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="240" fixed="right">
            <template #default="{ row }">
              <div class="nowrap">
                <el-button link type="primary" size="small" data-test="customer-detail" @click="openDetail(row)">
                  详情
                </el-button>
                <el-button
                  v-if="canEdit()"
                  link
                  type="primary"
                  size="small"
                  data-test="customer-edit"
                  @click="openEdit(row)"
                >
                  编辑
                </el-button>
                <el-button
                  v-if="canEdit() && accountActionable(row.status)"
                  link
                  type="primary"
                  size="small"
                  data-test="customer-adjust-level"
                  @click="openLevel(row)"
                >
                  调整等级
                </el-button>
                <el-button
                  v-if="canEdit() && accountActionable(row.status)"
                  link
                  :type="row.status === 'approved' ? 'danger' : 'primary'"
                  size="small"
                  data-test="customer-toggle"
                  @click="toggleStatus(row)"
                >
                  {{ row.status === 'approved' ? '停用' : '启用' }}
                </el-button>
              </div>
            </template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <el-pagination
            :current-page="page"
            :page-size="pageSize"
            :page-sizes="[10, 20, 50]"
            :total="total"
            layout="total, sizes, prev, pager, next"
            @current-change="changePage"
            @size-change="changePageSize"
          />
        </div>
      </template>
    </el-card>

    <!-- 详情 -->
    <el-dialog v-model="detailVisible" title="客户详情" width="880px">
      <div v-loading="detailLoading" class="detail-body" data-test="customer-detail-dialog">
        <el-tabs
          :model-value="detailTab"
          class="detail-tabs"
          data-test="customer-detail-tabs"
          @tab-change="onDetailTabChange"
        >
          <el-tab-pane label="客户档案" name="profile">
            <span class="tab-panel-placeholder" aria-hidden="true">客户档案</span>
          </el-tab-pane>
          <el-tab-pane label="一客一价" name="prices">
            <span class="tab-panel-placeholder" aria-hidden="true">一客一价</span>
          </el-tab-pane>
        </el-tabs>
        <template v-if="detail">
          <template v-if="detailTab === 'profile'">
          <el-descriptions :column="2" border size="small">
            <el-descriptions-item label="客户编号">{{ detail.identity_code || `#${detail.customer_id}` }}</el-descriptions-item>
            <el-descriptions-item label="账号状态">
              <el-tag size="small" :type="customerStatusTagType(detail.status)">
                {{ accountStatusText(detail.status) }}
              </el-tag>
            </el-descriptions-item>
            <el-descriptions-item label="公司名称">{{ detail.company_name }}</el-descriptions-item>
            <el-descriptions-item label="门店简称">{{ detail.store_short_name || '—' }}</el-descriptions-item>
            <el-descriptions-item label="联系人">{{ detail.contact_name }}</el-descriptions-item>
            <el-descriptions-item label="手机号">{{ detail.phone }}</el-descriptions-item>
            <el-descriptions-item label="客户等级">{{ detail.level_name || '—' }}</el-descriptions-item>
            <el-descriptions-item label="公司分组">{{ detail.group_name || '—' }}</el-descriptions-item>
            <el-descriptions-item label="所属业务员">{{ salespersonText(detail) }}</el-descriptions-item>
            <el-descriptions-item label="支付方式">{{ paymentMethodsText(detail.payment_methods) }}</el-descriptions-item>
            <el-descriptions-item label="提交时间">{{ formatDateTime(detail.created_at) }}</el-descriptions-item>
            <el-descriptions-item label="审核时间">{{ formatDateTime(detail.reviewed_at) }}</el-descriptions-item>
            <el-descriptions-item label="审核人">{{ detail.reviewed_by_name || '—' }}</el-descriptions-item>
            <el-descriptions-item label="驳回原因">{{ detail.reject_reason || '—' }}</el-descriptions-item>
          </el-descriptions>

          <h4 class="detail-subtitle">收货地址</h4>
          <el-table :data="detail.addresses" size="small" data-test="customer-detail-addresses">
            <el-table-column label="收货人" min-width="90">
              <template #default="{ row }">{{ row.receiver }}</template>
            </el-table-column>
            <el-table-column label="手机号" min-width="120">
              <template #default="{ row }">{{ row.phone }}</template>
            </el-table-column>
            <el-table-column label="地址" min-width="240">
              <template #default="{ row }">
                {{ row.province }}{{ row.city }}{{ row.district }}{{ row.detail }}
              </template>
            </el-table-column>
            <el-table-column label="默认" width="70">
              <template #default="{ row }">
                <el-tag v-if="row.is_default" size="small" type="success">默认</el-tag>
                <span v-else class="muted">—</span>
              </template>
            </el-table-column>
          </el-table>

          <h4 class="detail-subtitle">归属变更记录</h4>
          <el-table :data="detail.ownership_changes" size="small" data-test="customer-detail-changes">
            <el-table-column label="时间" min-width="160">
              <template #default="{ row }">{{ formatDateTime(row.created_at) }}</template>
            </el-table-column>
            <el-table-column label="原业务员" min-width="100">
              <template #default="{ row }">{{ row.from_salesperson_id ? `#${row.from_salesperson_id}` : '未分配' }}</template>
            </el-table-column>
            <el-table-column label="新业务员" min-width="100">
              <template #default="{ row }">#{{ row.to_salesperson_id }}</template>
            </el-table-column>
            <el-table-column prop="reason" label="原因" min-width="180" />
          </el-table>

          <h4 class="detail-subtitle">跟进记录</h4>
          <div
            v-if="!canViewFollowUps()"
            class="muted"
            data-test="customer-followups-no-permission"
          >
            无 sales.edit 授权，无法查看跟进记录
          </div>
          <el-alert
            v-else-if="followUpsError"
            type="error"
            :closable="false"
            :title="followUpsError"
            data-test="customer-followups-error"
          />
          <el-table
            v-else
            v-loading="followUpsLoading"
            :data="followUps"
            size="small"
            empty-text="暂无跟进记录"
            data-test="customer-detail-followups"
          >
            <el-table-column label="时间" min-width="160">
              <template #default="{ row }">{{ formatDateTime(row.created_at) }}</template>
            </el-table-column>
            <el-table-column label="业务员" min-width="100">
              <template #default="{ row }">#{{ row.salesperson_id }}</template>
            </el-table-column>
            <el-table-column prop="content" label="跟进内容" min-width="260" show-overflow-tooltip />
          </el-table>
          </template>
          <CustomerPricePanel
            v-else
            :customer-id="detail.customer_id"
            :customer-name="detail.company_name"
            @changed="(count) => onPriceCountChanged(detail!.customer_id, count)"
          />
        </template>
        <el-empty v-else-if="!detailLoading" description="暂无客户详情" />
      </div>
      <template v-if="detail" #footer>
        <template v-if="detailTab === 'profile' && canEdit()">
          <el-button data-test="customer-detail-transfer" @click="openTransfer(detail)">
            变更归属
          </el-button>
          <el-button data-test="customer-detail-payment" @click="openPayment(detail)">
            设置支付方式
          </el-button>
        </template>
        <el-button @click="detailVisible = false">关闭</el-button>
      </template>
    </el-dialog>

    <!-- 编辑基础资料 -->
    <el-dialog v-model="editVisible" title="编辑客户资料" width="520px">
      <el-form label-width="96px">
        <el-form-item label="公司名称" required :error="editFieldErrors.company_name">
          <el-input v-model="editForm.companyName" maxlength="100" data-test="customer-edit-company" />
        </el-form-item>
        <el-form-item label="门店简称" :error="editFieldErrors.store_short_name">
          <el-input v-model="editForm.storeShortName" maxlength="60" data-test="customer-edit-store" />
        </el-form-item>
        <el-form-item label="公司分组" :error="editFieldErrors.group_name">
          <el-input v-model="editForm.groupName" maxlength="60" data-test="customer-edit-group" />
        </el-form-item>
        <el-form-item label="联系人" required :error="editFieldErrors.contact_name">
          <el-input v-model="editForm.contactName" maxlength="40" data-test="customer-edit-contact" />
        </el-form-item>
        <el-form-item label="手机号" required :error="editFieldErrors.phone">
          <el-input v-model="editForm.phone" maxlength="20" data-test="customer-edit-phone" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="editVisible = false">取消</el-button>
        <el-button type="primary" :loading="editSaving" data-test="customer-edit-submit" @click="submitEdit">
          保存
        </el-button>
      </template>
    </el-dialog>

    <!-- 调整等级 -->
    <el-dialog
      v-model="levelVisible"
      :title="levelTargets.length > 1 ? '批量调整客户等级' : '调整客户等级'"
      width="460px"
    >
      <div class="dialog-stack">
        <div class="dialog-target">
          <template v-if="levelTargets.length === 1">
            {{ levelTargets[0]?.company_name }}（当前等级：{{ levelTargets[0]?.level_name || '—' }}）
          </template>
          <template v-else>已选 {{ levelTargets.length }} 个客户，逐一调整为目标等级</template>
        </div>
        <el-select v-model="levelChoice" placeholder="选择目标等级" style="width: 100%" data-test="customer-level-select">
          <el-option
            v-for="level in assignableLevels(levels)"
            :key="level.level_id"
            :label="`${level.name}（${level.customer_count} 位客户）`"
            :value="level.level_id"
          />
        </el-select>
        <p class="muted">调整后按新等级取价；历史订单金额不变；与商品等级价共用同一套等级定义。</p>
        <el-alert v-if="levelError" type="error" :closable="false" :title="levelError" data-test="customer-level-error" />
      </div>
      <template #footer>
        <el-button @click="levelVisible = false">取消</el-button>
        <el-button type="primary" :loading="levelSaving" data-test="customer-level-submit" @click="submitLevel">
          确认调整
        </el-button>
      </template>
    </el-dialog>

    <!-- 变更归属 -->
    <el-dialog
      v-model="transferVisible"
      :title="transferTargets.length > 1 ? '批量变更客户归属' : '变更客户归属'"
      width="520px"
    >
      <div class="dialog-stack">
        <div class="dialog-target">
          <template v-if="transferTargets.length === 1">
            {{ transferTargets[0]?.company_name }}（当前业务员：{{ transferTargets[0] ? salespersonText(transferTargets[0]) : '—' }}）
          </template>
          <template v-else>已选 {{ transferTargets.length }} 个客户，逐一交接到目标业务员</template>
        </div>
        <el-form label-width="110px" @submit.prevent>
          <el-form-item label="目标业务员 id" required>
            <el-input
              v-model="transferForm.toSalespersonId"
              placeholder="填写目标业务员身份 id"
              data-test="customer-transfer-target"
            />
          </el-form-item>
          <el-form-item label="交接原因">
            <el-input
              v-model="transferForm.reason"
              maxlength="200"
              placeholder="可选，例如：区域调整"
              data-test="customer-transfer-reason"
            />
          </el-form-item>
        </el-form>
        <p class="muted">原业务员交接后失去代客能力；目标业务员须在当前账号数据范围内。批量按逐条调用，失败项会列出。</p>
        <el-alert v-if="transferError" type="error" :closable="false" :title="transferError" data-test="customer-transfer-error" />
      </div>
      <template #footer>
        <el-button @click="transferVisible = false">取消</el-button>
        <el-button type="primary" :loading="transferSaving" data-test="customer-transfer-submit" @click="submitTransfer">
          确认变更
        </el-button>
      </template>
    </el-dialog>

    <!-- 设置支付方式 -->
    <el-dialog
      v-model="payMethodsVisible"
      :title="payMethodsTargets.length > 1 ? '批量设置支付方式' : '设置支付方式'"
      width="480px"
    >
      <div class="dialog-stack">
        <div class="dialog-target">
          <template v-if="payMethodsTargets.length === 1">
            {{ payMethodsTargets[0]?.company_name }}（当前：{{ paymentMethodsText(payMethodsTargets[0]?.payment_methods) }}）
          </template>
          <template v-else>已选 {{ payMethodsTargets.length }} 个客户，统一替换为所选支付方式</template>
        </div>
        <el-checkbox-group v-model="payMethodsChoice" data-test="customer-payment-methods">
          <el-checkbox
            v-for="option in PAYMENT_METHOD_OPTIONS"
            :key="option.value"
            :value="option.value"
            :label="option.value"
          >
            {{ option.label }}
          </el-checkbox>
        </el-checkbox-group>
        <p class="muted">覆盖式保存：所选客户的可用支付方式将统一替换为以上勾选项；至少保留一种。</p>
        <el-alert v-if="payMethodsError" type="error" :closable="false" :title="payMethodsError" data-test="customer-payment-error" />
      </div>
      <template #footer>
        <el-button @click="payMethodsVisible = false">取消</el-button>
        <el-button type="primary" :loading="payMethodsSaving" data-test="customer-payment-submit" @click="submitPaymentMethods">
          保存
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.customer-list-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.customer-name {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
  white-space: nowrap;
}

.customer-company {
  color: var(--color-text-primary);
  font-weight: var(--font-weight-medium);
  overflow: hidden;
  text-overflow: ellipsis;
}

.customer-store {
  flex: none;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.nowrap {
  white-space: nowrap;
}

.bulk-hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.price-badge-btn {
  min-width: 40px;
  min-height: 28px;
  margin: -4px 0;
  padding: 0;
}

.price-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 24px;
  height: 24px;
  padding: 0 8px;
  border-radius: var(--radius-pill);
  background: var(--color-brand-50);
  color: var(--color-text-link);
  font-size: var(--font-caption-size);
  font-weight: var(--font-weight-medium);
  line-height: 24px;
}

.tab-panel-placeholder {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
}

.detail-tabs {
  margin-bottom: 8px;
}

.detail-tabs :deep(.el-tabs__header) {
  margin-bottom: 12px;
}

.detail-tabs :deep(.el-tabs__content) {
  display: none;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.detail-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-height: 120px;
}

.detail-subtitle {
  margin: 8px 0 0;
  color: var(--color-text-primary);
  font-size: var(--font-body-strong-size);
  font-weight: var(--font-weight-semibold);
}

.dialog-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.dialog-target {
  color: var(--color-text-primary);
  font-weight: var(--font-weight-medium);
}
</style>
