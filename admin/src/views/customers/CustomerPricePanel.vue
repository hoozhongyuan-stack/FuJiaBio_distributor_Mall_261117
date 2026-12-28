<script setup lang="ts">
/**
 * 客户详情「一客一价」页签。
 *
 * 复用既有端点：GET/PUT `/admin/customers/{id}/prices`、DELETE `/{sku_unit_id}`、
 * `/bulk-preview`、`/bulk-apply`。读 `price.view`、写 `price.edit`，无写权限只读。
 * 列表筛选/分页全部在前端完成；商品名/规格/商品分类未在 EffectivePrice 契约中返回，
 * 当前按规格编码 + 单位 + 价格来源分类展示（见 docs/walkthrough/搁置决策.md S1 备注）。
 */
import { computed, reactive, ref, watch } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  applyCustomerBulkPrices,
  clearCustomerPrice,
  fetchCustomerPrices,
  previewCustomerBulkPrices,
  setCustomerPrice,
} from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type {
  BulkPriceMode,
  BulkPricePreview,
  CustomerEffectivePrice,
  CustomerPriceOverview,
} from '@/api/types'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { formatCent, yuanToFen } from '@/utils/money'

import {
  BULK_PRICE_MODE_OPTIONS,
  PRICE_SOURCE_FILTER_OPTIONS,
  PRICE_STATE_FILTER_OPTIONS,
  bulkPriceFormIssues,
  bulkPriceModeHint,
  bulkPriceRequest,
  centToYuanInput,
  couponAllowedText,
  customerPriceSourceTagType,
  customerPriceSourceText,
  customerPriceUnits,
  emptyPriceFilters,
  filterCustomerPrices,
  hasActivePriceFilters,
  paginatePriceRows,
} from './customerPrices'
import { fieldErrorsOf } from './customers'

const PAGE_SIZE = 10

const props = defineProps<{
  customerId: number
  customerName: string
}>()

const emit = defineEmits<{
  (e: 'changed', count: number): void
}>()

const canView = () => hasPermission('price.view')
const canEdit = () => hasPermission('price.edit')

// 骨架列数与真实表列数对齐（规格/单位/生效价/来源/用券/专属价 + 可选操作列）。
const skeletonColumns = computed(() => {
  const columns = [
    { span: 130, bar: 68 },
    { span: 80, bar: 50 },
    { span: 120, bar: 58 },
    { span: 100, bar: 58 },
    { span: 80, bar: 46 },
    { span: 110, bar: 58 },
  ]
  if (canEdit()) columns.push({ span: 130, bar: 52 })
  return columns
})

const overview = ref<CustomerPriceOverview | null>(null)
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const items = computed<CustomerEffectivePrice[]>(() => overview.value?.items ?? [])
const customerPriceMap = computed(() => {
  const map = new Map<number, { amount_cent: number; coupon_allowed: boolean }>()
  for (const row of overview.value?.customer_prices ?? []) {
    map.set(row.sku_unit_id, { amount_cent: row.amount_cent, coupon_allowed: row.coupon_allowed })
  }
  return map
})
const customerPriceIds = computed(() => new Set(customerPriceMap.value.keys()))

function hasCustomerPrice(row: CustomerEffectivePrice): boolean {
  return row.has_customer_price || customerPriceMap.value.has(row.sku_unit_id)
}

const exclusiveCount = computed(() => items.value.filter(hasCustomerPrice).length)
const zeroExclusive = computed(() => items.value.length > 0 && exclusiveCount.value === 0)
const firstItem = computed(() => items.value[0] ?? null)

// 客户端筛选 / 分页
const filters = reactive(emptyPriceFilters())
const page = ref(1)
const unitOptions = computed(() => customerPriceUnits(items.value))
const hasFilters = computed(() => hasActivePriceFilters(filters))
const filteredItems = computed(() =>
  filterCustomerPrices(items.value, filters, customerPriceIds.value),
)
const pagedResult = computed(() => paginatePriceRows(filteredItems.value, page.value, PAGE_SIZE))
const pagedItems = computed(() => pagedResult.value.rows)

watch(
  () => [filters.keyword, filters.source, filters.unit, filters.status],
  () => {
    page.value = 1
  },
)

