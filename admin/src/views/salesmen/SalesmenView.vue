<script setup lang="ts">
/**
 * 业务员档案（B4/S3）：列表筛选分页、新建/编辑档案、启停。
 *
 * 复用员工身份体系（不建独立账号）：本页不提供「新增账号 / 重置密码」入口。
 * 停用后档案行置灰，指派入口置灰并给出原因；既有客户归属保留。
 */
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  createSalesman,
  fetchSalesmen,
  setSalesmanStatus,
  updateSalesman,
} from '@/api/salesmen'
import type { SalesmanStatus, Salesperson } from '@/api/salesmen'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import type { ChangeItem } from '@/utils/changes'
import { describeConflict, errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  assignDisabledReason,
  canAssignSalesman,
  salesmanFormFrom,
  salesmanChanges,
  salesmanPayload,
  salesmanStatusChanges,
  salesmanStatusLabel,
  salesmanStatusTagType,
  validateSalesmanForm,
} from './salesmen'
import type { SalesmanForm } from './salesmen'

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 120, bar: 65 },
  { span: 130, bar: 78 },
  { span: 140, bar: 70 },
  { span: 180, bar: 80 },
  { span: 90, bar: 50 },
  { span: 90, bar: 50 },
  { span: 140, bar: 60 },
  { span: 200, bar: 80 },
]

const statusFilter = ref<'' | SalesmanStatus>('')
const page = ref(1)
const pageSize = ref(PAGE_SIZE)
const total = ref(0)
const items = ref<Salesperson[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权维护业务员档案，请联系管理员开通权限'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchSalesmen({
      status: statusFilter.value || undefined,
      page: page.value,
      page_size: pageSize.value,
    })
    items.value = res.items
    total.value = res.meta.total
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

function reload(): void {
  page.value = 1
  void load()
}

function onPageChange(next: number): void {
  page.value = next
  void load()
}

function onPageSizeChange(next: number): void {
  pageSize.value = next
  page.value = 1
  void load()
}

function rowClassName({ row }: { row: Salesperson }): string {
  return row.status === 'disabled' ? 'row-disabled' : ''
}

function openAssign(row: Salesperson): void {
  if (!canAssignSalesman(row)) {
    ElMessage.warning(assignDisabledReason(row))
    return
  }
  ElMessage.info('请在「客户管理 → 变更归属」中填写目标业务员 id 完成指派')
}

// ---------------------------------------------------------------- 新建/编辑

const formVisible = ref(false)
const editing = ref<Salesperson | null>(null)
const form = reactive<SalesmanForm>({ name: '', phone: '', regionText: '', remark: '' })
const fieldErrors = reactive<Record<string, string>>({})

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function openCreate(): void {
  editing.value = null
  form.name = ''
  form.phone = ''
  form.regionText = ''
  form.remark = ''
  clearFieldErrors()
  formVisible.value = true
}

function openEdit(row: Salesperson): void {
  editing.value = row
  Object.assign(form, salesmanFormFrom(row))
  clearFieldErrors()
  formVisible.value = true
}

const confirmVisible = ref(false)
const confirmTitle = ref('')
const confirmChanges = ref<ChangeItem[]>([])
const confirmError = ref('')
const confirmDetail = ref('')
const confirmLoading = ref(false)
const confirmText = ref('确认提交')
const confirmType = ref<'primary' | 'danger'>('primary')
const confirmNote = ref('')
const pending = ref<
  | { kind: 'save'; editing: Salesperson | null; form: SalesmanForm }
  | { kind: 'status'; target: Salesperson; next: SalesmanStatus }
  | null
>(null)

function submitForm(): void {
  clearFieldErrors()
  const issues = validateSalesmanForm(form)
  if (Object.keys(issues).length > 0) {
    Object.assign(fieldErrors, issues)
    return
  }
  const changes = salesmanChanges(editing.value, form)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的变更')
    return
  }
  pending.value = {
    kind: 'save',
    editing: editing.value,
    form: { ...form },
  }
  confirmTitle.value = editing.value ? '确认保存业务员档案变更' : '确认新建业务员档案'
  confirmChanges.value = changes
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = editing.value ? '确认保存' : '确认新建'
  confirmType.value = 'primary'
  confirmNote.value = editing.value
    ? '仅修改档案资料，不改登录手机号与密码。'
    : '按手机号复用/新建 salesperson 身份并建档；不创建独立登录账号。'
  confirmVisible.value = true
}

