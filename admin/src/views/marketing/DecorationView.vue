<script setup lang="ts">
/** 营销装修与素材库；S8 口径：不做店铺主题色配置，视觉走设计 token。 */
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  changeSlotStatus,
  createMaterialGroup,
  createPage,
  createSlot,
  deleteMaterial,
  deleteMaterialGroup,
  fetchMaterialPreview,
  fetchMaterialGroups,
  fetchMaterials,
  fetchPages,
  fetchSlots,
  offlinePage,
  publishPage,
  rollbackPage,
  savePageDraft,
  updateMaterial,
  updateMaterialGroup,
  updateSlot,
  uploadMaterial,
} from '@/api/endpoints'
import type { SlotPayload, SlotResource } from '@/api/endpoints'
import { newIdempotencyKey } from '@/api/http'
import type {
  DecorationSlot,
  Material,
  MaterialGroup,
  PageItem,
  PageRollbackResult,
  PageVersion,
} from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { useQueryTab } from '@/composables/useQueryTab'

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
  appendImageComponent,
  materialSizeText,
  pageStatusLabel,
  parseComponentsJson,
  rollbackSuccessMessage,
  slotStatusLabel,
  versionStatusLabel,
} from './decoration'

type DecorationTab = 'pages' | SlotResource | 'materials'
const DECORATION_TAB_KEYS: readonly DecorationTab[] = [
  'pages',
  'banners',
  'nav-items',
  'popup-ads',
  'materials',
]

const pageSkeletonColumns = [
  { span: 70, bar: 42 },
  { span: 140, bar: 64 },
  { span: 160, bar: 72 },
  { span: 100, bar: 50 },
  { span: 90, bar: 48 },
  { span: 260, bar: 48 },
]

const materialSkeletonColumns = [
  { span: 70, bar: 42 },
  { span: 160, bar: 72 },
  { span: 90, bar: 48 },
  { span: 90, bar: 48 },
  { span: 130, bar: 58 },
  { span: 100, bar: 50 },
  { span: 90, bar: 48 },
  { span: 140, bar: 48 },
]

const slotSkeletonColumns = [
  { span: 70, bar: 42 },
  { span: 160, bar: 72 },
  { span: 180, bar: 74 },
  { span: 80, bar: 46 },
  { span: 100, bar: 50 },
  { span: 160, bar: 48 },
]

const pickerSkeletonColumns = [
  { span: 100, bar: 60 },
  { span: 120, bar: 68 },
  { span: 80, bar: 45 },
]

const activeTab = useQueryTab<DecorationTab>(DECORATION_TAB_KEYS, 'pages')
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

async function loadTab(tab: DecorationTab): Promise<void> {
  errorMessage.value = ''
  if (tab === 'pages') {
    await loadPages()
  } else if (tab === 'materials') {
    await reloadMaterialsAndGroups()
  } else {
    await loadSlots()
  }
}

// ------------------------------ 素材库（M5-02；B5 扩视频 + 分组 S9/0027） ------------------------------
const MATERIAL_PAGE_SIZE = 50
const materials = ref<Material[]>([])
const materialsTotal = ref(0)
const materialsPage = ref(1)
const materialsLoading = ref(false)
const materialFile = ref<File | null>(null)
const materialFileInput = ref<HTMLInputElement | null>(null)
const materialName = ref('')
const materialKind = ref<'image' | 'video' | 'file'>('image')
const materialUploading = ref(false)
const materialDialogVisible = ref(false)
const materialEditing = ref<Material | null>(null)
const materialEditError = ref('')
const materialEditForm = reactive({ name: '', kind: 'image' as 'image' | 'video' | 'file' })

/** 分组列表与筛选：'all' 全部 / 'none' 未分组 / number 具体分组 id。 */
const materialGroups = ref<MaterialGroup[]>([])
const materialGroupFilter = ref<'all' | 'none' | number>('all')
const materialNewGroupVisible = ref(false)
const materialNewGroupName = ref('')
/** P1-4 写动作防重：建组/删组/入组各自独立 loading。 */
const materialGroupSaving = ref(false)
const materialGroupDeletingId = ref<number | null>(null)
const materialAssignSavingId = ref<number | null>(null)