function resetPriceFilters(): void {
  Object.assign(filters, emptyPriceFilters())
  page.value = 1
}

function describeError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 404) return '客户不存在或已不在当前范围，请刷新列表后重试'
    if (caught.status === 403) return '暂无操作权限，请联系管理员确认价格维护权限'
    if (caught.status === 409) return '数据已变更，请刷新后重试'
    if (caught.status === 422) return '提交内容不符合要求，请检查后重试'
    return '操作失败，请稍后重试'
  }
  return '操作失败，请稍后重试'
}

async function load(): Promise<void> {
  if (!canView()) {
    overview.value = null
    return
  }
  loading.value = true
  forbidden.value = false
  error.value = null
  try {
    const result = await fetchCustomerPrices(props.customerId)
    overview.value = result
    emit('changed', result.customer_prices.length)
  } catch (caught) {
    overview.value = null
    if (caught instanceof ApiError && caught.status === 403) {
      forbidden.value = true
    } else {
      error.value = caught instanceof ApiError ? caught : null
      if (!error.value) throw caught
    }
  } finally {
    loading.value = false
  }
}

watch(
  () => [props.customerId, canView()] as const,
  () => {
    resetPriceFilters()
    void load()
  },
  { immediate: true },
)

// ---------------------------------------------------------------- 单条改价 / 清除

const editVisible = ref(false)
const editSaving = ref(false)
const editTarget = ref<CustomerEffectivePrice | null>(null)
const editForm = reactive({ amountYuan: '', couponAllowed: true })
const editErrors = reactive<Record<string, string>>({})

function clearErrors(target: Record<string, string>): void {
  for (const key of Object.keys(target)) delete target[key]
}

function openEdit(row: CustomerEffectivePrice): void {
  const existing = customerPriceMap.value.get(row.sku_unit_id)
  editTarget.value = row
  editForm.amountYuan = centToYuanInput(existing?.amount_cent ?? row.amount_cent)
  editForm.couponAllowed = existing?.coupon_allowed ?? row.coupon_allowed
  clearErrors(editErrors)
  editVisible.value = true
}

async function submitEdit(): Promise<void> {
  if (!editTarget.value) return
  clearErrors(editErrors)
  let amountCent = 0
  try {
    amountCent = yuanToFen(editForm.amountYuan)
  } catch {
    editErrors.amount_cent = '请输入合法金额（元，最多两位小数）'
    return
  }
  if (amountCent <= 0) {
    editErrors.amount_cent = '专属价必须大于 0 元'
    return
  }
  editSaving.value = true
  try {
    await setCustomerPrice(props.customerId, {
      sku_unit_id: editTarget.value.sku_unit_id,
      amount_cent: amountCent,
      coupon_allowed: editForm.couponAllowed,
    })
    ElMessage.success('专属价已保存')
    editVisible.value = false
    await load()
  } catch (caught) {
    const fields = fieldErrorsOf(caught)
    if (Object.keys(fields).length > 0) {
      Object.assign(editErrors, fields)
      ElMessage.warning('请检查表单填写')
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(describeError(caught))
      return
    }
    throw caught
  } finally {
    editSaving.value = false
  }
}

async function clearPrice(row: CustomerEffectivePrice): Promise<void> {
  try {
    await ElMessageBox.confirm(
      `确认清除「${row.sku_code} / ${row.unit_name}」的专属价？清除后回落到等级价/折扣。`,
      '清除专属价',
      { type: 'warning' },
    )
  } catch {
    return
  }
  try {
    await clearCustomerPrice(props.customerId, row.sku_unit_id)
    ElMessage.success('专属价已清除')
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(describeError(caught))
      return
    }
    throw caught
  }
}

// ---------------------------------------------------------------- 批量预览 → 批量应用

const bulkForm = reactive({
  mode: 'discount' as BulkPriceMode,
  value: '',
  includeExisting: false,
})
const bulkError = ref('')
const bulkPreviewing = ref(false)
const bulkApplying = ref(false)
const preview = ref<BulkPricePreview | null>(null)
const appliedCount = ref<number | null>(null)
const previewPage = ref(1)
const previewPaged = computed(() =>
  paginatePriceRows(preview.value?.rows ?? [], previewPage.value, PAGE_SIZE),
)

