<script setup lang="ts">
/**
 * 协议管理（B4/S10）：协议（register / privacy）版本列表、新建草稿、发布、下线。
 *
 * 写操作二次确认（old → new）；版本正文与标题不可改，要改只能新建版本；
 * 409 读顶层 `current_status` / `allowed_actions` 提示并刷新。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import {
  createAgreementVersion,
  fetchAgreementDetail,
  fetchAgreementVersion,
  fetchAgreements,
  offlineAgreementVersion,
  publishAgreementVersion,
} from '@/api/agreements'
import type {
  AgreementCode,
  AgreementDetail,
  AgreementListItem,
  AgreementVersion,
  AgreementVersionSummary,
} from '@/api/agreements'
import { ApiError, newIdempotencyKey } from '@/api/http'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import type { ChangeItem } from '@/utils/changes'
import { describeConflict, errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  agreementStatusLabel,
  agreementStatusTagType,
  createDraftChanges,
  nextVersionNo,
  offlineChanges,
  publishChanges,
  validateAgreementDraft,
} from './agreements'

const skeletonColumns = [
  { span: 90, bar: 45 },
  { span: 220, bar: 90 },
  { span: 100, bar: 50 },
  { span: 160, bar: 65 },
  { span: 160, bar: 65 },
  { span: 160, bar: 60 },
]

const agreements = ref<AgreementListItem[]>([])
const activeCode = ref<AgreementCode>('register')
const detail = ref<AgreementDetail | null>(null)
const loading = ref(false)
const detailLoading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const activeName = computed(
  () => agreements.value.find((item) => item.code === activeCode.value)?.name ?? activeCode.value,
)

const nextVersion = computed(() =>
  detail.value ? nextVersionNo(detail.value.versions) : 1,
)

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权维护协议，请联系管理员开通权限'
  if (caught.status === 404) return '该协议不存在或尚未初始化，请刷新后重试'
  return errorSummary(caught)
}

async function loadDetail(code: AgreementCode): Promise<void> {
  detailLoading.value = true
  error.value = null
  try {
    detail.value = await fetchAgreementDetail(code)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else if (caught.status === 404) {
        // 协议主档存在但当前协议无详情：交给空态区分，不整页报错
        detail.value = null
        error.value = null
      } else error.value = caught
      detail.value = null
      return
    }
    throw caught
  } finally {
    detailLoading.value = false
  }
}

async function loadList(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchAgreements()
    agreements.value = res.items
    if (res.items.length === 0) {
      // 主档未初始化：不请求详情，展示独立空态
      detail.value = null
      return
    }
    if (!res.items.some((item) => item.code === activeCode.value)) {
      activeCode.value = res.items[0]!.code
    }
    await loadDetail(activeCode.value)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      agreements.value = []
      detail.value = null
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

function switchAgreement(code: AgreementCode): void {
  if (code === activeCode.value) return
  activeCode.value = code
  void loadDetail(code)
}

async function refresh(): Promise<void> {
  try {
    const res = await fetchAgreements()
    agreements.value = res.items
  } catch {
    // 列表刷新失败不阻塞详情刷新
  }
  await loadDetail(activeCode.value)
}

// ---------------------------------------------------------------- 新建草稿

const createVisible = ref(false)
const createForm = reactive({ title: '', contentHtml: '' })
const createFieldErrors = reactive<Record<string, string>>({})

function clearCreateErrors(): void {
  for (const key of Object.keys(createFieldErrors)) delete createFieldErrors[key]
}

function openCreate(): void {
  createForm.title = ''
  createForm.contentHtml = ''
  clearCreateErrors()
  createVisible.value = true
}

function submitCreateForm(): void {
  clearCreateErrors()
  const validation = validateAgreementDraft(createForm.title, createForm.contentHtml)
  if (Object.keys(validation.errors).length > 0) {
    Object.assign(createFieldErrors, validation.errors)
    return
  }
  if (!detail.value) return
  pendingAction.value = {
    kind: 'create',
    code: activeCode.value,
    name: activeName.value,
    title: createForm.title.trim(),
    contentHtml: createForm.contentHtml,
  }
  confirmTitle.value = '确认新建协议草稿'
  confirmChanges.value = createDraftChanges(
    activeName.value,
    detail.value.versions,
    createForm.title,
    createForm.contentHtml,
  )
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = '确认新建草稿'
  confirmType.value = 'primary'
  confirmNote.value = '新建后为 draft，草稿不影响小程序当前生效版本；正文保存时服务端白名单清洗。'
  confirmVisible.value = true
}

// ---------------------------------------------------------------- 发布/下线

type PendingAction =
  | { kind: 'create'; code: AgreementCode; name: string; title: string; contentHtml: string }
  | { kind: 'publish'; code: AgreementCode; name: string; version: AgreementVersionSummary }
  | { kind: 'offline'; code: AgreementCode; name: string; version: AgreementVersionSummary }

const pendingAction = ref<PendingAction | null>(null)
const confirmVisible = ref(false)
const confirmTitle = ref('')
const confirmChanges = ref<ChangeItem[]>([])
const confirmError = ref('')
const confirmDetail = ref('')
const confirmSaving = ref(false)
const confirmText = ref('确认提交')
const confirmType = ref<'primary' | 'danger'>('primary')
const confirmNote = ref('')

function askPublish(version: AgreementVersionSummary): void {
  pendingAction.value = {
    kind: 'publish',
    code: activeCode.value,
    name: activeName.value,
    version,
  }
  confirmTitle.value = `确认发布 ${activeName.value} v${version.version_no}`
  confirmChanges.value = publishChanges(activeName.value, version)
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = '确认发布'
  confirmType.value = 'primary'
  confirmNote.value =
    '发布后该版本立即成为小程序当前生效版本；同协议原已发布版本将自动归档为 archived。'
  confirmVisible.value = true
}

function askOffline(version: AgreementVersionSummary): void {
  pendingAction.value = {
    kind: 'offline',
    code: activeCode.value,
    name: activeName.value,
    version,
  }
  confirmTitle.value = `确认下线 ${activeName.value} v${version.version_no}`
  confirmChanges.value = offlineChanges(activeName.value, version)
  confirmError.value = ''
  confirmDetail.value = ''
  confirmText.value = '确认下线'
  confirmType.value = 'danger'
  confirmNote.value =
    '下线后小程序将暂时无法读取该协议；正文与首次发布时间保留，历史可追溯。'
  confirmVisible.value = true
}

async function confirmSubmit(): Promise<void> {
  const action = pendingAction.value
  if (!action) return
  confirmSaving.value = true
  confirmError.value = ''
  confirmDetail.value = ''
  try {
    if (action.kind === 'create') {
      const created = await createAgreementVersion(
        action.code,
        { title: action.title, content_html: action.contentHtml },
        newIdempotencyKey('agreement-create'),
      )
      ElMessage.success(`已新建 ${action.name} v${created.version_no} 草稿`)
      confirmVisible.value = false
      createVisible.value = false
    } else if (action.kind === 'publish') {
      const published = await publishAgreementVersion(
        action.code,
        action.version.version_no,
        newIdempotencyKey('agreement-publish'),
      )
      ElMessage.success(`${action.name} v${published.version_no} 已发布`)
      confirmVisible.value = false
    } else {
      const offline = await offlineAgreementVersion(
        action.code,
        action.version.version_no,
        newIdempotencyKey('agreement-offline'),
      )
      ElMessage.success(`${action.name} v${offline.version_no} 已下线`)
      confirmVisible.value = false
    }
    await refresh()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 409) {
        const conflict = describeConflict(caught)
        confirmError.value = conflict ? conflict.message : errorText(caught)
        confirmDetail.value = technicalDetail(caught)
        await refresh()
        return
      }
      if (caught.status === 422) {
        for (const item of caught.details) createFieldErrors[item.field] = humanizeReason(item.reason)
      }
      confirmError.value = errorText(caught)
      confirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    confirmSaving.value = false
  }
}

// ---------------------------------------------------------------- 版本详情

const versionVisible = ref(false)
const versionLoading = ref(false)
const versionDetail = ref<AgreementVersion | null>(null)

async function openVersion(version: AgreementVersionSummary): Promise<void> {
  versionVisible.value = true
  versionLoading.value = true
  versionDetail.value = null
  try {
    versionDetail.value = await fetchAgreementVersion(activeCode.value, version.version_no)
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(errorText(caught))
      versionVisible.value = false
      return
    }
    throw caught
  } finally {
    versionLoading.value = false
  }
}

onMounted(() => {
  void loadList()
})
</script>

<template>
  <div class="agreements-view">
    <PageHeader title="协议管理" description="注册协议 / 隐私政策的版本化维护：新建草稿、发布、下线">
      <template #actions>
        <el-button type="primary" :disabled="!detail" data-test="agreement-create" @click="openCreate">
          新建草稿（v{{ nextVersion }}）
        </el-button>
      </template>
    </PageHeader>

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="当前账号无权访问协议管理"
    >
      请联系管理员确认是否已开通协议维护权限。
    </el-alert>
    <ErrorState
      v-else-if="error"
      title="协议信息加载失败"
      :error="error"
      @retry="loadList"
    />

    <el-card v-else shadow="never" class="list-card">
      <div class="card-toolbar agreement-switch">
        <el-button
          v-for="item in agreements"
          :key="item.code"
          :type="item.code === activeCode ? 'primary' : 'default'"
          :data-test="`agreement-switch-${item.code}`"
          @click="switchAgreement(item.code)"
        >
          {{ item.name }}
        </el-button>
        <span v-if="detail" class="muted" data-test="agreement-current">
          当前生效：
          <template v-if="detail.current">
            v{{ detail.current.version_no }} · {{ detail.current.title }}（{{
              formatDateTime(detail.current.published_at)
            }}）
          </template>
          <template v-else>当前无生效版本，小程序暂不可读取</template>
        </span>
      </div>

      <TableSkeleton v-if="(loading || detailLoading) && !detail" :rows="5" :columns="skeletonColumns" />

      <el-empty v-else-if="!detail">
        <template #description>
          <p class="empty-title">
            {{ agreements.length === 0 ? '协议主档尚未初始化' : '暂未找到当前协议的版本信息' }}
          </p>
          <p class="el-empty__desc">
            {{
              agreements.length === 0
                ? '需要先初始化注册协议与隐私政策主档，才能维护版本'
                : '可重新加载协议详情，或切换到其他协议查看'
            }}
          </p>
        </template>
        <el-button type="primary" data-test="agreement-empty-reload" @click="loadList">
          重新加载
        </el-button>
      </el-empty>

      <template v-else>
        <div class="blockhead">
          <span class="blockhead__title">{{ detail.name }} 版本历史</span>
          <span class="blockhead__hint">共 {{ detail.versions.length }} 个版本</span>
        </div>
        <el-empty v-if="detail.versions.length === 0">
          <template #description>
            <p class="empty-title">该协议还没有版本</p>
            <p class="el-empty__desc">新建草稿并发布后，小程序即可读取当前生效版本</p>
          </template>
          <el-button type="primary" data-test="agreement-empty-create" @click="openCreate">
            新建草稿
          </el-button>
        </el-empty>
        <el-table
          v-else
          :data="detail.versions"
          v-loading="detailLoading"
          row-key="version_id"
          data-test="agreement-version-table"
        >
          <el-table-column label="版本号" width="90">
            <template #default="{ row }">
              <span class="num">v{{ row.version_no }}</span>
            </template>
          </el-table-column>
          <el-table-column prop="title" label="标题" min-width="200" />
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag :type="agreementStatusTagType(row.status)" size="small" disable-transitions>
                {{ agreementStatusLabel(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="生效时间" width="190">
            <template #default="{ row }">{{ formatDateTime(row.published_at) }}</template>
          </el-table-column>
          <el-table-column label="创建时间" width="190">
            <template #default="{ row }">{{ formatDateTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="操作" width="200" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openVersion(row)">查看正文</el-button>
              <el-button
                v-if="row.status === 'draft'"
                link
                type="primary"
                size="small"
                :data-test="`agreement-publish-${row.version_no}`"
                @click="askPublish(row)"
              >
                发布
              </el-button>
              <el-button
                v-if="row.status === 'published'"
                link
                type="danger"
                size="small"
                :data-test="`agreement-offline-${row.version_no}`"
                @click="askOffline(row)"
              >
                下线
              </el-button>
            </template>
          </el-table-column>
        </el-table>
        <p class="hint">
          版本标题与正文不可修改（要改只能新建版本）；同协议最多一版生效，发布新版会自动把旧版归档为已下线；下线后小程序将暂时无法读取该协议。
        </p>
      </template>
    </el-card>

    <!-- 新建草稿 -->
    <el-dialog
      v-model="createVisible"
      title="新建协议草稿"
      width="680px"
      :close-on-click-modal="false"
    >
      <el-form label-width="96px">
        <el-form-item label="协议" label-width="96px">
          <span>{{ activeName }}（{{ activeCode }}）</span>
        </el-form-item>
        <el-form-item label="标题" required :error="createFieldErrors.title">
          <el-input
            v-model="createForm.title"
            maxlength="100"
            placeholder="1–100 字"
            data-test="agreement-draft-title"
          />
        </el-form-item>
        <el-form-item label="正文 HTML" required :error="createFieldErrors.content_html">
          <el-input
            v-model="createForm.contentHtml"
            type="textarea"
            :rows="10"
            placeholder="富文本 HTML；保存时服务端白名单清洗，清洗后 1–50000 字"
            data-test="agreement-draft-content"
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="createVisible = false">取消</el-button>
        <el-button type="primary" data-test="agreement-draft-submit" @click="submitCreateForm">
          下一步：确认草稿
        </el-button>
      </template>
    </el-dialog>

    <!-- 版本正文 -->
    <el-dialog v-model="versionVisible" title="协议版本正文" width="760px">
      <div v-loading="versionLoading">
        <template v-if="versionDetail">
          <el-descriptions :column="2" border size="small">
            <el-descriptions-item label="协议">
              {{ activeName }}（{{ versionDetail.code }}）
            </el-descriptions-item>
            <el-descriptions-item label="版本号">
              <span class="num">v{{ versionDetail.version_no }}</span>
            </el-descriptions-item>
            <el-descriptions-item label="标题">{{ versionDetail.title }}</el-descriptions-item>
            <el-descriptions-item label="状态">
              <el-tag
                :type="agreementStatusTagType(versionDetail.status)"
                size="small"
                disable-transitions
              >
                {{ agreementStatusLabel(versionDetail.status) }}
              </el-tag>
            </el-descriptions-item>
            <el-descriptions-item label="生效时间">
              {{ formatDateTime(versionDetail.published_at) }}
            </el-descriptions-item>
            <el-descriptions-item label="创建时间">
              {{ formatDateTime(versionDetail.created_at) }}
            </el-descriptions-item>
          </el-descriptions>
          <h4 class="section-title">正文（服务端只读清洗后回显）</h4>
          <pre class="content-html" data-test="agreement-version-content">{{
            versionDetail.content_html
          }}</pre>
        </template>
      </div>
      <template #footer>
        <el-button @click="versionVisible = false">关闭</el-button>
      </template>
    </el-dialog>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      :title="confirmTitle"
      :changes="confirmChanges"
      :loading="confirmSaving"
      :error="confirmError"
      :error-detail="confirmDetail"
      :confirm-text="confirmText"
      :confirm-type="confirmType"
      :note="confirmNote"
      @confirm="confirmSubmit"
    />
  </div>
</template>

<style scoped>
.agreements-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.agreement-switch {
  flex-wrap: wrap;
  gap: var(--space-2);
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.hint {
  margin: var(--space-3) var(--space-5) var(--space-4);
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.section-title {
  margin: var(--space-4) 0 var(--space-2);
  color: var(--color-text-primary);
  font-size: var(--font-subheading-size);
  font-weight: var(--font-subheading-weight);
  line-height: var(--font-subheading-line-height);
}

.content-html {
  max-height: 320px;
  margin: 0;
  padding: var(--space-3);
  overflow: auto;
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
  color: var(--color-text-secondary);
  font-family: var(--font-family-mono);
  font-size: var(--font-mono-size);
  line-height: var(--font-mono-line-height);
  white-space: pre-wrap;
  word-break: break-all;
}
</style>
