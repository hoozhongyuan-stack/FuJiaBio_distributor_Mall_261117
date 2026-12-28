<script setup lang="ts">
/**
 * 注册审核（PC 后台客户模块 · 注册审核）：
 * 待审核/已通过/已驳回客户列表 + 通过（等级/支付方式/可选业务员）/驳回（必填原因）；
 * 审核结果记录审核时间与操作人（后端 reviewed_by / reviewed_at）。写操作需 `customer.approve`。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import {
  fetchAdminCustomers,
  fetchLevels,
  reviewAdminCustomer,
} from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { AdminCustomerQuery, CustomerLevel, CustomerSummary } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { describeConflict } from '@/utils/errors'
import {
  customerStatusLabel,
  customerStatusTagType,
  fieldErrorsOf,
  formatDateTime,
  reviewFormIssues,
} from './customers'

const PAGE_SIZE = 20
const DEFAULT_STATUS = 'pending'

// 骨架与真实表 10 列同构（注册公司/联系人/手机号/分组/提交时间/审核状态/审核人/审核时间/驳回原因/操作）
const skeletonColumns = [
  { span: 160, bar: 72 },
  { span: 75, bar: 55 },
  { span: 115, bar: 72 },
  { span: 70, bar: 45 },
  { span: 140, bar: 65 },
  { span: 85, bar: 50 },
  { span: 85, bar: 50 },
  { span: 140, bar: 65 },
  { span: 120, bar: 55 },
  { span: 70, bar: 45 },
]

const filters = reactive({ status: DEFAULT_STATUS, keyword: '' })
const page = ref(1)
const total = ref(0)
const items = ref<CustomerSummary[]>([])
const levels = ref<CustomerLevel[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const canApprove = () => hasPermission('customer.approve')

/** 空态主操作按有无筛选切换：有筛选给「清空筛选」，无筛选给「刷新」。 */
const hasActiveFilters = computed(
  () => Boolean(filters.keyword.trim()) || filters.status !== DEFAULT_STATUS,
)

const reviewVisible = ref(false)
const reviewSaving = ref(false)
const reviewTarget = ref<CustomerSummary | null>(null)
const reviewForm = reactive<{
  decision: 'approve' | 'reject'
  levelId: number | null
  paymentMethods: string[]
  rejectReason: string
}>({
  decision: 'approve',
  levelId: null,
  paymentMethods: ['cod'],
  rejectReason: '',
})
const reviewFieldErrors = reactive<Record<string, string>>({})
const reviewConflict = ref('')

function clearErrors(): void {
  for (const key of Object.keys(reviewFieldErrors)) delete reviewFieldErrors[key]
}

async function loadLevels(): Promise<void> {
  try {
    const res = await fetchLevels(true)
    levels.value = res.items
  } catch {
    levels.value = []
  }
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const query: AdminCustomerQuery = {
      status: filters.status || undefined,
      keyword: filters.keyword.trim() || undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    }
    const res = await fetchAdminCustomers(query)
    items.value = res.items
    total.value = res.page.total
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
  await load()
}