function materialGroupQuery(): { group_id?: number; ungrouped?: boolean } {
  if (materialGroupFilter.value === 'none') return { ungrouped: true }
  if (typeof materialGroupFilter.value === 'number') return { group_id: materialGroupFilter.value }
  return {}
}

async function loadMaterialGroups(): Promise<void> {
  try {
    const res = await fetchMaterialGroups()
    materialGroups.value = res.items
    forbidden.value = false
  } catch (caught) {
    // P1-6：分组接口失败不阻断素材列表——清空分组并统一走 showError 提示
    // （此前注释写「静默留空」但实际调了 showError，已把注释与行为对齐）
    materialGroups.value = []
    void showError(caught)
  }
}

async function loadMaterials(): Promise<void> {
  materialsLoading.value = true
  try {
    const res = await fetchMaterials({ ...materialGroupQuery(), page: materialsPage.value, page_size: MATERIAL_PAGE_SIZE })
    materials.value = res.items
    materialsTotal.value = res.page.total
    forbidden.value = false
  } catch (caught) {
    showError(caught)
  } finally {
    materialsLoading.value = false
  }
}

async function reloadMaterialsAndGroups(): Promise<void> {
  await Promise.all([loadMaterials(), loadMaterialGroups()])
}

/** P1-5 素材分页器：翻页与筛选切换都走 loadMaterials（筛选切换回到第 1 页）。 */
async function changeMaterialsPage(next: number): Promise<void> {
  materialsPage.value = next
  await loadMaterials()
}

function materialGroupLabel(id: number): string {
  return materialGroups.value.find((group) => group.group_id === id)?.name ?? `分组 #${id}`
}

async function createGroupAction(): Promise<void> {
  const name = materialNewGroupName.value.trim()
  if (!name) {
    ElMessage.warning('请填写分组名称')
    return
  }
  if (materialGroupSaving.value) return // P1-4 防重：提交中忽略重复点击
  materialGroupSaving.value = true
  try {
    await createMaterialGroup({ name })
    materialNewGroupName.value = ''
    materialNewGroupVisible.value = false
    ElMessage.success('分组已创建')
    await loadMaterialGroups()
  } catch (caught) {
    showError(caught)
  } finally {
    materialGroupSaving.value = false
  }
}

/** P1-4 删组走确认框：明确「素材仅解绑、不删文件」；确认期间防重。 */
async function removeGroupAction(group: MaterialGroup): Promise<void> {
  if (materialGroupDeletingId.value !== null) return
  try {
    await ElMessageBox.confirm(
      `确定删除分组「${group.name}」吗？分组内素材仅解绑、不会删除素材文件；被引用或仍有素材时服务端会拒绝。`,
      '删除素材分组',
      { confirmButtonText: '删除分组', cancelButtonText: '取消', type: 'warning' },
    )
  } catch (caught) {
    // 用户点取消/关闭不算错误
    if (caught !== 'cancel' && caught !== 'close') showError(caught)
    return
  }
  materialGroupDeletingId.value = group.group_id
  try {
    await deleteMaterialGroup(group.group_id)
    ElMessage.success('分组已删除（素材仅解绑）')
    if (materialGroupFilter.value === group.group_id) materialGroupFilter.value = 'all'
    await reloadMaterialsAndGroups()
  } catch (caught) {
    showError(caught)
  } finally {
    materialGroupDeletingId.value = null
  }
}

/** P1-5：分组改名（updateMaterialGroup 此前无 UI 调用点）。 */
async function renameGroupAction(group: MaterialGroup): Promise<void> {
  try {
    const { value } = await ElMessageBox.prompt('请输入新的分组名称', '重命名分组', {
      confirmButtonText: '保存',
      cancelButtonText: '取消',
      inputValue: group.name,
      inputValidator: (v: string) => (v.trim() ? true : '分组名称不能为空'),
    })
    await updateMaterialGroup(group.group_id, { name: value.trim() })
    ElMessage.success('分组已重命名')
    await reloadMaterialsAndGroups()
  } catch (caught) {
    // 用户点取消不算错误；其余报错走统一提示。
    if (caught !== 'cancel' && caught !== 'close') showError(caught)
  }
}

