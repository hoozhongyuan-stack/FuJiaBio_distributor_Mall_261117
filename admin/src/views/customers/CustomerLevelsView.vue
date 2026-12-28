<script setup lang="ts">
/**
 * 客户等级（PC 后台客户模块 · 客户等级）：
 * 等级定义（名称/默认折扣/排序/启停）+ 已通过客户数 + 商品等级价引用数；
 * 与商品等级价共用 `customer_levels`（sku_level_prices）；客户专属价在客户详情页签维护。
 * 读需 `customer.view`，写需 `customer.edit`。
 */
import { onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import { fetchLevels, upsertCustomerLevel } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { CustomerLevel } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import {
  discountInputValue,
  discountText,
  fieldErrorsOf,
  levelFormIssues,
  levelPayload,
} from './customers'

const skeletonColumns = [
  { span: 80, bar: 45 },
  { span: 180, bar: 65 },
  { span: 120, bar: 55 },
  { span: 150, bar: 65 },
  { span: 140, bar: 60 },
  { span: 100, bar: 50 },
  { span: 160, bar: 55 },
]

const items = ref<CustomerLevel[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const canEdit = () => hasPermission('customer.edit')

const dialogVisible = ref(false)
const saving = ref(false)
const editing = ref<CustomerLevel | null>(null)
const form = reactive({ name: '', discount: '10', sortNo: '1' })
const fieldErrors = reactive<Record<string, string>>({})

function clearErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchLevels(false)
    items.value = res.items
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      items.value = []
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

function openCreate(): void {
  editing.value = null
  form.name = ''
  form.discount = '10'
  form.sortNo = String(items.value.length + 1)
  clearErrors()
  dialogVisible.value = true
}

function openEdit(level: CustomerLevel): void {
  editing.value = level
  form.name = level.name
  form.discount = discountInputValue(level.discount_bps)
  form.sortNo = String(level.sort_no)
  clearErrors()
  dialogVisible.value = true
}

async function submit(): Promise<void> {
  clearErrors()
  const issues = levelFormIssues(form)
  for (const issue of issues) fieldErrors[issue.field] = issue.reason
  if (issues.length > 0) return
  saving.value = true
  try {
    await upsertCustomerLevel(levelPayload(form, editing.value?.active ?? true, editing.value?.level_id))
    ElMessage.success(editing.value ? '客户等级已更新' : '客户等级已创建')
    dialogVisible.value = false
    await load()
  } catch (caught) {
    const fields = fieldErrorsOf(caught)
    if (Object.keys(fields).length > 0) {
      Object.assign(fieldErrors, fields)
      ElMessage.warning('请检查表单填写')
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    saving.value = false
  }
}

async function toggleActive(level: CustomerLevel): Promise<void> {
  const next = !level.active
  if (!next) {
    try {
      await ElMessageBox.confirm(
        `确认停用等级「${level.name}」？停用后不再分配给新审核客户；既有客户保留原等级，商品等级价引用保持不变。`,
        '停用客户等级',
        { type: 'warning' },
      )
    } catch {
      return
    }
  }
  try {
    await upsertCustomerLevel({
      level_id: level.level_id,
      name: level.name,
      discount_bps: level.discount_bps,
      sort_no: level.sort_no,
      active: next,
    })
    ElMessage.success(next ? '等级已启用' : '等级已停用')
    await load()
  } catch (caught) {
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
  <div class="customer-levels-view">
    <PageHeader title="客户等级" description="等级定义与客户归属；与商品等级价共用同一套等级引用">
      <template #actions>
        <el-button :loading="loading" data-test="levels-refresh" @click="load">刷新</el-button>
        <el-button
          v-if="canEdit()"
          type="primary"
          data-test="level-create"
          @click="openCreate"
        >
          新增等级
        </el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">等级列表</span>
        <span class="blockhead__hint">
          停用等级不再分配给客户；历史订单与商品等级价引用保持不变
        </span>
      </div>

      <div v-if="forbidden || error" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看客户等级（需要 customer.view 授权项）"
          data-test="levels-forbidden"
        />
        <el-alert
          v-else-if="error"
          type="error"
          :closable="false"
          show-icon
          :title="error.message"
          data-test="levels-error"
        >
          <div class="error-body">
            <span>{{ error.code }}</span>
            <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
          </div>
        </el-alert>
      </div>

      <TableSkeleton
        v-if="loading && items.length === 0 && !forbidden && !error"
        :rows="6"
        :columns="skeletonColumns"
      />

      <div v-else-if="!forbidden && !error && items.length === 0" class="card-pad">
        <el-empty data-test="levels-empty">
          <template #description>
            <p>还没有客户等级</p>
            <p class="el-empty__desc">新增等级后可在注册审核与客户管理中分配</p>
          </template>
          <el-button v-if="canEdit()" type="primary" @click="openCreate">新增等级</el-button>
        </el-empty>
      </div>

      <template v-else-if="!forbidden && !error">
        <el-table
          :data="items"
          v-loading="loading"
          row-key="level_id"
          data-test="levels-table"
        >
          <el-table-column prop="sort_no" label="排序" width="80" />
          <el-table-column label="客户等级" min-width="180">
            <template #default="{ row }">
              <el-tag size="small">{{ row.name }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="已通过客户数" min-width="120">
            <template #default="{ row }">
              <span class="num">{{ row.customer_count }}</span>
            </template>
          </el-table-column>
          <el-table-column label="默认折扣" min-width="150">
            <template #default="{ row }">{{ discountText(row.discount_bps) }}</template>
          </el-table-column>
          <el-table-column label="商品等级价引用" min-width="140">
            <template #default="{ row }">
              <span class="num">{{ row.level_price_count }}</span>
              <span class="unit"> 条</span>
            </template>
          </el-table-column>
          <el-table-column label="状态" min-width="100">
            <template #default="{ row }">
              <el-tag size="small" :type="row.active ? 'success' : 'info'">
                {{ row.active ? '已启用' : '已停用' }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="160" fixed="right">
            <template #default="{ row }">
              <div class="nowrap">
                <el-button
                  v-if="canEdit()"
                  link
                  type="primary"
                  size="small"
                  data-test="level-edit"
                  @click="openEdit(row)"
                >
                  编辑
                </el-button>
                <el-button
                  v-if="canEdit()"
                  link
                  :type="row.active ? 'danger' : 'primary'"
                  size="small"
                  data-test="level-toggle"
                  @click="toggleActive(row)"
                >
                  {{ row.active ? '停用' : '启用' }}
                </el-button>
              </div>
            </template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <span class="pager-note">共 {{ items.length }} 个客户等级</span>
        </div>
      </template>
    </el-card>

    <el-dialog v-model="dialogVisible" :title="editing ? '编辑客户等级' : '新增客户等级'" width="480px">
      <el-form label-width="100px">
        <el-form-item label="等级名称" required :error="fieldErrors.name">
          <el-input v-model="form.name" maxlength="40" data-test="level-name" />
        </el-form-item>
        <el-form-item label="排序" required :error="fieldErrors.sort_no">
          <el-input v-model="form.sortNo" placeholder="数字越小越靠前" data-test="level-sort" />
        </el-form-item>
        <el-form-item label="默认折扣" required :error="fieldErrors.discount_bps">
          <el-input v-model="form.discount" placeholder="例如 9.5 表示 95% 计价" data-test="level-discount" />
          <p class="muted form-hint">输入 9.5 表示按基础价的 95% 计价，10 表示不打折；商品未指定等级价时按此折扣计算。</p>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="dialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="saving" data-test="level-submit" @click="submit">
          保存
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.customer-levels-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.pager-note {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.unit {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.form-hint {
  margin: 6px 0 0;
  line-height: var(--font-caption-line-height);
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.nowrap {
  white-space: nowrap;
}
</style>
