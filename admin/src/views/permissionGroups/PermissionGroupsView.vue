<script setup lang="ts">
/**
 * 子账号与权限组（B4/S4）：只读组列表 + 授权项勾选抽屉。
 *
 * 授权项全集由后端 `permission_codes` 下发，前端零硬编码；
 * 只开放配置授权项，不提供新建子账号 / 重置密码 / 成员增删。
 */
import { computed, onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  fetchPermissionGroup,
  fetchPermissionGroups,
  updatePermissionGroupPermissions,
} from '@/api/settings'
import type { AdminPermissionGroup, AdminPermissionGroupDetail } from '@/api/settings'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import type { ChangeItem } from '@/utils/changes'
import { errorSummary, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  PERMISSION_SAVED_NOTE,
  groupSummary,
  normalizeSelection,
  permissionChanges,
  permissionPreview,
  scopeText,
} from './permissionGroups'

const skeletonColumns = [
  { span: 180, bar: 75 },
  { span: 160, bar: 70 },
  { span: 200, bar: 90 },
  { span: 240, bar: 95 },
  { span: 90, bar: 50 },
  { span: 140, bar: 60 },
  { span: 120, bar: 55 },
]

const items = ref<AdminPermissionGroup[]>([])
const permissionCodes = ref<string[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权维护权限组授权项，请联系管理员确认权限'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchPermissionGroups()
    items.value = res.items
    permissionCodes.value = res.permission_codes
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      items.value = []
      permissionCodes.value = []
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

// ---------------------------------------------------------------- 授权项抽屉

const drawerVisible = ref(false)
const drawerLoading = ref(false)
const drawerGroup = ref<AdminPermissionGroupDetail | null>(null)
const selected = ref<string[]>([])
const original = ref<string[]>([])
const drawerKeyword = ref('')
const drawerError = ref('')

const drawerCodes = computed(() =>
  drawerGroup.value?.permission_codes ?? permissionCodes.value,
)

const filteredCodes = computed(() => {
  const keyword = drawerKeyword.value.trim().toLowerCase()
  if (!keyword) return drawerCodes.value
  return drawerCodes.value.filter((code) => code.toLowerCase().includes(keyword))
})

async function openDrawer(row: AdminPermissionGroup): Promise<void> {
  drawerVisible.value = true
  drawerLoading.value = true
  drawerError.value = ''
  drawerKeyword.value = ''
  drawerGroup.value = {
    ...row,
    permission_codes: permissionCodes.value,
  }
  selected.value = [...row.permissions]
  original.value = [...row.permissions]
  try {
    const detail = await fetchPermissionGroup(row.group_id)
    drawerGroup.value = detail
    selected.value = [...detail.permissions]
    original.value = [...detail.permissions]
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        drawerVisible.value = false
        ElMessage.error(errorText(caught))
        return
      }
      drawerError.value = `详情加载失败，已使用列表数据：${errorText(caught)}`
      return
    }
    throw caught
  } finally {
    drawerLoading.value = false
  }
}

// ---------------------------------------------------------------- 保存二次确认

const confirmVisible = ref(false)
const confirmChanges = ref<ChangeItem[]>([])
const confirmError = ref('')
const confirmDetail = ref('')
const confirmSaving = ref(false)
const pendingSave = ref<{ groupId: number; groupName: string; permissions: string[] } | null>(null)

function submitDrawer(): void {
  const group = drawerGroup.value
  if (!group) return
  const normalized = normalizeSelection(selected.value, drawerCodes.value)
  const changes = permissionChanges(original.value, normalized)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的授权项变更')
    return
  }
  pendingSave.value = {
    groupId: group.group_id,
    groupName: group.name,
    permissions: normalized,
  }
  confirmChanges.value = changes
  confirmError.value = ''
  confirmDetail.value = ''
  confirmVisible.value = true
}

