<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import {
  changeSlotStatus,
  createPage,
  createSlot,
  deleteMaterial,
  fetchMaterials,
  fetchPages,
  fetchSlots,
  offlinePage,
  publishPage,
  rollbackPage,
  savePageDraft,
  updateMaterial,
  updateSlot,
  uploadMaterial,
} from '@/api/endpoints'
import type { SlotPayload, SlotResource } from '@/api/endpoints'
import { newIdempotencyKey } from '@/api/http'
import type { DecorationSlot, Material, PageItem, PageRollbackResult, PageVersion } from '@/api/types'

import {
  LINK_TYPES,
  SLOT_RESOURCE_LABELS,
  canOfflinePage,
  canPublishPage,
  canRollbackVersion,
  componentsToJson,
  describeApiError as describeError,
  editableVersion,
  nextSlotStatus,
  materialSizeText,
  pageStatusLabel,
  parseComponentsJson,
  rollbackSuccessMessage,
  slotStatusLabel,
  versionStatusLabel,
} from './decoration'

interface TabItem {
  key: 'pages' | SlotResource | 'materials'
  label: string
}

const tabs: TabItem[] = [
  { key: 'pages', label: '微页面' },
  { key: 'banners', label: 'Banner' },
  { key: 'nav-items', label: '导航' },
  { key: 'popup-ads', label: '弹窗广告' },
  { key: 'materials', label: '素材库' },
]

const activeTab = ref<'pages' | SlotResource | 'materials'>('pages')
const forbidden = ref(false)
const errorMessage = ref('')

function showError(caught: unknown): { forbidden: boolean; conflict: boolean } {
  const view = describeError(caught)
  errorMessage.value = view.message
  if (view.forbidden) forbidden.value = true
  ElMessage.error(view.message)
  return { forbidden: view.forbidden, conflict: view.conflict }
}

// ------------------------------ 微页面 ------------------------------
const pages = ref<PageItem[]>([])
const pagesTotal = ref(0)
const pagesLoading = ref(false)

async function loadPages(): Promise<void> {
  pagesLoading.value = true
  try {
    const res = await fetchPages(1, 50)
    pages.value = res.items
    pagesTotal.value = res.page.total
    forbidden.value = false
  } catch (caught) {
    showError(caught)
  } finally {
    pagesLoading.value = false
  }
}

function upsertPage(saved: PageItem): void {
  const index = pages.value.findIndex((item) => item.page_id === saved.page_id)
  if (index >= 0) {
    pages.value.splice(index, 1, saved)
  } else {
    pages.value.unshift(saved)
    pagesTotal.value += 1
  }
}

const defaultComponentsJson = JSON.stringify(
  [{ component_type: 'notice', sort_no: 1, title: '公告', config: {}, ref_ids: [] }],
  null,
  2,
)

const pageDialogVisible = ref(false)
const pageEditing = ref<PageItem | null>(null)
const pageSaving = ref(false)
const pageDialogError = ref('')
const pageForm = reactive({ slug: '', title: '', remark: '', componentsJson: defaultComponentsJson })

const pageVersions = computed<PageVersion[]>(() => pageEditing.value?.versions ?? [])

function openCreatePage(): void {
  pageEditing.value = null
  pageDialogError.value = ''
  pageForm.slug = ''
  pageForm.title = ''
  pageForm.remark = ''
  pageForm.componentsJson = defaultComponentsJson
  pageDialogVisible.value = true
}

function openEditPage(page: PageItem): void {
  pageEditing.value = page
  pageDialogError.value = ''
  pageForm.slug = page.slug
  pageForm.title = page.title
  const version = editableVersion(page.versions)
  pageForm.remark = version?.remark ?? ''
  pageForm.componentsJson = version ? componentsToJson(version.components) : defaultComponentsJson
  pageDialogVisible.value = true
}

