<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  createRecoveryProduct,
  fetchRecoveryProducts,
  setRecoveryProductStatus,
} from '@/api/delivery'
import { ApiError } from '@/api/http'
import type { RecoveryProduct } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { describeConflict } from '@/utils/errors'
import { formatCent, yuanToFen } from '@/utils/money'
import { recoveryStatusLabel } from '@/utils/status'

const skeletonColumns = [
  { span: 160, bar: 72 },
  { span: 100, bar: 55 },
  { span: 140, bar: 62 },
  { span: 100, bar: 50 },
  { span: 120, bar: 45 },
]

const statusFilter = ref('')
const items = ref<RecoveryProduct[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)
const dialogVisible = ref(false)
const submitting = ref(false)
const form = reactive({ name: '', unitName: '', unitPriceYuan: '' })
const fieldErrors = reactive<Record<string, string>>({})

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    items.value = await fetchRecoveryProducts(statusFilter.value || undefined)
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
  form.unitName = ''
  form.unitPriceYuan = ''
  clearFieldErrors()
  dialogVisible.value = true
}

async function submitCreate(): Promise<void> {
  clearFieldErrors()
  if (!form.name.trim()) fieldErrors.name = '名称不能为空'
  if (!form.unitName.trim()) fieldErrors.unit_name = '回收单位不能为空'
  let unitPriceCent = 0
  try {
    unitPriceCent = yuanToFen(form.unitPriceYuan)
    if (unitPriceCent <= 0) throw new Error('must be positive')
  } catch {
    fieldErrors.unit_price_cent = '回收单价必须大于 0，最多两位小数'
  }
  if (Object.keys(fieldErrors).length > 0) return
  submitting.value = true
  try {
    await createRecoveryProduct({
      name: form.name.trim(),
      unit_name: form.unitName.trim(),
      unit_price_cent: unitPriceCent,
    })
    ElMessage.success('回收商品已创建')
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

async function toggleStatus(row: RecoveryProduct): Promise<void> {
  const next = row.status === 'on' ? 'off' : 'on'
  if (next === 'off') {
    try {
      await ElMessageBox.confirm(
        `确认停用回收商品「${row.name}」？停用不影响历史签收快照，但签收时不可再选择。`,
        '停用回收商品',
        { type: 'warning' },
      )
    } catch {
      return
    }
  }
  try {
    await setRecoveryProductStatus(row.recovery_product_id, next)
    ElMessage.success(next === 'off' ? '已停用' : '已启用')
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
  <div class="recovery-view">
    <PageHeader title="回收商品维护" description="仅限货到付款，按回收数量抵扣本单应收款">
      <template #actions>
        <el-button type="primary" @click="openCreate">新建回收商品</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <span class="toolbar-label">档案状态</span>
        <el-select v-model="statusFilter" clearable placeholder="全部状态" style="width: 120px" @change="load">
          <el-option label="启用" value="on" />
          <el-option label="停用" value="off" />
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
          <p>还没有回收商品</p>
          <p class="el-empty__desc">签收时无法登记回收抵扣</p>
        </template>
        <el-button type="primary" @click="openCreate">新建回收商品</el-button>
      </el-empty>

      <el-table v-else :data="items" v-loading="loading" row-key="recovery_product_id">
        <el-table-column prop="name" label="名称" min-width="160" />
        <el-table-column prop="unit_name" label="回收单位" width="100" />
        <el-table-column label="回收单价" width="140" align="right">
          <template #default="{ row }"><span class="num">{{ formatCent(row.unit_price_cent) }}</span> 元</template>
        </el-table-column>
        <el-table-column label="状态" width="100">
          <template #default="{ row }">
            <el-tag :type="row.status === 'on' ? 'success' : 'info'" size="small" disable-transitions>
              {{ recoveryStatusLabel(row.status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="操作" width="120" fixed="right">
          <template #default="{ row }">
            <el-button
              link
              :type="row.status === 'on' ? 'danger' : 'primary'"
              size="small"
              @click="toggleStatus(row)"
            >
              {{ row.status === 'on' ? '停用' : '启用' }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>

      <p class="hint">
        名称唯一、单价必须大于 0（金额到分）；停用不影响历史 `recovery_items` 快照，停用后签收不可再抵扣。
      </p>
    </el-card>

    <el-dialog v-model="dialogVisible" title="新建回收商品" width="440px">
      <el-form label-width="100px">
        <el-form-item label="名称" required :error="fieldErrors.name">
          <el-input v-model="form.name" maxlength="60" />
        </el-form-item>
        <el-form-item label="回收单位" required :error="fieldErrors.unit_name">
          <el-input v-model="form.unitName" maxlength="20" placeholder="例如：个、箱" />
        </el-form-item>
        <el-form-item label="回收单价（元）" required :error="fieldErrors.unit_price_cent">
          <el-input v-model="form.unitPriceYuan" placeholder="例如 1.50" />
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
.recovery-view {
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

.hint {
  margin: 12px 20px 16px;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
