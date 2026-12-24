<script setup lang="ts">
/**
 * 客户详情「一客一价」页签。
 *
 * 复用既有端点：GET/PUT `/admin/customers/{id}/prices`、DELETE `/{sku_unit_id}`、
 * `/bulk-preview`、`/bulk-apply`。读 `price.view`、写 `price.edit`，无写权限只读。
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
  bulkPriceFormIssues,
  bulkPriceModeHint,
  bulkPriceRequest,
  centToYuanInput,
  couponAllowedText,
  customerPriceSourceTagType,
  customerPriceSourceText,
} from './customerPrices'
import { fieldErrorsOf } from './customers'

const props = defineProps<{
  customerId: number
  customerName: string
}>()

const emit = defineEmits<{
  (e: 'changed', count: number): void
}>()

const skeletonColumns = [
  { span: 130, bar: 68 },
  { span: 80, bar: 50 },
  { span: 110, bar: 58 },
  { span: 110, bar: 58 },
  { span: 80, bar: 46 },
  { span: 140, bar: 52 },
]

const canView = () => hasPermission('price.view')
const canEdit = () => hasPermission('price.edit')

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

function hasCustomerPrice(row: CustomerEffectivePrice): boolean {
  return row.has_customer_price || customerPriceMap.value.has(row.sku_unit_id)
}

function describeError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 404) return '客户不存在或已不在你的范围（可刷新列表确认）'
    if (caught.status === 403) return '无权操作一客一价（缺少所需授权项）'
    return `${caught.message}（${caught.code}）`
  }
  return caught instanceof Error ? caught.message : '请求失败，请稍后重试'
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
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

watch(
  () => [props.customerId, canView()] as const,
  () => {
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
      type="warning"
      :closable="false"
      show-icon
      title="无 price.view 授权，无法查看一客一价"
      data-test="customer-price-no-view"
    />
    <template v-else>
      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="无权限查看一客一价（需要 price.view 授权项）"
        data-test="customer-price-forbidden"
      />
      <el-alert
        v-else-if="error"
        type="error"
        :closable="false"
        show-icon
        :title="`${error.message}（${error.code}）`"
        data-test="customer-price-error"
      />
      <template v-else>
        <div class="price-head">
          <div>
            <h4 class="price-title">当前生效价与来源</h4>
            <p class="muted">
              {{ customerName }}：取价顺序为专属价 → 等级价/折扣；设置后商城取价即时生效。
              <template v-if="!canEdit()">当前账号无 price.edit 授权，仅可查看。</template>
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

        <TableSkeleton v-if="loading && !overview" :rows="5" :columns="skeletonColumns" />
        <el-empty
          v-else-if="!loading && items.length === 0"
          description="暂无可售规格的生效价"
          data-test="customer-price-empty"
        />
        <el-table
          v-else
          v-loading="loading"
          :data="items"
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
          <el-table-column label="专属价" min-width="110">
            <template #default="{ row }">
              <template v-if="hasCustomerPrice(row)">
                <span class="num" data-test="customer-price-exclusive">
                  {{ formatCent(customerPriceMap.get(row.sku_unit_id)?.amount_cent ?? row.amount_cent) }}
                </span>
              </template>
              <span v-else class="muted">—</span>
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
              <el-select v-model="bulkForm.mode" style="width: 150px" data-test="customer-price-bulk-mode">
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
                style="width: 190px"
                data-test="customer-price-bulk-value"
              />
            </el-form-item>
            <el-form-item>
              <el-checkbox v-model="bulkForm.includeExisting" data-test="customer-price-bulk-include">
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
            <el-table :data="preview.rows" size="small" data-test="customer-price-preview-table">
              <el-table-column prop="sku_code" label="规格编码" min-width="110" />
              <el-table-column prop="unit_name" label="单位" min-width="80" />
              <el-table-column label="原值（元）" min-width="110" align="right">
                <template #default="{ row }">
                  <span class="num">{{ formatCent(row.original_amount_cent) }}</span>
                </template>
              </el-table-column>
              <el-table-column label="原来源" min-width="100">
                <template #default="{ row }">{{ customerPriceSourceText(row.original_source) }}</template>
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
                  <el-tag v-else size="small" type="warning">将写入专属价</el-tag>
                  <span v-if="row.skipped && row.skip_reason" class="muted skip-reason">
                    {{ row.skip_reason }}
                  </span>
                </template>
              </el-table-column>
            </el-table>
          </template>
        </div>
      </template>
    </template>

    <!-- 单条改价 -->
    <el-dialog v-model="editVisible" title="设置客户专属价" width="460px" append-to-body>
      <div class="dialog-stack">
        <div class="dialog-target">
          {{ customerName }} · {{ editTarget?.sku_code }} / {{ editTarget?.unit_name }}
        </div>
        <el-form label-width="96px" @submit.prevent="submitEdit">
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
  margin: 0 0 4px;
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

.bulk-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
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
  margin-left: 6px;
}

.dialog-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.dialog-target {
  color: var(--color-text-primary);
  font-weight: 500;
}
</style>