async function savePage(): Promise<void> {
  let components
  try {
    components = parseComponentsJson(pageForm.componentsJson)
  } catch (caught) {
    pageDialogError.value = caught instanceof Error ? caught.message : '组件配置不合法'
    return
  }
  pageSaving.value = true
  pageDialogError.value = ''
  try {
    const saved = pageEditing.value
      ? await savePageDraft(pageEditing.value.page_id, {
          title: pageForm.title,
          remark: pageForm.remark,
          components,
        })
      : await createPage({
          slug: pageForm.slug,
          title: pageForm.title,
          remark: pageForm.remark,
          components,
        })
    upsertPage(saved)
    pageEditing.value = saved
    pageForm.title = saved.title
    const version = editableVersion(saved.versions)
    pageForm.remark = version?.remark ?? ''
    pageForm.componentsJson = version ? componentsToJson(version.components) : pageForm.componentsJson
    errorMessage.value = ''
    ElMessage.success('草稿已保存')
    pageDialogVisible.value = false
  } catch (caught) {
    const view = describeError(caught)
    pageDialogError.value = view.message
    ElMessage.error(view.message)
    if (view.conflict) await loadPages()
  } finally {
    pageSaving.value = false
  }
}

async function publishPageAction(page: PageItem): Promise<void> {
  try {
    const saved = await publishPage(page.page_id, newIdempotencyKey('page-publish'))
    upsertPage(saved)
    if (pageEditing.value?.page_id === saved.page_id) pageEditing.value = saved
    errorMessage.value = ''
    ElMessage.success('已发布')
  } catch (caught) {
    const view = showError(caught)
    if (view.conflict) {
      await loadPages()
      errorMessage.value = describeError(caught).message
    }
  }
}

async function offlinePageAction(page: PageItem): Promise<void> {
  try {
    const saved = await offlinePage(page.page_id)
    upsertPage(saved)
    if (pageEditing.value?.page_id === saved.page_id) pageEditing.value = saved
    errorMessage.value = ''
    ElMessage.success('已下线')
  } catch (caught) {
    const view = showError(caught)
    if (view.conflict) {
      await loadPages()
      errorMessage.value = describeError(caught).message
    }
  }
}

async function rollbackPageAction(page: PageItem, version: PageVersion): Promise<void> {
  try {
    const saved: PageRollbackResult = await rollbackPage(
      page.page_id,
      version.version_id,
      newIdempotencyKey('page-rollback'),
    )
    upsertPage(saved)
    pageEditing.value = saved
    const current = editableVersion(saved.versions)
    pageForm.title = saved.title
    pageForm.remark = current?.remark ?? ''
    pageForm.componentsJson = current ? componentsToJson(current.components) : pageForm.componentsJson
    errorMessage.value = ''
    ElMessage.success(rollbackSuccessMessage(saved, version.version_no))
  } catch (caught) {
    const view = showError(caught)
    if (view.conflict) {
      await loadPages()
      errorMessage.value = describeError(caught).message
    }
  }
}

// ------------------------------ Banner / 导航 / 弹窗 ------------------------------
const slots = ref<DecorationSlot[]>([])
const slotsTotal = ref(0)
const slotsLoading = ref(false)

function slotResource(): SlotResource {
  return activeTab.value === 'pages' || activeTab.value === 'materials' ? 'banners' : activeTab.value
}

async function loadSlots(): Promise<void> {
  if (activeTab.value === 'pages' || activeTab.value === 'materials') return
  slotsLoading.value = true
  try {
    const res = await fetchSlots(slotResource(), { page: 1, page_size: 50 })
    slots.value = res.items
    slotsTotal.value = res.page.total
    forbidden.value = false
  } catch (caught) {
    showError(caught)
  } finally {
    slotsLoading.value = false
  }
}

async function switchTab(tab: TabItem): Promise<void> {
  activeTab.value = tab.key
  errorMessage.value = ''
  if (tab.key === 'pages') {
    await loadPages()
  } else if (tab.key === 'materials') {
    await loadMaterials()
  } else {
    await loadSlots()
  }
}

// ------------------------------ 素材库（M5-02） ------------------------------
const materials = ref<Material[]>([])
const materialsTotal = ref(0)
const materialsLoading = ref(false)
const materialFile = ref<File | null>(null)
const materialName = ref('')
const materialKind = ref<'image' | 'file'>('image')
const materialUploading = ref(false)
const materialDialogVisible = ref(false)
const materialEditing = ref<Material | null>(null)
const materialEditError = ref('')
const materialEditForm = reactive({ name: '', kind: 'image' as 'image' | 'file' })

