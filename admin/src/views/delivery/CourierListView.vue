<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import { createCourier, fetchCouriers, setCourierStatus } from '@/api/delivery'
import { ApiError } from '@/api/http'
import type { Courier } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { describeConflict } from '@/utils/errors'
import { courierStatusLabel } from '@/utils/status'

const skeletonColumns = [
  { span: 80, bar: 58 },
  { span: 120, bar: 70 },
  { span: 140, bar: 78 },
  { span: 180, bar: 82 },
  { span: 100, bar: 55 },
  { span: 100, bar: 55 },
  { span: 110, bar: 45 },
  { span: 120, bar: 45 },
]

const statusFilter = ref('')
const items = ref<Courier[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)
const dialogVisible = ref(false)
const submitting = ref(false)
const form = reactive({ name: '', phone: '', identityId: '' })
const fieldErrors = reactive<Record<string, string>>({})

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    items.value = await fetchCouriers(statusFilter.value || undefined)
  } catch (caught) {
    if (caught instanceof ApiError) {
      error.value = caught
      items.value = []
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

function openCreate(): void {
  form.name = ''
  form.phone = ''
  form.identityId = ''
  clearFieldErrors()
  dialogVisible.value = true
}

async function submitCreate(): Promise<void> {
  clearFieldErrors()
  if (!form.name.trim()) {
    fieldErrors.name = '姓名不能为空'
  }
  if (!form.phone.trim()) {
    fieldErrors.phone = '手机号不能为空'
  }
  if (fieldErrors.name || fieldErrors.phone) return
  const identityId = form.identityId.trim() ? Number(form.identityId) : null
  if (identityId !== null && (!Number.isInteger(identityId) || identityId <= 0)) {
    fieldErrors.identity_id = '身份 id 必须为正整数'
    return
  }
  submitting.value = true
  try {
    await createCourier({
      name: form.name.trim(),
      phone: form.phone.trim(),
      identity_id: identityId,
    })
    ElMessage.success('配送员档案已创建')
    dialogVisible.value = false
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422) {
        for (const item of caught.details) fieldErrors[item.field] = item.reason
        ElMessage.warning('请检查表单填写')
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

async function toggleStatus(row: Courier): Promise<void> {
  const next = row.status === 'active' ? 'disabled' : 'active'
  if (next === 'disabled' && row.active_task_count > 0) {
    ElMessage.warning(
      `仍有 ${row.active_task_count} 个在途任务，需先转单/签收后才能停用`,
    )
    return
  }
  if (next === 'disabled') {
    try {
      await ElMessageBox.confirm(`确认停用配送员「${row.name}」？停用后不可被派单/抢单。`, '停用配送员', {
        type: 'warning',
      })
    } catch {
      return
    }
  }
  try {
    await setCourierStatus(row.courier_id, next)
    ElMessage.success(next === 'disabled' ? '已停用' : '已启用')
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

onMounted(load)
</script>

<template>
  <div class="courier-list">
    <PageHeader title="配送员档案" description="维护配送员档案与启停状态">
      <template #actions>
        <el-button type="primary" @click="openCreate">新建配送员</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <span class="toolbar-label">档案状态</span>
        <el-select v-model="statusFilter" clearable placeholder="全部状态" style="width: 120px" @change="load">
          <el-option label="在用" value="active" />
          <el-option label="已停用" value="disabled" />
        </el-select>
      </div>

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0">
        <template #description>
          <p>还没有配送员</p>
          <p class="el-empty__desc">新建档案后即可分配配送任务</p>
        </template>
        <el-button type="primary" @click="openCreate">新建配送员</el-button>
      </el-empty>

      <el-table v-else :data="items" v-loading="loading" row-key="courier_id">
        <el-table-column prop="courier_id" label="编号" width="80" />
        <el-table-column prop="name" label="姓名" width="120" />
        <el-table-column prop="phone" label="手机号" width="140" />
        <el-table-column label="绑定微信用户（身份 id）" width="180">
          <template #default="{ row }">{{ row.identity_id ?? '—' }}</template>
        </el-table-column>
        <el-table-column label="档案状态" width="100">
          <template #default="{ row }">
            <el-tag :type="row.status === 'active' ? 'success' : 'info'" size="small" disable-transitions>
              {{ courierStatusLabel(row.status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="身份状态" width="100">
          <template #default="{ row }">
            <el-tag :type="row.identity_status === 'active' ? 'success' : 'danger'" size="small" disable-transitions>
              {{ courierStatusLabel(row.identity_status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="在途任务数" width="110" align="right">
          <template #default="{ row }"><span class="num">{{ row.active_task_count }}</span></template>
        </el-table-column>
        <el-table-column label="操作" width="120" fixed="right">
          <template #default="{ row }">
            <el-button
              link
              :type="row.status === 'active' ? 'danger' : 'primary'"
              size="small"
              @click="toggleStatus(row)"
            >
              {{ row.status === 'active' ? '停用' : '启用' }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>
    </el-card>

    <el-dialog v-model="dialogVisible" title="新建配送员" width="460px">
      <el-form label-width="110px">
        <el-form-item label="姓名" required :error="fieldErrors.name">
          <el-input v-model="form.name" maxlength="30" />
        </el-form-item>
        <el-form-item label="手机号" required :error="fieldErrors.phone">
          <el-input v-model="form.phone" maxlength="20" />
        </el-form-item>
        <el-form-item label="绑定身份 id" :error="fieldErrors.identity_id">
          <el-input v-model="form.identityId" placeholder="留空则按手机号自动确保 courier 身份" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="dialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="submitting" @click="submitCreate">创建</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.courier-list {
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

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}
</style>
