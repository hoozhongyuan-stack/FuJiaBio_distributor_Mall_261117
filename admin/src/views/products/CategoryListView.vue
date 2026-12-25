<script setup lang="ts">
/**
 * 商品分类（B4/S2）：两级树 CRUD（名称/图标键/排序/显隐/父级）。
 *
 * 读写统一 `catalog.edit`；被商品引用或仍有子分类时删除返回 409（平铺 current_status）。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  createAdminCategory,
  deleteAdminCategory,
  fetchAdminCategories,
  updateAdminCategory,
} from '@/api/products'
import type { AdminCategory, CategoryPayload } from '@/api/products'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import type { ChangeItem } from '@/utils/changes'
import { describeConflict, errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import {
  buildCategoryTree,
  categoryChanges,
  categoryPayload,
  validateCategoryForm,
} from './products'
import type { CategoryForm } from './products'

const skeletonColumns = [
  { span: 220, bar: 80 },
  { span: 140, bar: 65 },
  { span: 90, bar: 50 },
  { span: 100, bar: 50 },
  { span: 110, bar: 55 },
  { span: 160, bar: 60 },
]

const items = ref<AdminCategory[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const tree = computed(() => buildCategoryTree(items.value))
const parentOptions = computed(() =>
  items.value
    .filter((item) => item.parent_id === null)
    .sort((a, b) => a.sort_no - b.sort_no || a.category_id - b.category_id),
)

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权维护商品分类，请联系管理员开通权限'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchAdminCategories()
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

// ---------------------------------------------------------------- 新建/编辑

const formVisible = ref(false)
const editing = ref<AdminCategory | null>(null)
const form = reactive<CategoryForm>({
  name: '',
  parentId: null,
  iconKey: '',
  sortNo: '0',
  hidden: false,
})
const fieldErrors = reactive<Record<string, string>>({})

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function openCreate(parent: AdminCategory | null = null): void {
  editing.value = null
  form.name = ''
  form.parentId = parent ? parent.category_id : null
  form.iconKey = ''
  form.sortNo = String(items.value.length + 1)
  form.hidden = false
  clearFieldErrors()
  formVisible.value = true
}

function openEdit(row: AdminCategory): void {
  editing.value = row
  form.name = row.name
  form.parentId = row.parent_id
  form.iconKey = row.icon_key ?? ''
  form.sortNo = String(row.sort_no)
  form.hidden = row.hidden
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
  | { kind: 'save'; editing: AdminCategory | null; payload: CategoryPayload }
  | { kind: 'delete'; target: AdminCategory }
  | null
>(null)

function submitForm(): void {
  clearFieldErrors()
  const issues = validateCategoryForm(form)
  if (issues.name) fieldErrors.name = issues.name
  if (issues.sort_no) fieldErrors.sort_no = issues.sort_no
  if (Object.keys(fieldErrors).length > 0) return
  const changes = categoryChanges(editing.value, form)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的变更')
    return
  }
  pending.value = {
    kind: 'save',
    editing: editing.value,
    payload: categoryPayload(form),
  }
  confirmTitle.value = editing.value ? '确认保存分类变更' : '确认新建分类'
  confirmChanges.value = changes
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = editing.value ? '确认保存' : '确认新建'
  confirmType.value = 'primary'
  confirmNote.value = editing.value
    ? '保存后小程序分类导航即时按新配置展示。'
    : '新建分类后可在商品编辑中选择。'
  confirmVisible.value = true
}

function askDelete(row: AdminCategory): void {
  pending.value = { kind: 'delete', target: row }
  confirmTitle.value = '确认删除分类'
  confirmChanges.value = [
    {
      label: '分类',
      oldValue: `${row.name}（${row.product_count} 个商品）`,
      newValue: '已删除',
    },
  ]
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = '确认删除'
  confirmType.value = 'danger'
  confirmNote.value = '仅无子分类且无商品引用时允许删除；被占用时会提示无法删除。'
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
      const key = newIdempotencyKey('category-save')
      if (action.editing) {
        await updateAdminCategory(action.editing.category_id, action.payload, key)
        ElMessage.success('分类已更新')
      } else {
        await createAdminCategory(action.payload, key)
        ElMessage.success('分类已创建')
      }
      confirmVisible.value = false
      formVisible.value = false
    } else {
      await deleteAdminCategory(action.target.category_id, newIdempotencyKey('category-delete'))
      ElMessage.success('分类已删除')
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
  <div class="category-list-view">
    <PageHeader title="商品分类" description="两级分类树：一级分类与二级分类的增删改（含显隐与排序）">
      <template #actions>
        <el-button type="primary" data-test="category-create" @click="openCreate(null)">
          新建一级分类
        </el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="当前账号无权访问商品分类"
      >
        请联系管理员确认是否已开通商品维护权限。
      </el-alert>
      <ErrorState
        v-else-if="error"
        title="商品分类加载失败"
        :error="error"
        @retry="load"
      />

      <TableSkeleton v-if="loading && items.length === 0" :rows="6" :columns="skeletonColumns" />

      <el-empty
        v-else-if="!forbidden && !error && items.length === 0"
      >
        <template #description>
          <p class="empty-title">还没有商品分类</p>
          <p class="el-empty__desc">先建立一级分类，再按需添加二级分类</p>
        </template>
        <el-button type="primary" data-test="category-empty-create" @click="openCreate(null)">
          新建一级分类
        </el-button>
      </el-empty>

      <el-table
        v-else-if="!forbidden && !error"
        :data="tree"
        v-loading="loading"
        row-key="category_id"
        default-expand-all
        data-test="category-table"
      >
        <el-table-column prop="name" label="分类名称" min-width="200" />
        <el-table-column label="图标键" min-width="140">
          <template #default="{ row }">
            <span class="mono">{{ row.icon_key || '—' }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="sort_no" label="排序号" width="90" align="right" />
        <el-table-column label="展示" width="90">
          <template #default="{ row }">
            <el-tag :type="row.hidden ? 'info' : 'success'" size="small" disable-transitions>
              {{ row.hidden ? '隐藏' : '显示' }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column prop="product_count" label="商品数" width="90" align="right" />
        <el-table-column label="操作" width="200" fixed="right">
          <template #default="{ row }">
            <el-button
              v-if="row.parent_id === null"
              link
              type="primary"
              size="small"
              @click="openCreate(row)"
            >
              添加子分类
            </el-button>
            <el-button link type="primary" size="small" @click="openEdit(row)">编辑</el-button>
            <el-button link type="danger" size="small" @click="askDelete(row)">删除</el-button>
          </template>
        </el-table-column>
      </el-table>

      <p class="hint">
        分类仅支持两级；二级分类必须挂在一级分类下。被商品引用或仍有子分类时无法删除，并会提示当前状态。
      </p>
    </el-card>

    <el-dialog
      v-model="formVisible"
      :title="editing ? '编辑分类' : '新建分类'"
      width="480px"
      :close-on-click-modal="false"
    >
      <el-form label-width="96px">
        <el-form-item label="分类名称" required :error="fieldErrors.name">
          <el-input v-model="form.name" maxlength="50" data-test="category-form-name" />
        </el-form-item>
        <el-form-item label="上级分类">
          <el-select
            v-model="form.parentId"
            clearable
            placeholder="留空为一级分类"
            :disabled="editing !== null && editing.parent_id === null && tree.some((root) => root.children.length > 0)"
            data-test="category-form-parent"
          >
            <el-option
              v-for="option in parentOptions.filter((item) => item.category_id !== editing?.category_id)"
              :key="option.category_id"
              :label="option.name"
              :value="option.category_id"
            />
          </el-select>
        </el-form-item>
        <el-form-item label="图标键">
          <el-input v-model="form.iconKey" maxlength="255" placeholder="可选，公开文件键" />
        </el-form-item>
        <el-form-item label="排序号" required :error="fieldErrors.sort_no">
          <el-input v-model="form.sortNo" data-test="category-form-sort" />
        </el-form-item>
        <el-form-item label="展示">
          <el-checkbox v-model="form.hidden">隐藏该分类</el-checkbox>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="formVisible = false">取消</el-button>
        <el-button type="primary" data-test="category-form-submit" @click="submitForm">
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
.category-list-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.hint {
  margin: var(--space-3) var(--space-5) var(--space-4);
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