async function loadMaterials(): Promise<void> {
  materialsLoading.value = true
  try {
    const res = await fetchMaterials({ page: 1, page_size: 50 })
    materials.value = res.items
    materialsTotal.value = res.page.total
    forbidden.value = false
  } catch (caught) {
    showError(caught)
  } finally {
    materialsLoading.value = false
  }
}

function onMaterialFileChange(event: Event): void {
  const input = event.target as HTMLInputElement
  materialFile.value = input.files?.[0] ?? null
  if (materialFile.value && materialName.value.trim() === '') {
    materialName.value = materialFile.value.name.replace(/\.[^.]+$/, '')
  }
}

async function uploadMaterialAction(): Promise<void> {
  if (!materialFile.value) {
    ElMessage.warning('请选择要上传的素材文件')
    return
  }
  if (materialName.value.trim() === '') {
    ElMessage.warning('请填写素材名称')
    return
  }
  materialUploading.value = true
  try {
    const saved = await uploadMaterial(
      materialFile.value,
      materialName.value.trim(),
      materialKind.value,
      newIdempotencyKey('material'),
    )
    const index = materials.value.findIndex((item) => item.material_id === saved.material_id)
    if (index >= 0) {
      materials.value.splice(index, 1, saved)
    } else {
      materials.value.unshift(saved)
      materialsTotal.value += 1
    }
    materialFile.value = null
    materialName.value = ''
    errorMessage.value = ''
    ElMessage.success('素材已上传')
  } catch (caught) {
    showError(caught)
  } finally {
    materialUploading.value = false
  }
}

function openEditMaterial(item: Material): void {
  materialEditing.value = item
  materialEditError.value = ''
  materialEditForm.name = item.name
  materialEditForm.kind = item.kind
  materialDialogVisible.value = true
}

async function saveMaterialEdit(): Promise<void> {
  if (!materialEditing.value) return
  try {
    const saved = await updateMaterial(materialEditing.value.material_id, {
      name: materialEditForm.name,
      kind: materialEditForm.kind,
    })
    const index = materials.value.findIndex((item) => item.material_id === saved.material_id)
    if (index >= 0) materials.value.splice(index, 1, saved)
    errorMessage.value = ''
    ElMessage.success('素材已更新')
    materialDialogVisible.value = false
  } catch (caught) {
    const view = describeError(caught)
    materialEditError.value = view.message
    ElMessage.error(view.message)
  }
}

async function deleteMaterialAction(item: Material): Promise<void> {
  try {
    await deleteMaterial(item.material_id)
    materials.value = materials.value.filter((row) => row.material_id !== item.material_id)
    materialsTotal.value = Math.max(0, materialsTotal.value - 1)
    errorMessage.value = ''
    ElMessage.success('素材已删除')
  } catch (caught) {
    showError(caught)
  }
}

function upsertSlot(saved: DecorationSlot): void {
  const index = slots.value.findIndex((item) => item.id === saved.id)
  if (index >= 0) {
    slots.value.splice(index, 1, saved)
  } else {
    slots.value.push(saved)
    slotsTotal.value += 1
  }
}

const slotDialogVisible = ref(false)
const slotEditing = ref<DecorationSlot | null>(null)
const slotSaving = ref(false)
const slotDialogError = ref('')
const slotForm = reactive({
  title: '',
  image_file_id: '',
  link_type: 'none',
  link_ref: '',
  sort_no: 0,
  status: 'disabled',
  start_at: '',
  end_at: '',
})

function openCreateSlot(): void {
  slotEditing.value = null
  slotDialogError.value = ''
  slotForm.title = ''
  slotForm.image_file_id = ''
  slotForm.link_type = 'none'
  slotForm.link_ref = ''
  slotForm.sort_no = 0
  slotForm.status = 'disabled'
  slotForm.start_at = ''
  slotForm.end_at = ''
  slotDialogVisible.value = true
}

