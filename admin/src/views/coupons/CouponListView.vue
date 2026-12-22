<script setup lang="ts">
import { onMounted, reactive, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'
import type { FormInstance, FormRules } from 'element-plus'

import {
  changeCouponStatus,
  createCoupon,
  createCouponBatch,
  fetchCouponBatches,
  fetchCoupons,
  fetchLevels,
  previewCouponBatch,
  withdrawCouponBatch,
} from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { CouponBatch, CouponBatchPreview, CouponConfig, CustomerLevel } from '@/api/types'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { formatCent, yuanToFen } from '@/utils/money'
import { couponKindLabel, couponStatusLabel } from '@/utils/status'

import {
  batchCountsSummary,
  batchStatusLabel,
  batchWithdrawSummary,
  buildCouponBatchPayload,
  canWithdrawBatch,
  emptyCouponBatchForm,
  formatBatchTime,
  targetText,
} from './couponBatches'
import type { CouponBatchForm } from './couponBatches'

const PAGE_SIZE = 20

const couponSkeletonColumns = [
  { span: 160, bar: 72 },
  { span: 90, bar: 50 },
  { span: 100, bar: 52 },
  { span: 100, bar: 52 },
  { span: 150, bar: 60 },
  { span: 90, bar: 46 },
  { span: 190, bar: 68 },
  { span: 190, bar: 68 },
  { span: 120, bar: 58 },
  { span: 90, bar: 48 },
  { span: 150, bar: 48 },
]

const batchSkeletonColumns = [
  { span: 180, bar: 72 },
  { span: 80, bar: 45 },
  { span: 160, bar: 68 },
  { span: 200, bar: 74 },
  { span: 230, bar: 78 },
  { span: 90, bar: 50 },
  { span: 180, bar: 66 },
  { span: 110, bar: 48 },
]

const router = useRouter()

const items = ref<CouponConfig[]>([])
const total = ref(0)
const page = ref(1)
const statusFilter = ref('')
const loading = ref(false)
const error = ref<ApiError | null>(null)

const levels = ref<CustomerLevel[]>([])
const levelsUnavailable = ref(false)

const batches = ref<CouponBatch[]>([])
const batchTotal = ref(0)
const batchPage = ref(1)
const batchStatusFilter = ref('')
const batchCouponFilter = ref<number | null>(null)
const batchLoading = ref(false)
const batchError = ref<ApiError | null>(null)
const batchDialogVisible = ref(false)
const batchSubmitting = ref(false)
const batchForm = reactive<CouponBatchForm>(emptyCouponBatchForm())
const batchSubmitKey = ref('')
const batchPreview = ref<CouponBatchPreview | null>(null)
const batchPreviewLoading = ref(false)
const withdrawKeys = reactive<Record<string, string>>({})

const dialogVisible = ref(false)
const submitting = ref(false)
const formRef = ref<FormInstance>()

interface CouponForm {
  name: string
  kind: 'threshold' | 'no_threshold'
  faceYuan: string
  thresholdYuan: string
  totalQty: number
  perUserLimit: number
  claimWindow: string[]
  validWindow: string[]
  levelIds: number[]
  manualLevelIds: string
  categoryIds: string
  skuIds: string
}

function emptyForm(): CouponForm {
  return {
    name: '',
    kind: 'threshold',
    faceYuan: '',
    thresholdYuan: '0',
    totalQty: 100,
    perUserLimit: 1,
    claimWindow: [],
    validWindow: [],
    levelIds: [],
    manualLevelIds: '',
    categoryIds: '',
    skuIds: '',
  }
}

const form = reactive<CouponForm>(emptyForm())

const rules: FormRules = {
  name: [{ required: true, message: '请输入券名称', trigger: 'blur' }],
  faceYuan: [
    { required: true, message: '请输入面额', trigger: 'blur' },
    {
      validator: (_rule, value: string, callback) => {
        try {
          if (yuanToFen(value) <= 0) throw new Error('面额必须大于 0')
          callback()
        } catch {
          callback(new Error('面额必须大于 0，最多两位小数'))
        }
      },
      trigger: 'blur',
    },
  ],
  validWindow: [
    {
      validator: (_rule, value: string[], callback) => {
        if (!value || value.length !== 2) {
          callback(new Error('请选择有效期'))
          return
        }
        callback()
      },
      trigger: 'change',
    },
  ],
}

function parseIds(text: string): number[] {
  return text
    .split(',')
    .map((item) => item.trim())
    .filter((item) => item !== '')
    .map((item) => Number(item))
    .filter((item) => Number.isInteger(item) && item > 0)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const data = await fetchCoupons(statusFilter.value || undefined, page.value, PAGE_SIZE)
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        await router.replace({
          name: 'forbidden',
          query: caught.requestId ? { request_id: caught.requestId } : {},
        })
        return
      }
      error.value = caught
      items.value = []
      total.value = 0
    } else {
      throw caught
    }
  } finally {
    loading.value = false
  }
}