watch(preview, () => {
  previewPage.value = 1
})

watch(
  () => [bulkForm.mode, bulkForm.value, bulkForm.includeExisting],
  () => {
    preview.value = null
    bulkError.value = ''
    appliedCount.value = null
  },
)

function bulkIssues(): string {
  return bulkPriceFormIssues(bulkForm)[0]?.reason ?? ''
}

async function previewBulk(): Promise<void> {
  bulkError.value = ''
  appliedCount.value = null
  const issue = bulkIssues()
  if (issue) {
    bulkError.value = issue
    return
  }
  bulkPreviewing.value = true
  try {
    preview.value = await previewCustomerBulkPrices(props.customerId, bulkPriceRequest(bulkForm))
  } catch (caught) {
    preview.value = null
    const fields = fieldErrorsOf(caught)
    const fieldReason = Object.values(fields)[0]
    if (fieldReason) {
      bulkError.value = fieldReason
      return
    }
    if (caught instanceof ApiError) {
      bulkError.value = describeError(caught)
      return
    }
    throw caught
  } finally {
    bulkPreviewing.value = false
  }
}

async function applyBulk(): Promise<void> {
  if (!preview.value || appliedCount.value !== null) return
  bulkError.value = ''
  const issue = bulkIssues()
  if (issue) {
    bulkError.value = issue
    return
  }
  try {
    await ElMessageBox.confirm(
      `确认按预览结果写入 ${preview.value.changed_count} 条专属价？跳过 ${preview.value.skipped_count} 条；应用后逐条留审计。`,
      '批量应用专属价',
      { type: 'warning' },
    )
  } catch {
    return
  }
  bulkApplying.value = true
  try {
    const result = await applyCustomerBulkPrices(props.customerId, bulkPriceRequest(bulkForm))
    preview.value = result
    appliedCount.value = result.written_count
    ElMessage.success(`已应用批量改价，写入 ${result.written_count} 条`)
    await load()
  } catch (caught) {
    const fields = fieldErrorsOf(caught)
    const fieldReason = Object.values(fields)[0]
    if (fieldReason) {
      bulkError.value = fieldReason
      return
    }
    if (caught instanceof ApiError) {
      bulkError.value = describeError(caught)
      return
    }
    throw caught
  } finally {
    bulkApplying.value = false
  }
}
</script>

