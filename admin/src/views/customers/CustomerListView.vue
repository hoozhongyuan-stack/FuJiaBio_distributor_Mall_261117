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
  fetchLevels,
  setAdminCustomerLevel,
  setAdminCustomerStatus,
  updateAdminCustomer,
} from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type {
  AdminCustomerQuery,
  CustomerDetail,
  CustomerLevel,
  CustomerSummary,
} from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { describeConflict } from '@/utils/errors'
import {
  ACCOUNT_STATUS_FILTERS,
  accountActionable,
  accountStatusText,
  assignableLevels,
  customerStatusTagType,
  fieldErrorsOf,
  formatDateTime,
  paymentMethodsText,
  profileFormIssues,
  salespersonText,
} from './customers'

const PAGE_SIZE = 20
// 默认只列已通过客户：待审核/已驳回只在注册审核页处理，避免误出现启停/调等级操作。
const DEFAULT_STATUS = 'approved'

const skeletonColumns = [
  { span: 220, bar: 70 },
  { span: 110, bar: 60 },
  { span: 140, bar: 75 },
  { span: 110, bar: 55 },
  { span: 100, bar: 50 },
  { span: 140, bar: 70 },
  { span: 100, bar: 50 },
  { span: 220, bar: 65 },
]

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
const detail = ref<CustomerDetail | null>(null)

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

// 调整等级
const levelVisible = ref(false)
const levelSaving = ref(false)
const levelTarget = ref<CustomerSummary | null>(null)
const levelChoice = ref<number | null>(null)
const levelError = ref('')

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
  filters.keyword = ''
  filters.status = DEFAULT_STATUS
  filters.levelId = ''
  page.value = 1
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function changePageSize(next: number): Promise<void> {
  pageSize.value = next
  page.value = 1
  await load()
}

async function openDetail(row: CustomerSummary): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchAdminCustomerDetail(row.customer_id)
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(
        caught.status === 403
          ? '无权查看该客户详情（不在本人客户范围或缺少 customer.view）'
          : `${caught.message}（${caught.code}）`,
      )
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
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    editSaving.value = false
  }
}

function openLevel(row: CustomerSummary): void {
  levelTarget.value = row
  levelChoice.value = null
  levelError.value = ''
  levelVisible.value = true
}

async function submitLevel(): Promise<void> {
  if (!levelTarget.value) return
  levelError.value = ''
  if (!levelChoice.value) {
    levelError.value = '请选择目标等级'
    return
  }
  levelSaving.value = true
  try {
    await setAdminCustomerLevel(levelTarget.value.customer_id, levelChoice.value)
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
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    levelSaving.value = false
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
      ElMessage.error(`${caught.message}（${caught.code}）`)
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
        <span class="blockhead__hint">数据范围由后端注入，条数见分页器</span>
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
        <el-table
          :data="items"
          v-loading="loading"
          row-key="customer_id"
          data-test="customers-table"
        >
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
    <el-dialog v-model="detailVisible" title="客户详情" width="760px">
      <div v-loading="detailLoading" class="detail-body" data-test="customer-detail-dialog">
        <template v-if="detail">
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
        </template>
        <el-empty v-else-if="!detailLoading" description="暂无客户详情" />
      </div>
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
    <el-dialog v-model="levelVisible" title="调整客户等级" width="460px">
      <div class="dialog-stack">
        <div class="dialog-target">{{ levelTarget?.company_name }}（当前等级：{{ levelTarget?.level_name || '—' }}）</div>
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
  gap: 6px;
  min-width: 0;
  white-space: nowrap;
}

.customer-company {
  color: var(--color-text-primary);
  font-weight: 500;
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
  font-weight: 600;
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