function openEditSlot(slot: DecorationSlot): void {
  slotEditing.value = slot
  slotDialogError.value = ''
  slotForm.title = slot.title
  slotForm.image_file_id = slot.image_file_id == null ? '' : String(slot.image_file_id)
  slotForm.link_type = slot.link_type
  slotForm.link_ref = slot.link_ref
  slotForm.sort_no = slot.sort_no
  slotForm.status = slot.status
  slotForm.start_at = slot.start_at ?? ''
  slotForm.end_at = slot.end_at ?? ''
  slotDialogVisible.value = true
}

function toIsoOrNull(value: string): string | null {
  const trimmed = value.trim()
  if (trimmed === '') return null
  return trimmed
}

function slotPayload(): SlotPayload {
  const rawFile = slotForm.image_file_id.trim()
  return {
    title: slotForm.title,
    image_file_id: rawFile === '' ? null : Number(rawFile),
    link_type: slotForm.link_type,
    link_ref: slotForm.link_ref,
    sort_no: Number(slotForm.sort_no),
    status: slotForm.status,
    start_at: toIsoOrNull(slotForm.start_at),
    end_at: toIsoOrNull(slotForm.end_at),
  }
}

async function saveSlot(): Promise<void> {
  slotSaving.value = true
  slotDialogError.value = ''
  try {
    const resource = slotResource()
    const payload = slotPayload()
    const saved = slotEditing.value
      ? await updateSlot(resource, slotEditing.value.id, payload)
      : await createSlot(resource, payload)
    upsertSlot(saved)
    errorMessage.value = ''
    ElMessage.success('已保存')
    slotDialogVisible.value = false
  } catch (caught) {
    const view = describeError(caught)
    slotDialogError.value = view.message
    ElMessage.error(view.message)
    if (view.conflict) await loadSlots()
  } finally {
    slotSaving.value = false
  }
}

async function toggleSlot(slot: DecorationSlot): Promise<void> {
  const target = nextSlotStatus(slot.status)
  try {
    const saved = await changeSlotStatus(slotResource(), slot.id, target)
    upsertSlot(saved)
    errorMessage.value = ''
    ElMessage.success(target === 'enabled' ? '已上线' : '已停用')
  } catch (caught) {
    const view = showError(caught)
    if (view.conflict) {
      await loadSlots()
      errorMessage.value = describeError(caught).message
    }
  }
}

const currentResourceLabel = computed(() => SLOT_RESOURCE_LABELS[slotResource()])

onMounted(() => {
  void loadPages()
})
</script>