async function reset(): Promise<void> {
  filters.status = DEFAULT_STATUS
  filters.keyword = ''
  page.value = 1
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

function openReview(row: CustomerSummary): void {
  reviewTarget.value = row
  reviewForm.decision = 'approve'
  reviewForm.levelId = levels.value.find((level) => level.active)?.level_id ?? null
  reviewForm.paymentMethods = ['cod']
  reviewForm.rejectReason = ''
  reviewConflict.value = ''
  clearErrors()
  reviewVisible.value = true
}

async function submitReview(): Promise<void> {
  if (!reviewTarget.value) return
  clearErrors()
  reviewConflict.value = ''
  const issues = reviewFormIssues(reviewForm)
  for (const issue of issues) reviewFieldErrors[issue.field] = issue.reason
  if (issues.length > 0) return

  reviewSaving.value = true
  try {
    const payload =
      reviewForm.decision === 'approve'
        ? {
            decision: 'approve' as const,
            level_id: reviewForm.levelId ?? undefined,
            payment_methods: reviewForm.paymentMethods,
          }
        : {
            decision: 'reject' as const,
            reject_reason: reviewForm.rejectReason.trim(),
          }
    const result = await reviewAdminCustomer(reviewTarget.value.customer_id, payload)
    const operator = result.reviewed_by_name ? `，审核人 ${result.reviewed_by_name}` : ''
    ElMessage.success(
      `${reviewForm.decision === 'approve' ? '已通过审核' : '已驳回申请'}${operator}`,
    )
    reviewVisible.value = false
    await load()
  } catch (caught) {
    const conflict = describeConflict(caught)
    if (conflict) {
      reviewConflict.value = conflict.message
      await load()
      return
    }
    const fields = fieldErrorsOf(caught)
    if (Object.keys(fields).length > 0) {
      Object.assign(reviewFieldErrors, fields)
      ElMessage.warning('请检查表单填写')
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    reviewSaving.value = false
  }
}

onMounted(async () => {
  await Promise.all([loadLevels(), load()])
})
</script>

<template>
  <div class="registration-review-view">
    <PageHeader title="注册审核" description="待审核客户的通过/驳回；记录审核时间与操作人">
      <template #actions>
        <el-button :loading="loading" data-test="reviews-refresh" @click="load">刷新</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">注册申请</span>
        <span class="blockhead__hint">默认展示待审核；审核通过需等级与支付方式，驳回需原因</span>
      </div>

      <el-form class="card-toolbar" inline @submit.prevent="search">
        <el-form-item label="审核状态">
          <el-select
            v-model="filters.status"
            clearable
            placeholder="全部状态"
            style="width: 140px"
            data-test="reviews-status"
          >
            <el-option label="待审核" value="pending" />
            <el-option label="已通过" value="approved" />
            <el-option label="已驳回" value="rejected" />
          </el-select>
        </el-form-item>
        <el-form-item label="关键词">
          <el-input
            v-model="filters.keyword"
            placeholder="公司 / 联系人 / 手机号"
            clearable
            style="width: 220px"
            data-test="reviews-keyword"
          />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" data-test="reviews-search" @click="search">
            查询
          </el-button>
          <el-button data-test="reviews-reset" @click="reset">重置</el-button>
        </el-form-item>
      </el-form>

      <div v-if="forbidden || error" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看注册审核（需要 customer.view 授权项）"
          data-test="reviews-forbidden"
        />
        <el-alert
          v-else-if="error"
          type="error"
          :closable="false"
          show-icon
          :title="error.message"
          data-test="reviews-error"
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
        <el-empty data-test="reviews-empty">
          <template #description>
            <template v-if="hasActiveFilters">
              <p>暂无符合条件的注册申请</p>
              <p class="el-empty__desc">试试切换审核状态或调整关键词</p>
            </template>
            <template v-else>
              <p>暂无待审核的注册申请</p>
              <p class="el-empty__desc">客户提交注册后会出现在这里</p>
            </template>
          </template>
          <el-button v-if="hasActiveFilters" type="primary" @click="reset">清空筛选条件</el-button>
          <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
        </el-empty>
      </div>

      <template v-else-if="!forbidden && !error">
        <el-table
          :data="items"
          v-loading="loading"
          row-key="customer_id"
          data-test="reviews-table"
        >
          <el-table-column label="注册公司" min-width="160">
            <template #default="{ row }">
              <div class="company-cell">
                <span class="company-name">{{ row.company_name }}</span>
                <span v-if="row.store_short_name" class="company-sub">{{ row.store_short_name }}</span>
              </div>
            </template>
          </el-table-column>
          <el-table-column prop="contact_name" label="联系人" min-width="75" />
          <el-table-column prop="phone" label="手机号" min-width="115" />
          <el-table-column label="分组" min-width="70">
            <template #default="{ row }">{{ row.group_name || '—' }}</template>
          </el-table-column>
          <el-table-column label="提交时间" min-width="140">
            <template #default="{ row }">{{ formatDateTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="审核状态" min-width="85">
            <template #default="{ row }">
              <el-tag size="small" :type="customerStatusTagType(row.status)">
                {{ customerStatusLabel(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="审核人" min-width="85">
            <template #default="{ row }">{{ row.reviewed_by_name || '—' }}</template>
          </el-table-column>
          <el-table-column label="审核时间" min-width="140">
            <template #default="{ row }">{{ formatDateTime(row.reviewed_at) }}</template>
          </el-table-column>
          <el-table-column label="驳回原因" min-width="120">
            <template #default="{ row }">{{ row.reject_reason || '—' }}</template>
          </el-table-column>
          <el-table-column label="操作" width="70" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="row.status === 'pending' && canApprove()"
                link
                type="primary"
                size="small"
                data-test="review-open"
                @click="openReview(row)"
              >
                审核
              </el-button>
              <span v-else class="muted">—</span>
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

    <el-dialog v-model="reviewVisible" title="注册审核" width="560px">
      <div v-if="reviewTarget" class="review-body" data-test="review-dialog">
        <div class="review-target">
          <b>{{ reviewTarget.company_name }}</b>
          <span class="muted">{{ reviewTarget.contact_name }} · {{ reviewTarget.phone }}</span>
        </div>
        <el-radio-group v-model="reviewForm.decision" data-test="review-decision">
          <el-radio value="approve">审核通过</el-radio>
          <el-radio value="reject">驳回申请</el-radio>
        </el-radio-group>

        <template v-if="reviewForm.decision === 'approve'">
          <el-form label-width="100px">
            <el-form-item label="客户等级" required :error="reviewFieldErrors.level_id">
              <el-select v-model="reviewForm.levelId" placeholder="选择启用中的等级" style="width: 100%" data-test="review-level">
                <el-option
                  v-for="level in levels"
                  :key="level.level_id"
                  :label="level.name"
                  :value="level.level_id"
                />
              </el-select>
            </el-form-item>
            <el-form-item label="支付方式" required :error="reviewFieldErrors.payment_methods">
              <el-checkbox-group v-model="reviewForm.paymentMethods" data-test="review-payments">
                <el-checkbox value="cod">货到付款</el-checkbox>
                <el-checkbox value="online">在线支付</el-checkbox>
              </el-checkbox-group>
            </el-form-item>
          </el-form>
        </template>
        <template v-else>
          <el-form label-width="100px">
            <el-form-item label="驳回原因" required :error="reviewFieldErrors.reject_reason">
              <el-input
                v-model="reviewForm.rejectReason"
                type="textarea"
                :rows="3"
                maxlength="200"
                show-word-limit
                placeholder="驳回时必须填写原因，客户可查看并重新申请"
                data-test="review-reason"
              />
            </el-form-item>
          </el-form>
        </template>

        <el-alert v-if="reviewConflict" type="warning" :closable="false" :title="reviewConflict" data-test="review-conflict" />
        <p class="muted">
          审核通过后客户才可查看采购价格；审核结果会记录审核时间与操作人，并在客户详情展示。
        </p>
      </div>
      <template #footer>
        <el-button @click="reviewVisible = false">取消</el-button>
        <el-button type="primary" :loading="reviewSaving" data-test="review-submit" @click="submitReview">
          {{ reviewForm.decision === 'approve' ? '确认通过' : '确认驳回' }}
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.registration-review-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.company-cell {
  display: flex;
  align-items: baseline;
  gap: 6px;
  min-width: 0;
  white-space: nowrap;
}

.company-name {
  color: var(--color-text-primary);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
}

.company-sub {
  flex: none;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.review-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.review-target {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
</style>