<template>
  <div class="price-panel" data-test="customer-price-panel">
    <el-alert
      v-if="!canView()"
      type="info"
      :closable="false"
      show-icon
      title="当前账号无权查看客户专属价"
      description="请联系管理员开通价格查看权限后重新打开客户详情"
      data-test="customer-price-no-view"
    />
    <template v-else>
      <div class="price-head">
        <div>
          <h4 class="price-title">当前生效价与来源</h4>
          <p class="muted">
            {{ customerName }}：取价顺序为专属价 → 等级价/折扣；设置后商城取价即时生效。
            商品名/规格暂未随价格接口返回，当前以规格编码识别。
          </p>
        </div>
        <el-button
          size="small"
          :loading="loading"
          data-test="customer-price-refresh"
          @click="load"
        >
          刷新
        </el-button>
      </div>

      <el-alert
        v-if="!canEdit()"
        type="info"
        :closable="false"
        show-icon
        title="只读模式：当前账号仅可查看客户专属价"
        description="改价、清除与批量应用需联系有改价权限的同事操作"
        data-test="customer-price-readonly"
      />

      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="暂无权限查看该客户价格"
        data-test="customer-price-forbidden"
      >
        <div class="alert-actions">
          <span>请确认客户是否在当前范围，或联系管理员确认权限后点击右上角「刷新」重试。</span>
        </div>
      </el-alert>
      <el-alert
        v-else-if="error"
        type="error"
        :closable="false"
        show-icon
        title="价格加载失败"
        data-test="customer-price-error"
      >
        <div class="alert-actions">
          <span>请稍后点击右上角「刷新」重试；若持续失败请联系管理员。</span>
        </div>
      </el-alert>

      <template v-else>
        <TableSkeleton v-if="loading && !overview" :rows="5" :columns="skeletonColumns" />
        <template v-else-if="items.length === 0">
          <div class="card-pad">
            <el-empty data-test="customer-price-empty">
              <template #description>
                <p>暂无可售规格的生效价</p>
                <p class="el-empty__desc">
                  该客户暂未关联可售商品，或商品尚未配置等级价；配置后可刷新重试
                </p>
              </template>
              <el-button
                type="primary"
                :loading="loading"
                data-test="customer-price-empty-refresh"
                @click="load"
              >
                刷新
              </el-button>
            </el-empty>
          </div>
        </template>
        <template v-else>
          <div class="price-overview" data-test="customer-price-overview">
            <span>已设 <strong class="num">{{ exclusiveCount }}</strong>/{{ items.length }} 项专属价</span>
            <span class="muted">专属价优先于等级价/折扣；未设时按等级价/折扣取价</span>
          </div>

          <el-alert
            v-if="zeroExclusive"
            type="info"
            :closable="false"
            show-icon
            data-test="customer-price-zero-guide"
          >
            <template #title>
              该客户尚未设置专属价（已设 0/{{ items.length }} 项），当前全部按等级价/折扣取价
            </template>
            <div class="alert-actions">
              <span>可从列表中选择规格改价，或使用批量改价一次设置。</span>
              <el-button
                v-if="canEdit() && firstItem"
                size="small"
                type="primary"
                data-test="customer-price-first-edit"
                @click="openEdit(firstItem)"
              >
                设置第一条专属价
              </el-button>
              <span v-else class="muted">当前为只读模式，请联系有改价权限的同事设置。</span>
            </div>
          </el-alert>

          <div class="price-filters" data-test="customer-price-filters">
            <el-input
              v-model="filters.keyword"
              placeholder="搜索规格编码/单位"
              clearable
              style="width: 200px"
              data-test="customer-price-filter-keyword"
            />
            <el-select
              v-model="filters.source"
              placeholder="全部来源"
              style="width: 140px"
              data-test="customer-price-filter-source"
            >
              <el-option
                v-for="option in PRICE_SOURCE_FILTER_OPTIONS"
                :key="option.value"
                :label="option.label"
                :value="option.value"
              />
            </el-select>
            <el-select
              v-model="filters.unit"
              placeholder="全部单位"
              style="width: 120px"
              data-test="customer-price-filter-unit"
            >
              <el-option label="全部单位" value="" />
              <el-option v-for="unit in unitOptions" :key="unit" :label="unit" :value="unit" />
            </el-select>
            <el-select
              v-model="filters.status"
              style="width: 140px"
              data-test="customer-price-filter-status"
            >
              <el-option
                v-for="option in PRICE_STATE_FILTER_OPTIONS"
                :key="option.value"
                :label="option.label"
                :value="option.value"
              />
            </el-select>
            <el-button
              v-if="hasFilters"
              link
              type="primary"
              data-test="customer-price-filter-reset"
              @click="resetPriceFilters"
            >
              清空筛选
            </el-button>
          </div>

          <TableSkeleton v-if="loading" :rows="5" :columns="skeletonColumns" />
          <template v-else-if="filteredItems.length === 0">
            <div class="card-pad">
              <el-empty data-test="customer-price-filter-empty">
                <template #description>
                  <p>没有符合条件的规格</p>
                  <p class="el-empty__desc">试试调整关键字、来源分类、单位或价格状态</p>
                </template>
                <el-button type="primary" @click="resetPriceFilters">清空筛选</el-button>
              </el-empty>
            </div>
          </template>
          <template v-else>
            <el-table
              :data="pagedItems"
              size="small"
              row-key="sku_unit_id"
              data-test="customer-price-table"
            >
              <el-table-column prop="sku_code" label="规格编码" min-width="110" />
              <el-table-column prop="unit_name" label="单位" min-width="80" />
              <el-table-column label="当前生效价（元）" min-width="120" align="right">
                <template #default="{ row }">
                  <span class="num">{{ formatCent(row.amount_cent) }}</span>
                </template>
              </el-table-column>
              <el-table-column label="来源" min-width="100">
                <template #default="{ row }">
                  <el-tag
                    size="small"
                    :type="customerPriceSourceTagType(row.price_source)"
                    data-test="customer-price-source"
                  >
                    {{ customerPriceSourceText(row.price_source) }}
                  </el-tag>
                </template>
              </el-table-column>
              <el-table-column label="用券" min-width="80">
                <template #default="{ row }">{{ couponAllowedText(row.coupon_allowed) }}</template>
              </el-table-column>
              <el-table-column label="专属价" min-width="110" align="right">
                <template #default="{ row }">
                  <template v-if="hasCustomerPrice(row)">
                    <span class="num" data-test="customer-price-exclusive">
                      {{
                        formatCent(
                          customerPriceMap.get(row.sku_unit_id)?.amount_cent ?? row.amount_cent,
                        )
                      }}
                    </span>
                  </template>
                  <span v-else class="muted" data-test="customer-price-unset">未设</span>
                </template>
              </el-table-column>
              <el-table-column v-if="canEdit()" label="操作" width="130" fixed="right">
                <template #default="{ row }">
                  <div class="nowrap">
                    <el-button
                      link
                      type="primary"
                      size="small"
                      data-test="customer-price-edit"
                      @click="openEdit(row)"
                    >
                      改价
                    </el-button>
                    <el-button
                      v-if="hasCustomerPrice(row)"
                      link
                      type="danger"
                      size="small"
                      data-test="customer-price-clear"
                      @click="clearPrice(row)"
                    >
                      清除
                    </el-button>
                  </div>
                </template>
              </el-table-column>
            </el-table>
            <div class="list-pager price-pager" data-test="customer-price-pager">
              <el-pagination
                :current-page="pagedResult.page"
                :page-size="PAGE_SIZE"
                :total="filteredItems.length"
                layout="total, prev, pager, next"
                size="small"
                @current-change="page = $event"
              />
            </div>
          </template>

          <div class="bulk-section" data-test="customer-price-bulk">
            <div class="price-head">
              <div>
                <h4 class="price-title">批量改价（预览 → 应用）</h4>
                <p class="muted">
                  基数为当前生效的等级价；已有专属价默认跳过，勾选「覆盖已有专属价」才重写；应用后逐条留审计。
                </p>
              </div>
            </div>
            <el-form class="bulk-form" inline @submit.prevent="previewBulk">
              <el-form-item label="方式">
                <el-select
                  v-model="bulkForm.mode"
                  style="width: 150px"
                  data-test="customer-price-bulk-mode"
                >
                  <el-option
                    v-for="option in BULK_PRICE_MODE_OPTIONS"
                    :key="option.value"
                    :label="option.label"
                    :value="option.value"
                  />
                </el-select>
              </el-form-item>
              <el-form-item label="数值">
                <el-input
                  v-model="bulkForm.value"
                  :placeholder="bulkPriceModeHint(bulkForm.mode)"
                  style="width: 240px"
                  data-test="customer-price-bulk-value"
                />
              </el-form-item>
              <el-form-item>
                <el-checkbox
                  v-model="bulkForm.includeExisting"
                  data-test="customer-price-bulk-include"
                >
                  覆盖已有专属价
                </el-checkbox>
              </el-form-item>
              <el-form-item>
                <el-button
                  type="primary"
                  :loading="bulkPreviewing"
                  data-test="customer-price-bulk-preview"
                  @click="previewBulk"
                >
                  预览
                </el-button>
                <el-button
                  v-if="canEdit()"
                  type="primary"
                  plain
                  :loading="bulkApplying"
                  :disabled="!preview || preview.changed_count === 0 || appliedCount !== null"
                  data-test="customer-price-bulk-apply"
                  @click="applyBulk"
                >
                  批量应用
                </el-button>
              </el-form-item>
            </el-form>
            <el-alert
              v-if="bulkError"
              type="error"
              :closable="false"
              :title="bulkError"
              data-test="customer-price-bulk-error"
            />
            <el-alert
              v-if="appliedCount !== null"
              type="success"
              :closable="false"
              :title="`批量改价已应用，写入 ${appliedCount} 条专属价`"
              data-test="customer-price-bulk-applied"
            />

            <template v-if="preview">
              <div class="preview-summary" data-test="customer-price-preview-summary">
                <span>变更 <strong class="num">{{ preview.changed_count }}</strong> 条</span>
                <span>跳过 <strong class="num">{{ preview.skipped_count }}</strong> 条</span>
                <span class="muted">
                  {{ preview.include_existing ? '已包含覆盖已有专属价' : '已有专属价默认跳过' }}
                </span>
              </div>
              <el-table
                :data="previewPaged.rows"
                size="small"
                data-test="customer-price-preview-table"
              >
                <el-table-column prop="sku_code" label="规格编码" min-width="110" />
                <el-table-column prop="unit_name" label="单位" min-width="80" />
                <el-table-column label="原值（元）" min-width="110" align="right">
                  <template #default="{ row }">
                    <span class="num">{{ formatCent(row.original_amount_cent) }}</span>
                  </template>
                </el-table-column>
                <el-table-column label="原来源" min-width="100">
                  <template #default="{ row }">
                    {{ customerPriceSourceText(row.original_source) }}
                  </template>
                </el-table-column>
                <el-table-column label="新值（元）" min-width="110" align="right">
                  <template #default="{ row }">
                    <span v-if="row.new_amount_cent !== null" class="num">
                      {{ formatCent(row.new_amount_cent) }}
                    </span>
                    <span v-else class="muted">—</span>
                  </template>
                </el-table-column>
                <el-table-column label="结果" min-width="130">
                  <template #default="{ row }">
                    <el-tag v-if="row.skipped" size="small" type="info">跳过</el-tag>
                    <el-tag v-else size="small" type="primary">将写入专属价</el-tag>
                    <span v-if="row.skipped && row.skip_reason" class="muted skip-reason">
                      {{ row.skip_reason }}
                    </span>
                  </template>
                </el-table-column>
              </el-table>
              <div
                v-if="preview.rows.length > 0"
                class="list-pager price-pager"
                data-test="customer-price-preview-pager"
              >
                <el-pagination
                  :current-page="previewPaged.page"
                  :page-size="PAGE_SIZE"
                  :total="preview.rows.length"
                  layout="total, prev, pager, next"
                  size="small"
                  @current-change="previewPage = $event"
                />
              </div>
            </template>
          </div>
        </template>
      </template>
    </template>

    <!-- 单条改价 -->
    <el-dialog v-model="editVisible" title="设置客户专属价" width="460px" append-to-body>
      <div class="dialog-stack">
        <div class="dialog-target">
          {{ customerName }} · {{ editTarget?.sku_code }} / {{ editTarget?.unit_name }}
        </div>
        <el-form label-width="120px" @submit.prevent="submitEdit">
          <el-form-item label="专属价（元）" required :error="editErrors.amount_cent">
            <el-input
              v-model="editForm.amountYuan"
              placeholder="例如 46.80"
              data-test="customer-price-amount"
            />
          </el-form-item>
          <el-form-item label="允许用券">
            <el-switch v-model="editForm.couponAllowed" data-test="customer-price-coupon" />
          </el-form-item>
        </el-form>
        <p class="muted">保存后商城取价即时生效（专属价优先于等级价/折扣）；清空请用列表中的「清除」。</p>
      </div>
      <template #footer>
        <el-button @click="editVisible = false">取消</el-button>
        <el-button
          type="primary"
          :loading="editSaving"
          data-test="customer-price-submit"
          @click="submitEdit"
        >
          保存
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.price-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.price-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.price-title {
  margin: 0 0 8px;
  color: var(--color-text-primary);
  font-size: var(--font-body-strong-size);
  font-weight: var(--font-body-strong-weight);
  line-height: var(--font-body-strong-line-height);
}

.muted {
  margin: 0;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.nowrap {
  white-space: nowrap;
}

.price-overview {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.price-overview strong {
  color: var(--color-text-primary);
}

.price-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.price-pager {
  padding: 0;
}

.alert-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
}

.bulk-section {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--color-border-subtle);
}

.bulk-form {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 0;
}

.bulk-form :deep(.el-form-item) {
  margin-bottom: 0;
  margin-right: 12px;
}

.preview-summary {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 16px;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.skip-reason {
  margin-left: 8px;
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