function askToggleStatus(row: Salesperson): void {
  const next: SalesmanStatus = row.status === 'active' ? 'disabled' : 'active'
  pending.value = { kind: 'status', target: row, next }
  confirmTitle.value = next === 'disabled' ? '确认停用业务员档案' : '确认启用业务员档案'
  confirmChanges.value = salesmanStatusChanges(row, next)
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = next === 'disabled' ? '确认停用' : '确认启用'
  confirmType.value = next === 'disabled' ? 'danger' : 'primary'
  confirmNote.value =
    next === 'disabled'
      ? '停用后不可再指派新客户；既有客户归属与历史单据保持不变，绑定身份旧会话失效。'
      : '启用后恢复可指派状态。'
  confirmVisible.value = true
}

async function confirmAction(): Promise<void> {
  const action = pending.value
  if (!action) return
  confirmLoading.value = true
  confirmError.value = ''
  confirmDetail.value = ''
  try {
    if (action.kind === 'save') {
      const key = newIdempotencyKey('salesman-save')
      if (action.editing) {
        await updateSalesman(action.editing.salesperson_id, salesmanPayload(action.form), key)
        ElMessage.success('业务员档案已更新')
      } else {
        await createSalesman(salesmanPayload(action.form), key)
        ElMessage.success('业务员档案已创建')
      }
      confirmVisible.value = false
      formVisible.value = false
    } else {
      await setSalesmanStatus(
        action.target.salesperson_id,
        action.next,
        newIdempotencyKey('salesman-status'),
      )
      ElMessage.success(action.next === 'disabled' ? '业务员已停用' : '业务员已启用')
      confirmVisible.value = false
    }
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 409) {
        const conflict = describeConflict(caught)
        confirmError.value = conflict ? conflict.message : errorText(caught)
        confirmDetail.value = technicalDetail(caught)
        await load()
        return
      }
      if (caught.status === 422) {
        for (const item of caught.details) fieldErrors[item.field] = humanizeReason(item.reason)
      }
      confirmError.value = errorText(caught)
      confirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    confirmLoading.value = false
  }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="salesmen-view">
    <PageHeader title="业务员档案" description="复用员工身份体系维护业务员资料与启停；不建独立账号">
      <template #actions>
        <el-button type="primary" data-test="salesman-create" @click="openCreate">
          新建业务员档案
        </el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <span class="toolbar-label">档案状态</span>
        <el-select
          v-model="statusFilter"
          clearable
          placeholder="全部状态"
          style="width: 140px"
          data-test="salesman-status-filter"
          @change="reload"
        >
          <el-option label="启用中" value="active" />
          <el-option label="已停用" value="disabled" />
        </el-select>
      </div>

      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="当前账号无权访问业务员档案"
      >
        请联系管理员确认是否已开通业务员档案维护权限。
      </el-alert>
      <ErrorState
        v-else-if="error"
        title="业务员档案加载失败"
        :error="error"
        @retry="load"
      />

      <TableSkeleton v-if="loading && items.length === 0" :rows="6" :columns="skeletonColumns" />

      <el-empty
        v-else-if="!forbidden && !error && items.length === 0"
      >
        <template #description>
          <p class="empty-title">还没有业务员档案</p>
          <p class="el-empty__desc">新建档案后即可在客户归属中指派业务员</p>
        </template>
        <el-button type="primary" data-test="salesman-empty-create" @click="openCreate">
          新建业务员档案
        </el-button>
      </el-empty>

      <el-table
        v-else-if="!forbidden && !error"
        :data="items"
        v-loading="loading"
        row-key="salesperson_id"
        :row-class-name="rowClassName"
        data-test="salesman-table"
      >
        <el-table-column prop="name" label="姓名" width="120" />
        <el-table-column prop="phone" label="手机号" width="140">
          <template #default="{ row }"><span class="num">{{ row.phone }}</span></template>
        </el-table-column>
        <el-table-column prop="region_text" label="负责区域" min-width="140">
          <template #default="{ row }">{{ row.region_text || '—' }}</template>
        </el-table-column>
        <el-table-column prop="remark" label="备注" min-width="160">
          <template #default="{ row }">{{ row.remark || '—' }}</template>
        </el-table-column>
        <el-table-column label="档案状态" width="100">
          <template #default="{ row }">
            <el-tag :type="salesmanStatusTagType(row.status)" size="small" disable-transitions>
              {{ salesmanStatusLabel(row.status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="身份状态" width="100">
          <template #default="{ row }">
            <el-tag :type="salesmanStatusTagType(row.identity_status)" size="small" disable-transitions>
              {{ salesmanStatusLabel(row.identity_status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="更新时间" width="190">
          <template #default="{ row }">{{ formatDateTime(row.updated_at) }}</template>
        </el-table-column>
        <el-table-column label="操作" width="240" fixed="right">
          <template #default="{ row }">
            <el-button link type="primary" size="small" @click="openEdit(row)">编辑</el-button>
            <el-button
              link
              :type="row.status === 'active' ? 'danger' : 'primary'"
              size="small"
              :data-test="`salesman-toggle-${row.salesperson_id}`"
              @click="askToggleStatus(row)"
            >
              {{ row.status === 'active' ? '停用' : '启用' }}
            </el-button>
            <el-button
              link
              type="primary"
              size="small"
              :disabled="!canAssignSalesman(row)"
              :title="canAssignSalesman(row) ? '去客户管理变更归属' : assignDisabledReason(row)"
              :data-test="`salesman-assign-${row.salesperson_id}`"
              @click="openAssign(row)"
            >
              指派客户
            </el-button>
            <span
              v-if="!canAssignSalesman(row)"
              class="assign-reason"
              :data-test="`salesman-assign-reason-${row.salesperson_id}`"
            >
              {{ assignDisabledReason(row) }}
            </span>
          </template>
        </el-table-column>
      </el-table>

      <div v-if="!forbidden && !error" class="list-pager">
        <el-pagination
          :current-page="page"
          :page-size="pageSize"
          :page-sizes="[20, 50, 100]"
          :total="total"
          layout="total, sizes, prev, pager, next"
          @current-change="onPageChange"
          @size-change="onPageSizeChange"
        />
      </div>

      <p class="hint">
        本页只维护业务员档案资料与启停，不提供新增账号或重置密码入口；停用后指派入口置灰，既有客户归属保留。
      </p>
    </el-card>

    <el-dialog
      v-model="formVisible"
      :title="editing ? '编辑业务员档案' : '新建业务员档案'"
      width="480px"
      :close-on-click-modal="false"
    >
      <el-form label-width="96px">
        <el-form-item label="姓名" required :error="fieldErrors.name">
          <el-input v-model="form.name" maxlength="50" data-test="salesman-form-name" />
        </el-form-item>
        <el-form-item label="手机号" required :error="fieldErrors.phone">
          <el-input v-model="form.phone" maxlength="20" data-test="salesman-form-phone" />
        </el-form-item>
        <el-form-item label="负责区域" :error="fieldErrors.region_text">
          <el-input v-model="form.regionText" maxlength="100" data-test="salesman-form-region" />
        </el-form-item>
        <el-form-item label="备注" :error="fieldErrors.remark">
          <el-input
            v-model="form.remark"
            type="textarea"
            :rows="3"
            maxlength="500"
            data-test="salesman-form-remark"
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="formVisible = false">取消</el-button>
        <el-button type="primary" data-test="salesman-form-submit" @click="submitForm">
          {{ editing ? '保存' : '创建' }}
        </el-button>
      </template>
    </el-dialog>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      :title="confirmTitle"
      :changes="confirmChanges"
      :loading="confirmLoading"
      :error="confirmError"
      :error-detail="confirmDetail"
      :confirm-text="confirmText"
      :confirm-type="confirmType"
      :note="confirmNote"
      @confirm="confirmAction"
    />
  </div>
</template>

<style scoped>
.salesmen-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.toolbar-label {
  color: var(--color-text-secondary);
  font-size: var(--font-body-strong-size);
  font-weight: var(--font-body-strong-weight);
  line-height: var(--font-body-strong-line-height);
}

.hint {
  margin: var(--space-3) var(--space-5) var(--space-4);
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.assign-reason {
  display: block;
  margin-top: var(--space-1);
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  white-space: normal;
}

:deep(.row-disabled) {
  color: var(--color-text-disabled);
  background: var(--color-bg-disabled);
}

:deep(.row-disabled td) {
  color: var(--color-text-disabled);
}
</style>