async function confirmSave(): Promise<void> {
  const pending = pendingSave.value
  if (!pending) return
  confirmSaving.value = true
  confirmError.value = ''
  confirmDetail.value = ''
  try {
    const result = await updatePermissionGroupPermissions(
      pending.groupId,
      pending.permissions,
      newIdempotencyKey('permission-group-update'),
    )
    ElMessage.success(
      `授权项已保存，${PERMISSION_SAVED_NOTE}（影响 ${result.affected_identities} 个身份）`,
    )
    confirmVisible.value = false
    drawerVisible.value = false
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      confirmError.value = errorText(caught)
      confirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    confirmSaving.value = false
  }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="permission-groups-view">
    <PageHeader
      title="子账号与权限组"
      description="只读权限组列表 + 授权项勾选配置（授权项全集由后端下发）"
    />

    <el-card shadow="never" class="list-card">
      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="当前账号无权访问子账号与权限组"
      >
        请联系管理员确认是否已开通权限组维护权限。
      </el-alert>
      <ErrorState
        v-else-if="error"
        title="权限组加载失败"
        :error="error"
        @retry="load"
      />

      <TableSkeleton v-if="loading && items.length === 0" :rows="6" :columns="skeletonColumns" />

      <el-empty
        v-else-if="!forbidden && !error && items.length === 0"
      >
        <template #description>
          <p class="empty-title">还没有可配置的权限组</p>
          <p class="el-empty__desc">权限组由系统初始化或管理员维护，可稍后重新加载</p>
        </template>
        <el-button type="primary" data-test="permission-empty-reload" @click="load">
          重新加载
        </el-button>
      </el-empty>

      <el-table
        v-else-if="!forbidden && !error"
        :data="items"
        v-loading="loading"
        row-key="group_id"
        data-test="permission-group-table"
      >
        <el-table-column prop="name" label="权限组" min-width="160" />
        <el-table-column label="概况" min-width="170">
          <template #default="{ row }">{{ groupSummary(row) }}</template>
        </el-table-column>
        <el-table-column label="已授权项" min-width="240">
          <template #default="{ row }">
            <div class="perm-tags">
              <el-tag
                v-for="code in permissionPreview(row.permissions).visible"
                :key="code"
                size="small"
                disable-transitions
                class="mono"
              >
                {{ code }}
              </el-tag>
              <el-popover
                v-if="permissionPreview(row.permissions).rest.length > 0"
                placement="top"
                :width="380"
                trigger="click"
              >
                <template #reference>
                  <button
                    type="button"
                    class="perm-more"
                    :aria-label="`展开其余 ${permissionPreview(row.permissions).rest.length} 个授权项`"
                    data-test="permission-more"
                  >
                    +{{ permissionPreview(row.permissions).rest.length }}
                  </button>
                </template>
                <div class="perm-popover-title">全部已授权项</div>
                <div class="perm-popover-tags">
                  <el-tag
                    v-for="code in row.permissions"
                    :key="code"
                    size="small"
                    disable-transitions
                    class="mono"
                  >
                    {{ code }}
                  </el-tag>
                </div>
              </el-popover>
              <span v-if="row.permissions.length === 0" class="muted">—</span>
            </div>
          </template>
        </el-table-column>
        <el-table-column label="数据范围" min-width="260">
          <template #default="{ row }">
            <span class="scope-text">{{ scopeText(row.data_scope) }}</span>
          </template>
        </el-table-column>
        <el-table-column label="可看成本" width="90">
          <template #default="{ row }">{{ row.can_view_cost ? '是' : '否' }}</template>
        </el-table-column>
        <el-table-column label="创建时间" width="190">
          <template #default="{ row }">{{ formatDateTime(row.created_at) }}</template>
        </el-table-column>
        <el-table-column label="操作" width="130" fixed="right">
          <template #default="{ row }">
            <el-button
              link
              type="primary"
              size="small"
              :data-test="`permission-group-config-${row.group_id}`"
              @click="openDrawer(row)"
            >
              配置授权项
            </el-button>
          </template>
        </el-table-column>
      </el-table>

      <p class="hint">
        本页仅开放权限组授权项配置；不提供新建子账号、重置密码或成员增删入口。授权项清单以后端下发为准，前端不硬编码。
      </p>
    </el-card>

    <el-drawer
      v-model="drawerVisible"
      :title="drawerGroup ? `配置授权项 · ${drawerGroup.name}` : '配置授权项'"
      size="560px"
      :close-on-click-modal="false"
    >
      <div v-loading="drawerLoading" class="drawer-body">
        <el-alert
          v-if="drawerError"
          type="warning"
          :closable="false"
          show-icon
          :title="drawerError"
          class="drawer-alert"
        />
        <template v-if="drawerGroup">
          <div class="drawer-meta">
            <span>成员数：{{ drawerGroup.member_count }}</span>
            <span>可看成本：{{ drawerGroup.can_view_cost ? '是' : '否' }}</span>
          </div>
          <p class="drawer-note">
            保存后组内成员旧会话立即失效，需要重新登录。
          </p>
          <div class="drawer-toolbar">
            <el-input
              v-model="drawerKeyword"
              clearable
              placeholder="按授权项编码筛选"
              data-test="permission-code-filter"
            />
            <span class="muted">
              已选 {{ selected.length }} / 后端下发 {{ drawerCodes.length }} 项
            </span>
          </div>
          <el-checkbox-group
            v-model="selected"
            class="permission-checkboxes"
            data-test="permission-code-list"
          >
            <el-checkbox
              v-for="code in filteredCodes"
              :key="code"
              :value="code"
              :label="code"
              border
              class="permission-checkbox"
            >
              <span class="mono">{{ code }}</span>
            </el-checkbox>
          </el-checkbox-group>
          <p v-if="filteredCodes.length === 0" class="muted">没有匹配的授权项</p>
        </template>
      </div>
      <template #footer>
        <el-button @click="drawerVisible = false">取消</el-button>
        <el-button
          type="primary"
          :disabled="drawerLoading || !drawerGroup"
          data-test="permission-save"
          @click="submitDrawer"
        >
          保存授权项
        </el-button>
      </template>
    </el-drawer>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      :title="pendingSave ? `确认保存授权项 · ${pendingSave.groupName}` : '确认保存授权项'"
      :changes="confirmChanges"
      :loading="confirmSaving"
      :error="confirmError"
      :error-detail="confirmDetail"
      confirm-text="确认保存"
      :note="`保存后${PERMISSION_SAVED_NOTE}，需重新登录；非员工身份的目标组，或授予当前账号没有的授权项，会被拒绝。`"
      @confirm="confirmSave"
    />
  </div>
</template>

<style scoped>
.permission-groups-view {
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

.perm-tags {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-1);
}

.perm-more {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 var(--space-2);
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
  color: var(--color-text-secondary);
  font-family: inherit;
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  cursor: pointer;
}

.perm-more:hover,
.perm-more:focus-visible {
  border-color: var(--color-border-focus);
  color: var(--color-text-link);
  outline: none;
}

.perm-more:focus-visible {
  box-shadow: var(--shadow-focus-ring);
}

.perm-popover-title {
  margin-bottom: var(--space-2);
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.perm-popover-tags {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
  max-height: min(60vh, 480px);
  overflow-y: auto;
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.scope-text {
  font-size: var(--font-table-size);
  line-height: var(--font-table-line-height);
}

.drawer-body {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}

.drawer-alert {
  margin-bottom: var(--space-2);
}

.drawer-meta {
  display: flex;
  gap: var(--space-5);
  color: var(--color-text-secondary);
  font-size: var(--font-body-size);
}

.drawer-note {
  margin: 0;
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.drawer-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
}

.permission-checkboxes {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--space-2);
}

.permission-checkbox {
  margin: 0;
  width: 100%;
}
</style>