async function loadLevels(): Promise<void> {
  try {
    const data = await fetchLevels()
    levels.value = data.items
    levelsUnavailable.value = false
  } catch (caught) {
    // 券配置只需 marketing.*；等级接口要 customer.view。缺少时退化为手填等级 id。
    if (caught instanceof ApiError && caught.status === 403) {
      levelsUnavailable.value = true
      levels.value = []
      return
    }
    throw caught
  }
}

function openCreate(): void {
  Object.assign(form, emptyForm())
  dialogVisible.value = true
}

async function submit(): Promise<void> {
  if (!formRef.value) return
  const valid = await formRef.value.validate().catch(() => false)
  if (!valid) return

  const levelIds = levelsUnavailable.value ? parseIds(form.manualLevelIds) : form.levelIds
  if (levelIds.length === 0) {
    ElMessage.warning('至少选择一个适用等级，否则券无法参与抵扣')
    return
  }

  submitting.value = true
  try {
    await createCoupon({
      name: form.name.trim(),
      kind: form.kind,
      face_cent: yuanToFen(form.faceYuan),
      threshold_cent: yuanToFen(form.thresholdYuan || '0'),
      total_qty: form.totalQty,
      per_user_limit: form.perUserLimit,
      claim_start_at: form.claimWindow[0] ? new Date(form.claimWindow[0]).toISOString() : null,
      claim_end_at: form.claimWindow[1] ? new Date(form.claimWindow[1]).toISOString() : null,
      valid_from: new Date(form.validWindow[0]).toISOString(),
      valid_to: new Date(form.validWindow[1]).toISOString(),
      level_ids: levelIds,
      category_ids: parseIds(form.categoryIds),
      sku_ids: parseIds(form.skuIds),
    })
    ElMessage.success('已创建为草稿，启用后客户才能领取')
    dialogVisible.value = false
    page.value = 1
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422) {
        const first = caught.details[0]
        ElMessage.error(first ? `${first.field}：${first.reason}` : caught.message)
        return
      }
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    submitting.value = false
  }
}

