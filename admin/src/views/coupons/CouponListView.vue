<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'
import type { FormInstance, FormRules } from 'element-plus'

import { changeCouponStatus, createCoupon, fetchCoupons, fetchLevels } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { CouponConfig, CustomerLevel } from '@/api/types'
import { formatCent, yuanToFen } from '@/utils/money'
import { couponKindLabel, couponStatusLabel } from '@/utils/status'

const PAGE_SIZE = 20

const router = useRouter()

const items = ref<CouponConfig[]>([])
const total = ref(0)
const page = ref(1)
const statusFilter = ref('')
const loading = ref(false)
const error = ref<ApiError | null>(null)

const levels = ref<CustomerLevel[]>([])
const levelsUnavailable = ref(false)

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
  await Promise.all([load(), loadLevels()])
})
</script>

<template>
  <div class="coupon-page">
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

      <el-skeleton v-if="loading" :rows="5" animated />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0" description="还没有优惠券">
        <el-button type="primary" @click="openCreate">新建优惠券</el-button>
      </el-empty>

      <template v-else>
        <el-table :data="items" border stripe row-key="coupon_id">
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
          <el-table-column label="领取窗口" width="190">
            <template #default="{ row }">{{ windowText(row.claim_start_at, row.claim_end_at) }}</template>
          </el-table-column>
          <el-table-column label="有效期" width="190">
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
  </div>
</template>

<style scoped>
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
  font-size: 12px;
}

.pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}

.hint {
  color: #8a919f;
  font-size: 12px;
}
</style>