async function assignMaterialGroup(item: Material, groupId: number | null): Promise<void> {
  if (materialAssignSavingId.value !== null) return // P1-4 防重：入组提交中忽略重复变更
  materialAssignSavingId.value = item.material_id
  try {
    const saved = await updateMaterial(item.material_id, {
      name: item.name,
      kind: item.kind,
      group_id: groupId,
    })
    const index = materials.value.findIndex((row) => row.material_id === saved.material_id)
    if (index >= 0) materials.value.splice(index, 1, saved)
    ElMessage.success(groupId === null ? '已移出分组' : '已入组')
    await reloadMaterialsAndGroups()
  } catch (caught) {
    showError(caught)
  } finally {
    materialAssignSavingId.value = null
  }
}

function materialKindLabel(kind: Material['kind']): string {
  if (kind === 'image') return '图片'
  if (kind === 'video') return '视频'
  return '文件'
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
    // 当前筛选了具体分组时，新上传素材直接归入该分组（'all'/'none' 不带 group_id）
    const groupId = typeof materialGroupFilter.value === 'number' ? materialGroupFilter.value : undefined
    const saved = await uploadMaterial(
      materialFile.value,
      materialName.value.trim(),
      materialKind.value,
      newIdempotencyKey('material'),
      groupId,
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
const slotPreviewUrl = ref('')

// 弹窗广告活动预览（A34：GET /admin/popup-ads 已返回素材与文案，前端渲染预览）
const popupPreviewVisible = ref(false)
const popupPreviewSlot = ref<DecorationSlot | null>(null)
const popupPreviewUrl = ref('')
const popupPreviewLoading = ref(false)
const popupPreviewError = ref('')
let popupPreviewSeq = 0

function revokeObjectUrl(url: string): void {
  if (!url) return
  if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
    URL.revokeObjectURL(url)
  }
}

function clearPopupPreviewUrl(): void {
  revokeObjectUrl(popupPreviewUrl.value)
  popupPreviewUrl.value = ''
}

async function openPopupPreview(slot: DecorationSlot): Promise<void> {
  const seq = ++popupPreviewSeq
  clearPopupPreviewUrl()
  popupPreviewSlot.value = slot
  popupPreviewError.value = ''
  popupPreviewVisible.value = true
  popupPreviewLoading.value = false
  if (slot.image_file_id === null) return
  popupPreviewLoading.value = true
  try {
    const url = await fetchMaterialPreview(slot.image_file_id)
    if (seq !== popupPreviewSeq || !popupPreviewVisible.value) {
      revokeObjectUrl(url)
      return
    }
    popupPreviewUrl.value = url
  } catch {
    if (seq === popupPreviewSeq) {
      popupPreviewError.value = '图片预览加载失败（需公开素材或具备读取权限）'
    }
  } finally {
    if (seq === popupPreviewSeq) popupPreviewLoading.value = false
  }
}

watch(popupPreviewVisible, (visible) => {
  if (!visible) {
    popupPreviewSeq += 1
    popupPreviewLoading.value = false
    clearPopupPreviewUrl()
  }
})

onBeforeUnmount(() => {
  popupPreviewSeq += 1
  clearPopupPreviewUrl()
})

// 素材选择器（按类型筛选 image + 缩略预览 + 选中回填）
const pickerVisible = ref(false)
const pickerTarget = ref<'slot' | 'pageImage' | null>(null)
const pickerLoading = ref(false)
const pickerError = ref('')
const pickerMaterials = ref<Array<Material & { preview_url: string }>>([])

async function openMaterialPicker(target: 'slot' | 'pageImage'): Promise<void> {
  pickerTarget.value = target
  pickerVisible.value = true
  pickerLoading.value = true
  pickerError.value = ''
  try {
    const res = await fetchMaterials({ kind: 'image', page: 1, page_size: 50 })
    pickerMaterials.value = await Promise.all(
      res.items.map(async (item) => {
        let previewUrl = ''
        try {
          previewUrl = await fetchMaterialPreview(item.file_id)
        } catch {
          previewUrl = ''
        }
        return { ...item, preview_url: previewUrl }
      }),
    )
  } catch (caught) {
    const view = describeError(caught)
    pickerError.value = view.message
    ElMessage.error(view.message)
    pickerMaterials.value = []
  } finally {
    pickerLoading.value = false
  }
}

function chooseMaterial(item: Material & { preview_url: string }): void {
  if (pickerTarget.value === 'slot') {
    slotForm.image_file_id = String(item.file_id)
    slotPreviewUrl.value = item.preview_url
  } else if (pickerTarget.value === 'pageImage') {
    try {
      pageForm.componentsJson = appendImageComponent(pageForm.componentsJson, {
        file_id: item.file_id,
        name: item.name,
      })
      pageDialogError.value = ''
      ElMessage.success(`已插入图片组件：${item.name}`)
    } catch (caught) {
      pageDialogError.value =
        caught instanceof Error ? caught.message : '组件 JSON 无法解析，无法插入图片组件'
    }
  }
  pickerVisible.value = false
}

function clearSlotImage(): void {
  slotForm.image_file_id = ''
  slotPreviewUrl.value = ''
}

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
  slotPreviewUrl.value = ''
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
  slotPreviewUrl.value = ''
  if (slot.image_file_id !== null) {
    const fileId = slot.image_file_id
    void fetchMaterialPreview(fileId)
      .then((url) => {
        if (slotEditing.value?.image_file_id === fileId) slotPreviewUrl.value = url
      })
      .catch(() => {})
  }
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

watch(
  activeTab,
  (tab) => {
    void loadTab(tab)
  },
  { immediate: true },
)

// P1-5：分组筛选切换时回到第 1 页再重新拉取，避免残留旧页偏移。
watch(materialGroupFilter, () => {
  materialsPage.value = 1
  void loadMaterials()
})
</script>

<template>
  <div class="decoration-view">
    <PageHeader title="装修配置" description="维护微页面、Banner、导航、弹窗广告与素材库" />

    <template v-if="activeTab === 'pages'">
      <el-card shadow="never" class="list-card">
        <div class="blockhead">
          <span class="blockhead__title">微页面</span>
          <span class="blockhead__hint">新建微页面并编辑组件草稿，发布后可在小程序访问</span>
        </div>
        <div class="card-toolbar">
          <el-button @click="loadPages">刷新</el-button>
          <el-button type="primary" @click="openCreatePage">新建微页面</el-button>
        </div>
        <div class="card-pad">
          <el-alert
            v-if="forbidden"
            type="error"
            :closable="false"
            show-icon
            title="无权限访问装修配置（需要 marketing.decorate 授权）"
          />
          <el-alert v-if="errorMessage" type="error" :closable="false" show-icon :title="errorMessage" />
        </div>

        <TableSkeleton v-if="pagesLoading && pages.length === 0" :rows="8" :columns="pageSkeletonColumns" />
        <div v-else-if="pages.length === 0" class="card-pad">
          <el-empty>
            <template #description>
              <p>还没有微页面</p>
              <p class="el-empty__desc">新建微页面并编辑组件草稿，发布后可在小程序访问</p>
            </template>
            <el-button type="primary" @click="openCreatePage">新建微页面</el-button>
          </el-empty>
        </div>
        <template v-else>
          <el-table :data="pages" v-loading="pagesLoading" row-key="page_id">
            <el-table-column prop="page_id" label="ID" min-width="70" />
            <el-table-column prop="slug" label="slug" min-width="140" />
            <el-table-column prop="title" label="标题" min-width="160" />
            <el-table-column label="状态" min-width="100">
              <template #default="{ row }">
                <el-tag size="small" disable-transitions>{{ pageStatusLabel(row.status) }}</el-tag>
              </template>
            </el-table-column>
            <el-table-column prop="latest_version_no" label="最新版本" min-width="90" />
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
          <div class="list-pager">
            <span class="pager-note">共 {{ pagesTotal }} 个微页面</span>
          </div>
        </template>
      </el-card>
    </template>

    <template v-else-if="activeTab === 'materials'">
      <el-card shadow="never" class="list-card">
        <div class="blockhead">
          <span class="blockhead__title">素材库</span>
          <span class="blockhead__hint">仅公开文件可被装修引用；支持图片、视频与文件素材，按分组筛选与入组</span>
        </div>
        <div class="card-toolbar">
          <input
            ref="materialFileInput"
            type="file"
            accept="image/png,image/jpeg,application/pdf,video/mp4,video/webm,video/quicktime,video/ogg,video/x-msvideo,video/mpeg,video/x-matroska,video/3gpp"
            class="material-file-input"
            @change="onMaterialFileChange"
          />
          <el-button @click="materialFileInput?.click()">选择文件</el-button>
          <span v-if="materialFile" class="material-file-name">{{ materialFile.name }}</span>
          <el-input v-model="materialName" placeholder="素材名称" style="width: 220px" maxlength="100" />
          <el-select v-model="materialKind" style="width: 120px" data-test="material-kind">
            <el-option label="图片" value="image" />
            <el-option label="视频" value="video" />
            <el-option label="文件" value="file" />
          </el-select>
          <el-button type="primary" :loading="materialUploading" data-test="upload-material" @click="uploadMaterialAction">
            上传素材
          </el-button>
          <el-select v-model="materialGroupFilter" style="width: 180px" data-test="material-group-filter">
            <el-option label="全部分组" value="all" />
            <el-option label="未分组" value="none" />
            <el-option
              v-for="group in materialGroups"
              :key="group.group_id"
              :label="`${group.name}（${group.material_count}）`"
              :value="group.group_id"
            />
          </el-select>
          <el-button data-test="open-new-group" @click="materialNewGroupVisible = true">新建分组</el-button>
          <el-button @click="reloadMaterialsAndGroups">刷新</el-button>
        </div>
        <div v-if="materialGroups.length > 0" class="card-toolbar material-group-bar">
          <template v-for="group in materialGroups" :key="group.group_id">
            <!-- P1-4：chip 是真筛选 toggle（此前假样式、内嵌删除链接不可用）；改名/删除为独立按钮 -->
            <span
              class="material-group-chip"
              :class="{ 'material-group-chip--active': materialGroupFilter === group.group_id }"
              role="button"
              :aria-pressed="materialGroupFilter === group.group_id"
              tabindex="0"
              data-test="group-filter-chip"
              @click="materialGroupFilter = materialGroupFilter === group.group_id ? 'all' : group.group_id"
              @keydown.enter.prevent="materialGroupFilter = materialGroupFilter === group.group_id ? 'all' : group.group_id"
              @keydown.space.prevent="materialGroupFilter = materialGroupFilter === group.group_id ? 'all' : group.group_id"
            >
              {{ group.name }}（{{ group.material_count }}）
            </span>
            <el-button
              link
              type="primary"
              size="small"
              data-test="rename-group"
              @click="renameGroupAction(group)"
            >
              改名
            </el-button>
            <el-button
              link
              type="danger"
              size="small"
              data-test="remove-group"
              :loading="materialGroupDeletingId === group.group_id"
              :disabled="materialGroupDeletingId !== null && materialGroupDeletingId !== group.group_id"
              @click="removeGroupAction(group)"
            >
              删除
            </el-button>
          </template>
        </div>
        <div class="card-pad">
          <el-alert
            v-if="forbidden"
            type="error"
            :closable="false"
            show-icon
            title="无权限访问装修配置（需要 marketing.decorate 授权）"
          />
          <el-alert v-if="errorMessage" type="error" :closable="false" show-icon :title="errorMessage" />
        </div>

        <TableSkeleton v-if="materialsLoading && materials.length === 0" :rows="8" :columns="materialSkeletonColumns" />
        <div v-else-if="materials.length === 0" class="card-pad">
          <el-empty>
            <template #description>
              <p>还没有素材</p>
              <p class="el-empty__desc">在上方上传图片、视频或文件素材后，可在装修组件中引用</p>
            </template>
            <el-button type="primary" @click="reloadMaterialsAndGroups">刷新</el-button>
          </el-empty>
        </div>
        <template v-else>
          <el-table :data="materials" v-loading="materialsLoading" row-key="material_id" data-test="materials-table">
            <el-table-column prop="material_id" label="ID" min-width="70" />
            <el-table-column prop="name" label="名称" min-width="160" />
            <el-table-column label="类型" min-width="90">
              <template #default="{ row }">{{ materialKindLabel(row.kind) }}</template>
            </el-table-column>
            <el-table-column prop="file_id" label="文件 ID" min-width="90" />
            <el-table-column prop="mime" label="MIME" min-width="140" />
            <el-table-column label="大小" min-width="100">
              <template #default="{ row }">{{ materialSizeText(row.size_bytes) }}</template>
            </el-table-column>
            <el-table-column label="所属分组" min-width="150">
              <template #default="{ row }">
                <!-- P1-6：分组列表失败/为空时，裸 id 兜底为「分组 #id」，不再与同行分组名自相矛盾 -->
                {{ row.group_name || (row.group_id ? materialGroupLabel(row.group_id) : '未分组') }}
              </template>
            </el-table-column>
            <el-table-column label="入组" min-width="200">
              <template #default="{ row }">
                <el-select
                  :model-value="row.group_id ?? undefined"
                  placeholder="选择分组"
                  size="small"
                  clearable
                  data-test="assign-group"
                  :disabled="materialAssignSavingId !== null"
                  @change="(value: number | undefined) => assignMaterialGroup(row, value ?? null)"
                >
                  <!-- P1-6：未知分组 id（分组加载失败/已删）兜底一个不可用项，避免 select 显示裸数字 -->
                  <el-option
                    v-if="row.group_id && !materialGroups.some((group) => group.group_id === row.group_id)"
                    :value="row.group_id"
                    :label="materialGroupLabel(row.group_id)"
                    disabled
                  />
                  <el-option
                    v-for="group in materialGroups"
                    :key="group.group_id"
                    :label="group.name"
                    :value="group.group_id"
                  />
                </el-select>
                <span v-if="materialAssignSavingId === row.material_id" class="assign-hint">保存中…</span>
              </template>
            </el-table-column>
            <el-table-column label="操作" width="150" fixed="right">
              <template #default="{ row }">
                <el-button link type="primary" size="small" @click="openEditMaterial(row)">编辑</el-button>
                <el-button link type="danger" size="small" @click="deleteMaterialAction(row)">删除</el-button>
              </template>
            </el-table-column>
          </el-table>
          <div class="list-pager">
            <el-pagination
              :current-page="materialsPage"
              :page-size="MATERIAL_PAGE_SIZE"
              :total="materialsTotal"
              layout="total, prev, pager, next"
              size="small"
              @current-change="changeMaterialsPage"
            />
          </div>
        </template>
      </el-card>

      <el-dialog v-model="materialNewGroupVisible" title="新建素材分组" width="420px">
        <el-form label-width="80px">
          <el-form-item label="分组名称">
            <el-input v-model="materialNewGroupName" placeholder="如：首页 Banner" data-test="new-group-name" />
          </el-form-item>
        </el-form>
        <template #footer>
          <el-button @click="materialNewGroupVisible = false">取消</el-button>
          <el-button type="primary" :loading="materialGroupSaving" data-test="submit-new-group" @click="createGroupAction">
            创建
          </el-button>
        </template>
      </el-dialog>
    </template>

    <template v-else>
      <el-card shadow="never" class="list-card">
        <div class="blockhead">
          <span class="blockhead__title">{{ currentResourceLabel }}</span>
          <span class="blockhead__hint">配置链接类型、排序与上下线状态；启用后在小程序展示</span>
        </div>
        <div class="card-toolbar">
          <el-button @click="loadSlots">刷新</el-button>
          <el-button type="primary" @click="openCreateSlot">新建{{ currentResourceLabel }}</el-button>
        </div>
        <div class="card-pad">
          <el-alert
            v-if="forbidden"
            type="error"
            :closable="false"
            show-icon
            title="无权限访问装修配置（需要 marketing.decorate 授权）"
          />
          <el-alert v-if="errorMessage" type="error" :closable="false" show-icon :title="errorMessage" />
        </div>

        <TableSkeleton v-if="slotsLoading && slots.length === 0" :rows="8" :columns="slotSkeletonColumns" />
        <div v-else-if="slots.length === 0" class="card-pad">
          <el-empty>
            <template #description>
              <p>还没有{{ currentResourceLabel }}</p>
              <p class="el-empty__desc">新建{{ currentResourceLabel }}后可配置链接与上下线状态</p>
            </template>
            <el-button type="primary" @click="openCreateSlot">新建{{ currentResourceLabel }}</el-button>
          </el-empty>
        </div>
        <template v-else>
          <el-table :data="slots" v-loading="slotsLoading" row-key="id">
            <el-table-column prop="id" label="ID" min-width="70" />
            <el-table-column prop="title" label="标题" min-width="160" />
            <el-table-column label="链接" min-width="180">
              <template #default="{ row }">{{ row.link_type }} / {{ row.link_ref || '—' }}</template>
            </el-table-column>
            <el-table-column prop="sort_no" label="排序" min-width="80" />
            <el-table-column label="状态" min-width="100">
              <template #default="{ row }">
                <el-tag size="small" disable-transitions>{{ slotStatusLabel(row.status) }}</el-tag>
              </template>
            </el-table-column>
            <el-table-column
              label="操作"
              :width="slotResource() === 'popup-ads' ? 240 : 180"
              fixed="right"
            >
              <template #default="{ row }">
                <el-button
                  v-if="slotResource() === 'popup-ads'"
                  link
                  type="primary"
                  size="small"
                  data-test="popup-ad-preview"
                  @click="openPopupPreview(row)"
                >
                  预览
                </el-button>
                <el-button link type="primary" size="small" @click="openEditSlot(row)">编辑</el-button>
                <el-button link type="primary" size="small" @click="toggleSlot(row)">
                  {{ row.status === 'enabled' ? '停用' : '上线' }}
                </el-button>
              </template>
            </el-table-column>
          </el-table>
          <div class="list-pager">
            <span class="pager-note">共 {{ slotsTotal }} 项{{ currentResourceLabel }}</span>
          </div>
        </template>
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
        <el-form-item label="图片组件">
          <el-button size="small" @click="openMaterialPicker('pageImage')">从素材库插入图片组件</el-button>
          <span class="hint">选择图片素材后自动追加到下方组件 JSON，无需手抄 file_id</span>
        </el-form-item>
        <el-form-item label="组件 JSON">
          <el-input v-model="pageForm.componentsJson" type="textarea" :rows="10" />
          <div class="hint">
            提示：config 中的 file_id / image_file_id / ref_ids 为保留键（公开文件引用，按素材库校验/过滤）；历史配置里的业务
            ref_ids 会被按公开文件校验或读侧过滤，请改用其他字段名。
          </div>
        </el-form-item>
      </el-form>

      <template v-if="pageEditing">
        <el-divider content-position="left">版本历史</el-divider>
        <el-table :data="pageVersions" size="small" row-key="version_id">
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
          <div class="image-field">
            <el-input
              v-model="slotForm.image_file_id"
              placeholder="可留空；从素材库选择或手填公开文件 id"
            />
            <el-button size="small" @click="openMaterialPicker('slot')">从素材库选择</el-button>
            <el-button v-if="slotForm.image_file_id" size="small" @click="clearSlotImage">
              清空
            </el-button>
          </div>
          <img v-if="slotPreviewUrl" :src="slotPreviewUrl" class="slot-preview" alt="图片预览" />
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

    <el-dialog v-model="popupPreviewVisible" title="弹窗广告活动预览" width="480px">
      <div class="popup-preview" data-test="popup-preview-dialog">
        <div class="popup-preview__card">
          <div class="popup-preview__media">
            <img
              v-if="popupPreviewUrl"
              :src="popupPreviewUrl"
              class="popup-preview__image"
              alt="弹窗广告图片"
            />
            <div v-else class="popup-preview__placeholder">
              {{ popupPreviewLoading ? '图片加载中…' : '未配置图片' }}
            </div>
          </div>
          <div class="popup-preview__body">
            <div class="popup-preview__title">{{ popupPreviewSlot?.title || '未命名活动' }}</div>
            <div class="popup-preview__meta">
              链接：{{ popupPreviewSlot?.link_type }} / {{ popupPreviewSlot?.link_ref || '—' }}
            </div>
            <div class="popup-preview__meta">
              状态：{{ popupPreviewSlot ? slotStatusLabel(popupPreviewSlot.status) : '—' }} · 排序：
              {{ popupPreviewSlot?.sort_no ?? '—' }}
            </div>
            <div v-if="popupPreviewSlot?.start_at || popupPreviewSlot?.end_at" class="popup-preview__meta">
              展示时间：{{ popupPreviewSlot?.start_at || '不限' }} ~ {{ popupPreviewSlot?.end_at || '不限' }}
            </div>
            <div v-if="popupPreviewError" class="popup-preview__error">{{ popupPreviewError }}</div>
          </div>
        </div>
      </div>
      <template #footer>
        <el-button @click="popupPreviewVisible = false">关闭</el-button>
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

    <el-dialog v-model="pickerVisible" title="选择图片素材" width="660px">
      <el-alert v-if="pickerError" type="error" :closable="false" :title="pickerError" />
      <TableSkeleton v-if="pickerLoading && pickerMaterials.length === 0" :rows="5" :columns="pickerSkeletonColumns" />
      <el-empty
        v-else-if="pickerMaterials.length === 0"
        description="素材库暂无图片素材，请先在「素材库」页签上传"
      />
      <div v-else class="picker-grid">
        <div v-for="item in pickerMaterials" :key="item.material_id" class="picker-item">
          <img
            v-if="item.preview_url"
            :src="item.preview_url"
            class="picker-thumb"
            alt="素材缩略图"
          />
          <div v-else class="picker-thumb placeholder">无预览</div>
          <div class="picker-name">{{ item.name }}</div>
          <div class="muted">#{{ item.file_id }} · {{ materialSizeText(item.size_bytes) }}</div>
          <el-button type="primary" size="small" @click="chooseMaterial(item)">选用</el-button>
        </div>
      </div>
      <template #footer>
        <el-button @click="pickerVisible = false">关闭</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.decoration-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

/* 素材上传：原生 file 控件视觉隐藏（保留可聚焦与 change），由相邻 el-button 触发 */
.material-file-input {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  padding: 0;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
  border: 0;
}

.material-file-name {
  max-width: 200px;
  overflow: hidden;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* B5 素材分组：chip 行（S9/0027） */
.material-group-bar {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}

.material-group-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 10px;
  background: var(--color-bg-selected);
  border: 1px solid var(--color-border-subtle);
  border-radius: 999px;
  font-size: var(--font-caption-size);
  color: var(--color-text-primary);
  cursor: pointer;
  user-select: none;
}

.material-group-chip--active {
  background: var(--color-bg-container);
  border-color: var(--color-border-default);
  font-weight: 600;
}

.assign-hint {
  margin-left: 6px;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

/* 无分页控件的卡底：只承载「共 N 条」口径，位置与带分页的卡底一致 */
.pager-note {
  margin-right: auto;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.image-field {
  display: flex;
  gap: 8px;
  align-items: center;
  width: 100%;
}

.slot-preview {
  display: block;
  max-width: 220px;
  max-height: 120px;
  margin-top: 8px;
  border-radius: var(--radius-button);
  border: 1px solid var(--color-border-default);
}

.popup-preview {
  display: flex;
  justify-content: center;
  padding: 8px 0;
  background: var(--color-bg-page);
  border-radius: var(--radius-card);
}

.popup-preview__card {
  width: 300px;
  overflow: hidden;
  background: var(--color-bg-container);
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-card);
}

.popup-preview__media {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 240px;
  background: var(--color-bg-inset);
}

.popup-preview__image {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.popup-preview__placeholder {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.popup-preview__body {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 14px 16px;
}

.popup-preview__title {
  color: var(--color-text-primary);
  font-size: var(--font-heading-size);
  font-weight: 600;
  line-height: var(--font-heading-line-height);
}

.popup-preview__meta {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  word-break: break-all;
}

.popup-preview__error {
  color: var(--color-text-danger, #c0324a);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.hint {
  margin-left: 8px;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.picker-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
}

.picker-item {
  display: flex;
  flex-direction: column;
  gap: 6px;
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-button);
  padding: 8px;
}

.picker-thumb {
  width: 100%;
  height: 96px;
  object-fit: cover;
  border-radius: var(--radius-button);
  background: var(--color-bg-inset);
}

.picker-thumb.placeholder {
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--color-text-disabled);
  font-size: var(--font-caption-size);
}

.picker-name {
  font-size: 13px;
  font-weight: 600;
}
</style>