/** 状态迁移：合法动作由后端判定，409 时按顶层 `current_status`/`allowed_actions` 刷新。 */
async function changeStatus(row: CouponConfig, next: string): Promise<void> {
  try {
    await changeCouponStatus(row.coupon_id, next)
    ElMessage.success(`已${couponStatusLabel(next)}`)
    await load()
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 409) {
      ElMessage.warning(
        `当前状态「${couponStatusLabel(caught.currentStatus ?? row.status)}」，可执行：${
          caught.allowedActions.join('、') || '无'
        }`,
      )
      await load()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

function canEditMarketing(): boolean {
  return hasPermission('marketing.edit')
}

async function loadBatches(): Promise<void> {
  batchLoading.value = true
  batchError.value = null
  try {
    const data = await fetchCouponBatches({
      coupon_id: batchCouponFilter.value ?? undefined,
      status: batchStatusFilter.value || undefined,
      page: batchPage.value,
      page_size: PAGE_SIZE,
    })
    batches.value = data.items
    batchTotal.value = data.page.total
  } catch (caught) {
    if (caught instanceof ApiError) {
      batchError.value = caught
      batches.value = []
      batchTotal.value = 0
      return
    }
    throw caught
  } finally {
    batchLoading.value = false
  }
}

function openBatchDialog(): void {
  Object.assign(batchForm, emptyCouponBatchForm())
  batchSubmitKey.value = ''
  batchPreview.value = null
  batchDialogVisible.value = true
}

// 表单变更即失效旧预览，避免用过期命中数据确认发放。
watch(
  batchForm,
  () => {
    batchPreview.value = null
  },
  { deep: true, flush: 'sync' },
)

function showBatchError(caught: ApiError, statusForRefresh = true): void {
  if (caught.status === 409) {
    ElMessage.warning(
      `当前状态「${caught.currentStatus ?? '未知'}」，可执行：${
        caught.allowedActions.join('、') || '无'
      }`,
    )
    if (statusForRefresh) {
      void Promise.all([load(), loadBatches()])
    }
    return
  }
  if (caught.status === 422) {
    const first = caught.details[0]
    ElMessage.error(first ? `${first.field}：${first.reason}` : caught.message)
    return
  }
  ElMessage.error(`${caught.message}（${caught.code}）`)
}

async function previewBatch(): Promise<void> {
  const { payload, issues } = buildCouponBatchPayload(batchForm)
  if (!payload) {
    const first = issues[0]
    ElMessage.warning(first ? `${first.field}：${first.reason}` : '请检查发放表单')
    return
  }
  batchPreviewLoading.value = true
  batchPreview.value = null
  try {
    batchPreview.value = await previewCouponBatch(payload as unknown as Record<string, unknown>)
  } catch (caught) {
    if (caught instanceof ApiError) {
      showBatchError(caught)
      return
    }
    throw caught
  } finally {
    batchPreviewLoading.value = false
  }
}

async function submitBatch(): Promise<void> {
  const { payload, issues } = buildCouponBatchPayload(batchForm)
  if (!payload) {
    const first = issues[0]
    ElMessage.warning(first ? `${first.field}：${first.reason}` : '请检查发放表单')
    return
  }
  if (!batchPreview.value) {
    ElMessage.warning('请先点击「预览命中」核对命中/跳过/预计券量与余量，再确认发放')
    return
  }
  if (!batchPreview.value.sufficient) {
    ElMessage.warning(
      `批次余量不足：需整批预扣 ${batchPreview.value.required_qty}，当前余量 ${batchPreview.value.remaining_qty}，缺口 ${batchPreview.value.shortage_qty}`,
    )
    return
  }
  batchSubmitting.value = true
  const key = batchSubmitKey.value || newIdempotencyKey('coupon-batch')
  batchSubmitKey.value = key
  try {
    const batch = await createCouponBatch(
      payload as unknown as Record<string, unknown>,
      key,
    )
    batchSubmitKey.value = ''
    ElMessage.success(
      `已发放：成功 ${batch.success_count} 人，失败 ${batch.fail_count} 人（批次 ${batch.batch_no}）`,
    )
    batchDialogVisible.value = false
    batchPage.value = 1
    await Promise.all([loadBatches(), load()])
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 409) {
        batchSubmitKey.value = ''
        ElMessage.warning(
          `当前状态「${caught.currentStatus ?? '未知'}」，可执行：${
            caught.allowedActions.join('、') || '无'
          }`,
        )
        await Promise.all([load(), loadBatches()])
        return
      }
      if (caught.status === 422) {
        batchSubmitKey.value = ''
        const first = caught.details[0]
        ElMessage.error(first ? `${first.field}：${first.reason}` : caught.message)
        return
      }
      if (caught.status === 403) {
        batchSubmitKey.value = ''
      }
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    batchSubmitting.value = false
  }
}

async function withdrawBatch(row: CouponBatch): Promise<void> {
  let reason = ''
  try {
    const result = await ElMessageBox.prompt(
      '撤回只作废未使用的券并回补发放失败名额；占用中跳过、已核销不动。',
      `撤回批次 ${row.batch_no}`,
      {
        inputPlaceholder: '请输入撤回原因（必填，200 字以内）',
        inputValidator: (value: string) => {
          const trimmed = (value ?? '').trim()
          if (trimmed === '') return '撤回原因不能为空'
          if (trimmed.length > 200) return '撤回原因不超过 200 字'
          return true
        },
        confirmButtonText: '确认撤回',
        cancelButtonText: '取消',
      },
    )
    reason = String(result.value).trim()
  } catch {
    return
  }
  const key = withdrawKeys[row.batch_no] || newIdempotencyKey('coupon-batch-withdraw')
  withdrawKeys[row.batch_no] = key
  try {
    const result = await withdrawCouponBatch(row.batch_no, reason, key)
    delete withdrawKeys[row.batch_no]
    ElMessage.success(
      `已撤回：回补 ${result.restored_qty}，作废 ${result.voided_instances}，跳过 ${result.occupied_skipped}，已用不动 ${result.used_untouched}`,
    )
    await Promise.all([loadBatches(), load()])
  } catch (caught) {
    if (caught instanceof ApiError) {
      if ([403, 404, 409, 422].includes(caught.status)) {
        delete withdrawKeys[row.batch_no]
      }
      if (caught.status === 409) {
        ElMessage.warning(
          `当前状态「${caught.currentStatus ?? '未知'}」，可执行：${
            caught.allowedActions.join('、') || '无'
          }`,
        )
        await loadBatches()
        return
      }
      if (caught.status === 422) {
        const first = caught.details[0]
        ElMessage.error(first ? `${first.field}：${first.reason}` : caught.message)
        return
      }
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

function statusActions(status: CouponConfig['status']): Array<{ label: string; value: string }> {
  switch (status) {
    case 'draft':
      return [
        { label: '启用', value: 'active' },
        { label: '结束', value: 'ended' },
      ]
    case 'active':
      return [
        { label: '暂停', value: 'paused' },
        { label: '结束', value: 'ended' },
      ]
    case 'paused':
      return [
        { label: '启用', value: 'active' },
        { label: '结束', value: 'ended' },
      ]
    default:
      return []
  }
}

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

function windowText(start: string | null, end: string | null): string {
  if (!start && !end) return '不限'
  return `${formatTime(start)} ~ ${formatTime(end)}`
}

onMounted(async () => {
  await Promise.all([load(), loadLevels(), loadBatches()])
})
</script>

<template>
  <div class="coupon-page">
    <div class="page-head">
      <div>
        <h1 class="page-title">优惠券配置</h1>
        <p class="page-desc">维护优惠券草稿、状态与定向发放批次</p>
      </div>
    </div>

    <el-card shadow="never">
      <template #header>
        <div class="card-header">
          <span>优惠券配置</span>
          <div class="tools">
            <el-select v-model="statusFilter" clearable placeholder="全部状态" style="width: 140px" @change="load">
              <el-option label="草稿" value="draft" />
              <el-option label="启用中" value="active" />
              <el-option label="已暂停" value="paused" />
              <el-option label="已结束" value="ended" />
            </el-select>
            <el-button type="primary" @click="openCreate">新建优惠券</el-button>
          </div>
        </div>
      </template>

      <TableSkeleton v-if="loading && items.length === 0" :rows="5" :columns="couponSkeletonColumns" />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0">
        <template #description>
          <p>还没有优惠券</p>
          <p class="el-empty__desc">新建优惠券草稿并配置面额、门槛与有效期</p>
        </template>
        <el-button type="primary" @click="openCreate">新建优惠券</el-button>
      </el-empty>

      <template v-else>
        <el-table :data="items" v-loading="loading" row-key="coupon_id">
          <el-table-column prop="name" label="名称" min-width="160" show-overflow-tooltip />
          <el-table-column label="类型" width="90">
            <template #default="{ row }">{{ couponKindLabel(row.kind) }}</template>
          </el-table-column>
          <el-table-column label="面额" width="100" align="right">
            <template #default="{ row }">{{ formatCent(row.face_cent) }}</template>
          </el-table-column>
          <el-table-column label="门槛" width="100" align="right">
            <template #default="{ row }">{{ formatCent(row.threshold_cent) }}</template>
          </el-table-column>
          <el-table-column label="总量/已发/余量" width="150" align="center">
            <template #default="{ row }">{{ row.total_qty }} / {{ row.issued_qty }} / {{ row.remaining_qty }}</template>
          </el-table-column>
          <el-table-column prop="per_user_limit" label="每人限领" width="90" align="right" />
          <el-table-column label="领取窗口" width="190" show-overflow-tooltip>
            <template #default="{ row }">{{ windowText(row.claim_start_at, row.claim_end_at) }}</template>
          </el-table-column>
          <el-table-column label="有效期" width="190" show-overflow-tooltip>
            <template #default="{ row }">{{ windowText(row.valid_from, row.valid_to) }}</template>
          </el-table-column>
          <el-table-column label="适用等级" width="120">
            <template #default="{ row }">{{ row.level_ids.join('、') || '—' }}</template>
          </el-table-column>
          <el-table-column label="状态" width="90">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ couponStatusLabel(row.status) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="150" fixed="right">
            <template #default="{ row }">
              <el-button
                v-for="action in statusActions(row.status)"
                :key="action.value"
                link
                type="primary"
                size="small"
                @click="changeStatus(row, action.value)"
              >
                {{ action.label }}
              </el-button>
              <span v-if="statusActions(row.status).length === 0" class="hint">已结束</span>
            </template>
          </el-table-column>
        </el-table>

        <div class="pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next"
            @current-change="(next: number) => { page = next; load() }"
          />
        </div>
      </template>
    </el-card>

    <el-dialog v-model="dialogVisible" title="新建优惠券" width="620px">
      <el-form ref="formRef" :model="form" :rules="rules" label-width="110px">
        <el-form-item label="名称" prop="name">
          <el-input v-model="form.name" maxlength="40" show-word-limit />
        </el-form-item>
        <el-form-item label="类型">
          <el-radio-group v-model="form.kind">
            <el-radio value="threshold">满减</el-radio>
            <el-radio value="no_threshold">无门槛</el-radio>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="面额（元）" prop="faceYuan">
          <el-input v-model="form.faceYuan" placeholder="例如 10 或 9.90" />
        </el-form-item>
        <el-form-item label="门槛（元）">
          <el-input v-model="form.thresholdYuan" placeholder="0 表示无门槛" />
        </el-form-item>
        <el-form-item label="发放总量">
          <el-input-number v-model="form.totalQty" :min="1" :max="1000000" />
        </el-form-item>
        <el-form-item label="每人限领">
          <el-input-number v-model="form.perUserLimit" :min="1" :max="100" />
        </el-form-item>
        <el-form-item label="领取窗口">
          <el-date-picker
            v-model="form.claimWindow"
            type="datetimerange"
            value-format="YYYY-MM-DDTHH:mm:ssZ"
            start-placeholder="开始"
            end-placeholder="结束"
            style="width: 100%"
          />
        </el-form-item>
        <el-form-item label="有效期" prop="validWindow">
          <el-date-picker
            v-model="form.validWindow"
            type="datetimerange"
            value-format="YYYY-MM-DDTHH:mm:ssZ"
            start-placeholder="开始"
            end-placeholder="结束"
            style="width: 100%"
          />
        </el-form-item>
        <el-form-item label="适用等级">
          <el-select
            v-if="!levelsUnavailable"
            v-model="form.levelIds"
            multiple
            filterable
            placeholder="选择等级（至少一个）"
            style="width: 100%"
          >
            <el-option v-for="level in levels" :key="level.level_id" :label="level.name" :value="level.level_id" />
          </el-select>
          <el-input
            v-else
            v-model="form.manualLevelIds"
            placeholder="无 customer.view 权限，请手工填等级 id，逗号分隔"
          />
        </el-form-item>
        <el-form-item label="适用分类">
          <el-input v-model="form.categoryIds" placeholder="分类 id，逗号分隔；留空表示全场" />
        </el-form-item>
        <el-form-item label="适用 SKU">
          <el-input v-model="form.skuIds" placeholder="SKU id，逗号分隔；留空表示全场" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="dialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="submitting" @click="submit">创建草稿</el-button>
      </template>
    </el-dialog>

    <el-card shadow="never" style="margin-top: 16px">
      <template #header>
        <div class="card-header">
          <span>定向发放批次</span>
          <div class="tools">
            <el-select
              v-model="batchCouponFilter"
              clearable
              placeholder="全部券"
              style="width: 220px"
              @change="() => { batchPage = 1; loadBatches() }"
            >
              <el-option
                v-for="coupon in items"
                :key="coupon.coupon_id"
                :label="`#${coupon.coupon_id} ${coupon.name}（余 ${coupon.remaining_qty}）`"
                :value="coupon.coupon_id"
              />
            </el-select>
            <el-select
              v-model="batchStatusFilter"
              clearable
              placeholder="全部状态"
              style="width: 140px"
              @change="() => { batchPage = 1; loadBatches() }"
            >
              <el-option label="已发放" value="issued" />
              <el-option label="已撤回" value="withdrawn" />
            </el-select>
            <el-button @click="loadBatches">刷新批次</el-button>
            <el-button v-if="canEditMarketing()" type="primary" @click="openBatchDialog">
              新建发放
            </el-button>
          </div>
        </div>
      </template>

      <TableSkeleton v-if="batchLoading && batches.length === 0" :rows="5" :columns="batchSkeletonColumns" />

      <el-alert
        v-else-if="batchError"
        type="error"
        :closable="false"
        show-icon
        :title="batchError.message"
      >
        <div class="error-body">
          <span>{{ batchError.code }}</span>
          <span v-if="batchError.requestId">request_id：{{ batchError.requestId }}</span>
        </div>
      </el-alert>

      <el-empty v-else-if="batches.length === 0">
        <template #description>
          <p>还没有定向发放批次</p>
          <p class="el-empty__desc">选择优惠券后创建定向发放批次，记录发放与撤回计数</p>
        </template>
        <el-button v-if="canEditMarketing()" type="primary" @click="openBatchDialog">新建发放</el-button>
        <el-button v-else type="primary" @click="loadBatches">刷新</el-button>
      </el-empty>

      <template v-else>
        <el-table :data="batches" v-loading="batchLoading" row-key="batch_no">
          <el-table-column prop="batch_no" label="批次号" width="180" />
          <el-table-column prop="coupon_id" label="券 ID" width="80" align="right" />
          <el-table-column label="目标" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ targetText(row) }}</template>
          </el-table-column>
          <el-table-column label="发放计数" width="200">
            <template #default="{ row }">{{ batchCountsSummary(row) }}</template>
          </el-table-column>
          <el-table-column label="撤回计数" min-width="230" show-overflow-tooltip>
            <template #default="{ row }">{{ batchWithdrawSummary(row) }}</template>
          </el-table-column>
          <el-table-column label="状态" width="90">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ batchStatusLabel(row.status) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="创建时间" width="180">
            <template #default="{ row }">{{ formatBatchTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="canEditMarketing() && canWithdrawBatch(row)"
                link
                type="danger"
                size="small"
                @click="withdrawBatch(row)"
              >
                撤回
              </el-button>
              <span v-else class="hint">—</span>
            </template>
          </el-table-column>
        </el-table>

        <div class="pager">
          <el-pagination
            :current-page="batchPage"
            :page-size="PAGE_SIZE"
            :total="batchTotal"
            layout="total, prev, pager, next"
            @current-change="(next: number) => { batchPage = next; loadBatches() }"
          />
        </div>
      </template>
    </el-card>

    <el-dialog v-model="batchDialogVisible" title="定向发放优惠券" width="560px">
      <el-form label-width="110px">
        <el-form-item label="选择券" required>
          <el-select v-model="batchForm.couponId" filterable placeholder="选择已启用的券" style="width: 100%">
            <el-option
              v-for="coupon in items"
              :key="coupon.coupon_id"
              :label="`#${coupon.coupon_id} ${coupon.name}（余 ${coupon.remaining_qty}，每人限 ${coupon.per_user_limit}）`"
              :value="coupon.coupon_id"
            />
          </el-select>
        </el-form-item>
        <el-form-item label="目标类型" required>
          <el-radio-group v-model="batchForm.targetType">
            <el-radio value="customers">客户名单</el-radio>
            <el-radio value="level">客户等级</el-radio>
            <el-radio value="group">客户分组</el-radio>
          </el-radio-group>
        </el-form-item>
        <el-form-item v-if="batchForm.targetType === 'customers'" label="客户 id" required>
          <el-input
            v-model="batchForm.customerIdsText"
            type="textarea"
            :rows="3"
            placeholder="多个客户 id 用逗号/空格/换行分隔，重复自动去重"
          />
        </el-form-item>
        <el-form-item v-else :label="batchForm.targetType === 'level' ? '等级 id' : '分组名'" required>
          <el-input
            v-model="batchForm.targetRef"
            :placeholder="batchForm.targetType === 'level' ? '例如 1' : '客户分组名（精确匹配）'"
          />
        </el-form-item>
        <el-form-item label="目标说明">
          <span class="hint">
            非 approved、等级不在券适用等级内或已达每人限领（不含已作废）的客户计入失败名额；发放时按目标人数整批预扣可发余量，撤回只回补失败名额。
          </span>
        </el-form-item>
        <el-form-item label="发放预览">
          <div class="preview-box">
            <el-button size="small" :loading="batchPreviewLoading" @click="previewBatch">
              预览命中
            </el-button>
            <span class="hint">先只读预览（不写库、不占名额），余量足够后才可确认发放。</span>
            <template v-if="batchPreview">
              <div class="preview-line" data-testid="batch-preview">
                命中人数 {{ batchPreview.target_count }} ｜ 预计发券量
                {{ batchPreview.expected_issue_count }} ｜ 跳过 {{ batchPreview.skip_total_count }}
                （非 approved {{ batchPreview.skip_status_count }} / 等级不符或未设等级
                {{ batchPreview.skip_level_count }} / 已达限领 {{ batchPreview.skip_limit_count }}）
              </div>
              <div class="preview-line" data-testid="batch-preview-quota">
                当前余量 {{ batchPreview.remaining_qty }} ｜ 整批预扣需 {{ batchPreview.required_qty }} ｜
                {{
                  batchPreview.sufficient
                    ? '余量足够'
                    : `余量不足（缺口 ${batchPreview.shortage_qty}）`
                }}
              </div>
            </template>
          </div>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="batchDialogVisible = false">取消</el-button>
        <el-button
          type="primary"
          :loading="batchSubmitting"
          :disabled="!batchPreview || !batchPreview.sufficient || batchPreviewLoading"
          @click="submitBatch"
        >
          确认发放
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.coupon-page {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.tools {
  display: flex;
  gap: 8px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.preview-box {
  display: flex;
  flex-direction: column;
  gap: 6px;
  align-items: flex-start;
}

.preview-line {
  font-size: 13px;
}

.pager {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  min-height: var(--table-pagination-height);
  margin-top: 12px;
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
