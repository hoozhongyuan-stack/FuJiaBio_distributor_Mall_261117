<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import {
  fetchNotificationSettings,
  fetchNotificationTemplates,
  resendNotification,
  updateNotificationSettings,
  updateNotificationTemplate,
} from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type {
  NotificationResendResult,
  NotificationSettings,
  NotificationTemplate,
} from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'

const skeletonColumns = [
  { span: 160, bar: 70 },
  { span: 140, bar: 65 },
  { span: 240, bar: 85 },
  { span: 100, bar: 55 },
  { span: 100, bar: 45 },
]

const forbidden = ref(false)
const errorMessage = ref('')
const templates = ref<NotificationTemplate[]>([])
const settings = reactive<NotificationSettings>({
  inapp_enabled: true,
  subscribe_enabled: true,
  gateway_mode: 'success',
  updated_by: null,
  updated_at: '',
})
const loading = ref(false)

const templateDialogVisible = ref(false)
const templateEditing = ref<NotificationTemplate | null>(null)
const templateError = ref('')
const templateForm = reactive({ title: '', body_template: '' })

const resendId = ref('')
const resendResult = ref<NotificationResendResult | null>(null)
const resendError = ref('')

function errorText(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) return '无权限：需要“通知管理”授权（notification.manage）'
    if (caught.status === 422) {
      const details = caught.details
        .map((detail) => (detail.field ? `${detail.field}：${detail.reason}` : detail.reason))
        .join('；')
      return `${caught.message || '参数校验失败'}${details ? `（${details}）` : ''}`
    }
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}

async function load(): Promise<void> {
  loading.value = true
  try {
    const [templateRes, settingsRes] = await Promise.all([
      fetchNotificationTemplates(),
      fetchNotificationSettings(),
    ])
    templates.value = templateRes.items
    Object.assign(settings, settingsRes)
    forbidden.value = false
    errorMessage.value = ''
  } catch (caught) {
    const text = errorText(caught)
    errorMessage.value = text
    if (caught instanceof ApiError && caught.status === 403) forbidden.value = true
    ElMessage.error(text)
  } finally {
    loading.value = false
  }
}

function openTemplate(item: NotificationTemplate): void {
  templateEditing.value = item
  templateForm.title = item.title
  templateForm.body_template = item.body_template
  templateError.value = ''
  templateDialogVisible.value = true
}

async function saveTemplate(): Promise<void> {
  if (!templateEditing.value) return
  try {
    const saved = await updateNotificationTemplate(
      templateEditing.value.node,
      { title: templateForm.title, body_template: templateForm.body_template },
      newIdempotencyKey('notify-template'),
    )
    const index = templates.value.findIndex((item) => item.node === saved.node)
    if (index >= 0) templates.value.splice(index, 1, saved)
    templateDialogVisible.value = false
    ElMessage.success('模板已保存')
  } catch (caught) {
    const text = errorText(caught)
    templateError.value = text
    ElMessage.error(text)
  }
}

async function saveSettings(): Promise<void> {
  try {
    const saved = await updateNotificationSettings(
      {
        inapp_enabled: settings.inapp_enabled,
        subscribe_enabled: settings.subscribe_enabled,
        gateway_mode: settings.gateway_mode,
      },
      newIdempotencyKey('notify-settings'),
    )
    Object.assign(settings, saved)
    errorMessage.value = ''
    ElMessage.success('通知设置已保存')
  } catch (caught) {
    const text = errorText(caught)
    errorMessage.value = text
    ElMessage.error(text)
  }
}