<template>
  <div class="decoration-view">
    <div class="tabs">
      <el-button
        v-for="tab in tabs"
        :key="tab.key"
        size="small"
        :type="activeTab === tab.key ? 'primary' : 'default'"
        @click="switchTab(tab)"
      >
        {{ tab.label }}
      </el-button>
    </div>

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="无权限访问装修配置（需要 marketing.decorate 授权）"
      style="margin-bottom: 12px"
    />
    <el-alert
      v-if="errorMessage"
      type="error"
      :closable="false"
      show-icon
      :title="errorMessage"
      style="margin-bottom: 12px"
    />

    <template v-if="activeTab === 'pages'">
      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>微页面（共 {{ pagesTotal }} 个）</span>
            <div class="tools">
              <el-button @click="loadPages">刷新</el-button>
              <el-button type="primary" @click="openCreatePage">新建微页面</el-button>
            </div>
          </div>
        </template>

        <el-skeleton v-if="pagesLoading" :rows="4" animated />
        <el-empty v-else-if="pages.length === 0" description="还没有微页面" />
        <el-table v-else :data="pages" border stripe row-key="page_id">
          <el-table-column prop="page_id" label="ID" width="70" />
          <el-table-column prop="slug" label="slug" min-width="140" />
          <el-table-column prop="title" label="标题" min-width="160" />
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ pageStatusLabel(row.status) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column prop="latest_version_no" label="最新版本" width="90" />
          <el-table-column label="操作" width="300" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openEditPage(row)">编辑/版本</el-button>
              <el-button
                link
                type="primary"
                size="small"
                :disabled="!canPublishPage(row.versions)"
                @click="publishPageAction(row)"
              >
                发布
              </el-button>
              <el-button
                link
                type="warning"
                size="small"
                :disabled="!canOfflinePage(row.status)"
                @click="offlinePageAction(row)"
              >
                下线
              </el-button>
            </template>
          </el-table-column>
        </el-table>
      </el-card>
    </template>

    <template v-else-if="activeTab === 'materials'">
      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>素材库（共 {{ materialsTotal }} 个；仅公开文件可被装修引用）</span>
            <div class="tools">
              <el-button @click="loadMaterials">刷新</el-button>
            </div>
          </div>
        </template>

        <div class="material-upload">
          <input
            type="file"
            accept="image/png,image/jpeg,application/pdf"
            class="material-file-input"
            @change="onMaterialFileChange"
          />
          <el-input v-model="materialName" placeholder="素材名称" style="width: 220px" maxlength="100" />
          <el-select v-model="materialKind" style="width: 120px">
            <el-option label="图片" value="image" />
            <el-option label="文件" value="file" />
          </el-select>
          <el-button type="primary" :loading="materialUploading" @click="uploadMaterialAction">
            上传素材
          </el-button>
        </div>

        <el-skeleton v-if="materialsLoading" :rows="4" animated />
        <el-empty v-else-if="materials.length === 0" description="还没有素材" />
        <el-table v-else :data="materials" border stripe row-key="material_id">
          <el-table-column prop="material_id" label="ID" width="70" />
          <el-table-column prop="name" label="名称" min-width="160" />
          <el-table-column label="类型" width="90">
            <template #default="{ row }">{{ row.kind === 'image' ? '图片' : '文件' }}</template>
          </el-table-column>
          <el-table-column prop="file_id" label="文件 ID" width="90" />
          <el-table-column prop="mime" label="MIME" width="130" />
          <el-table-column label="大小" width="100">
            <template #default="{ row }">{{ materialSizeText(row.size_bytes) }}</template>
          </el-table-column>
          <el-table-column label="可见性" width="90">
            <template #default="{ row }">{{ row.visibility }}</template>
          </el-table-column>
          <el-table-column label="操作" width="150" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openEditMaterial(row)">编辑</el-button>
              <el-button link type="danger" size="small" @click="deleteMaterialAction(row)">删除</el-button>
            </template>
          </el-table-column>
        </el-table>
      </el-card>
    </template>

    <template v-else>
      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>{{ currentResourceLabel }}（共 {{ slotsTotal }} 项）</span>
            <div class="tools">
              <el-button @click="loadSlots">刷新</el-button>
              <el-button type="primary" @click="openCreateSlot">新建{{ currentResourceLabel }}</el-button>
            </div>
          </div>
        </template>

        <el-skeleton v-if="slotsLoading" :rows="4" animated />
        <el-empty v-else-if="slots.length === 0" :description="`还没有${currentResourceLabel}`" />
        <el-table v-else :data="slots" border stripe row-key="id">
          <el-table-column prop="id" label="ID" width="70" />
          <el-table-column prop="title" label="标题" min-width="160" />
          <el-table-column label="链接" min-width="180">
            <template #default="{ row }">{{ row.link_type }} / {{ row.link_ref || '—' }}</template>
          </el-table-column>
          <el-table-column prop="sort_no" label="排序" width="80" />
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ slotStatusLabel(row.status) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openEditSlot(row)">编辑</el-button>
              <el-button link type="primary" size="small" @click="toggleSlot(row)">
                {{ row.status === 'enabled' ? '停用' : '上线' }}
              </el-button>
            </template>
          </el-table-column>
        </el-table>
      </el-card>
    </template>

    <el-dialog
      v-model="pageDialogVisible"
      :title="pageEditing ? `编辑微页面 #${pageEditing.page_id}` : '新建微页面'"
      width="720px"
    >
      <el-alert v-if="pageDialogError" type="error" :closable="false" :title="pageDialogError" />
      <el-form label-width="110px">
        <el-form-item v-if="!pageEditing" label="slug">
          <el-input v-model="pageForm.slug" placeholder="小写字母/数字/连字符，例如 member-day" />
        </el-form-item>
        <el-form-item label="标题">
          <el-input v-model="pageForm.title" maxlength="100" show-word-limit placeholder="页面标题" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="pageForm.remark" maxlength="500" placeholder="备注（可选）" />
        </el-form-item>
        <el-form-item label="组件 JSON">
          <el-input v-model="pageForm.componentsJson" type="textarea" :rows="10" />
        </el-form-item>
      </el-form>

      <template v-if="pageEditing">
        <el-divider content-position="left">版本历史</el-divider>
        <el-table :data="pageVersions" size="small" border row-key="version_id">
          <el-table-column prop="version_no" label="版本" width="70" />
          <el-table-column prop="title" label="标题" min-width="140" />
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ versionStatusLabel(row.status) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="组件数" width="80">
            <template #default="{ row }">{{ row.components.length }}</template>
          </el-table-column>
          <el-table-column label="操作" width="120">
            <template #default="{ row }">
              <el-button
                link
                type="primary"
                size="small"
                :disabled="!canRollbackVersion(row.status)"
                @click="rollbackPageAction(pageEditing, row)"
              >
                回滚到此版本
              </el-button>
            </template>
          </el-table-column>
        </el-table>
      </template>

      <template #footer>
        <el-button @click="pageDialogVisible = false">关闭</el-button>
        <el-button type="primary" :loading="pageSaving" @click="savePage">保存草稿</el-button>
      </template>
    </el-dialog>

    <el-dialog
      v-model="slotDialogVisible"
      :title="slotEditing ? `编辑${currentResourceLabel}` : `新建${currentResourceLabel}`"
      width="620px"
    >
      <el-alert v-if="slotDialogError" type="error" :closable="false" :title="slotDialogError" />
      <el-form label-width="110px">
        <el-form-item label="标题">
          <el-input v-model="slotForm.title" maxlength="100" show-word-limit placeholder="运营位标题" />
        </el-form-item>
        <el-form-item label="图片文件 ID">
          <el-input v-model="slotForm.image_file_id" placeholder="可留空；文件须先经上传接口获得" />
        </el-form-item>
        <el-form-item label="链接类型">
          <el-select v-model="slotForm.link_type" style="width: 100%">
            <el-option v-for="type in LINK_TYPES" :key="type" :label="type" :value="type" />
          </el-select>
        </el-form-item>
        <el-form-item label="链接目标">
          <el-input v-model="slotForm.link_ref" placeholder="非 none 必填；url 须 http(s):// 开头" />
        </el-form-item>
        <el-form-item label="排序">
          <el-input-number v-model="slotForm.sort_no" :min="0" />
        </el-form-item>
        <el-form-item label="开始时间">
          <el-input v-model="slotForm.start_at" placeholder="ISO 时间，可留空" />
        </el-form-item>
        <el-form-item label="结束时间">
          <el-input v-model="slotForm.end_at" placeholder="ISO 时间，可留空" />
        </el-form-item>
        <el-form-item v-if="!slotEditing" label="初始状态">
          <el-select v-model="slotForm.status" style="width: 100%">
            <el-option label="已停用" value="disabled" />
            <el-option label="已上线" value="enabled" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="slotDialogVisible = false">关闭</el-button>
        <el-button type="primary" :loading="slotSaving" @click="saveSlot">保存</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="materialDialogVisible" title="编辑素材" width="520px">
      <el-alert v-if="materialEditError" type="error" :closable="false" :title="materialEditError" />
      <el-form label-width="90px">
        <el-form-item label="名称">
          <el-input v-model="materialEditForm.name" maxlength="100" placeholder="素材名称" />
        </el-form-item>
        <el-form-item label="类型">
          <el-select v-model="materialEditForm.kind" style="width: 100%">
            <el-option label="图片" value="image" />
            <el-option label="文件" value="file" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="materialDialogVisible = false">关闭</el-button>
        <el-button type="primary" @click="saveMaterialEdit">保存</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.decoration-view {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tabs {
  display: flex;
  gap: 8px;
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.tools {
  display: flex;
  gap: 8px;
  align-items: center;
}

.material-upload {
  display: flex;
  gap: 8px;
  align-items: center;
  margin-bottom: 12px;
  flex-wrap: wrap;
}
</style>