async function resend(): Promise<void> {
  const id = Number(resendId.value)
  if (!Number.isInteger(id) || id <= 0) {
    resendError.value = '请输入合法的通知 ID'
    return
  }
  resendError.value = ''
  try {
    const result = await resendNotification(id, newIdempotencyKey('notify-resend'))
    resendResult.value = result
    ElMessage.success(`重发结果：${result.status}`)
  } catch (caught) {
    const text = errorText(caught)
    resendError.value = text
    ElMessage.error(text)
  }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="notification-settings-view">
    <PageHeader title="通知设置" description="通知开关与本地订阅网关（不接真微信）" />

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="无权限访问通知设置（需要 notification.manage 授权）"
    />
    <el-alert
      v-if="errorMessage"
      type="error"
      :closable="false"
      show-icon
      :title="errorMessage"
    />

    <el-card shadow="never">
      <template #header>通知开关</template>
      <el-form label-width="150px">
        <el-form-item label="站内通知">
          <el-checkbox v-model="settings.inapp_enabled">开启站内通知</el-checkbox>
        </el-form-item>
        <el-form-item label="订阅消息">
          <el-checkbox v-model="settings.subscribe_enabled">开启订阅消息尝试</el-checkbox>
        </el-form-item>
        <el-form-item label="本地网关模式">
          <el-select v-model="settings.gateway_mode" style="width: 220px">
            <el-option label="成功（success）" value="success" />
            <el-option label="模拟失败（failure）" value="failure" />
            <el-option label="未启用（disabled）" value="disabled" />
          </el-select>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" @click="saveSettings">保存设置</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">通知模板（9 节点；{{ '{' + '{' }}字段{{ '}' + '}' }} 取事件 payload）</span>
        <span class="blockhead__hint">共 {{ templates.length }} 条</span>
      </div>
      <TableSkeleton v-if="loading && templates.length === 0" :rows="5" :columns="skeletonColumns" />
      <el-table v-else-if="templates.length> 0" v-loading="loading" :data="templates" row-key="node">
        <el-table-column prop="node" label="节点" min-width="160" show-overflow-tooltip />
        <el-table-column prop="title" label="标题" min-width="140" show-overflow-tooltip />
        <el-table-column prop="body_template" label="正文模板" min-width="240" show-overflow-tooltip />
        <el-table-column label="类型" width="100">
          <template #default="{ row }">{{ row.custom ? '自定义' : '内置默认' }}</template>
        </el-table-column>
        <el-table-column label="操作" width="100">
          <template #default="{ row }">
            <el-button link type="primary" size="small" @click="openTemplate(row)">编辑模板</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-empty v-else>
        <template #description>
          <p>还没有通知模板</p>
          <p class="el-empty__desc">模板由后端 9 个节点提供，可刷新重新拉取</p>
        </template>
        <el-button type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>
    </el-card>

    <el-card shadow="never">
      <template #header>人工重发通知</template>
      <div class="resend-row">
        <el-input v-model="resendId" placeholder="通知 ID" style="width: 200px" />
        <el-button type="primary" @click="resend">重发通知</el-button>
      </div>
      <el-alert v-if="resendError" type="error" :closable="false" :title="resendError" class="resend-alert" />
      <div v-if="resendResult" class="resend-result">
        重发结果：{{ resendResult.status }}（原因：{{ resendResult.reason || '无' }}，发送记录
        #{{ resendResult.attempt_id }}）
      </div>
    </el-card>

    <el-dialog v-model="templateDialogVisible" title="编辑通知模板" width="560px">
      <el-alert v-if="templateError" type="error" :closable="false" :title="templateError" />
      <el-form label-width="100px">
        <el-form-item label="节点">
          <el-input :model-value="templateEditing?.node ?? ''" disabled />
        </el-form-item>
        <el-form-item label="标题">
          <el-input v-model="templateForm.title" maxlength="100" placeholder="模板标题" />
        </el-form-item>
        <el-form-item label="正文模板">
          <el-input
            v-model="templateForm.body_template"
            type="textarea"
            :rows="4"
            maxlength="500"
            placeholder="正文模板，支持 {{order_no}} 等事件字段"
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="templateDialogVisible = false">关闭</el-button>
        <el-button type="primary" @click="saveTemplate">保存模板</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.notification-settings-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}


.resend-row {
  display: flex;
  gap: 8px;
  align-items: center;
}

.resend-alert {
  margin-top: 8px;
}

.resend-result {
  margin-top: 8px;
  color: var(--color-text-secondary);
  font-size: var(--font-table-size);
  line-height: var(--font-table-line-height);
}
</style>
