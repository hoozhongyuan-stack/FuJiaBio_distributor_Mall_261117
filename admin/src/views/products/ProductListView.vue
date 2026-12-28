<script setup lang="ts">
/**
 * 商品管理（B4/S2）：列表筛选分页、详情、编辑（规格/单位/等级价/主图/详情），
 * 批量上下架（逐条部分成功、上限 200、幂等键）。
 *
 * 读写统一 `catalog.edit`；价格实际变更另需 `price.edit`（后端 403 时给出提示）。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchLevels } from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  batchProductStatus,
  fetchAdminCategories,
  fetchAdminProduct,
  fetchAdminProducts,
  updateAdminProduct,
} from '@/api/products'
import type {
  AdminCategory,
  AdminProduct,
  BatchProductStatusResult,
  ProductStatus,
  ProductUpdatePayload,
} from '@/api/products'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import type { ChangeItem } from '@/utils/changes'
import { describeConflict, errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatCent } from '@/utils/money'
import {
  MAX_BATCH_STATUS_ITEMS,
  batchFailureText,
  batchResultText,
  batchSelectionError,
  batchStatusChanges,
  buildProductUpdatePayload,
  categoryOptions,
  draftPriceChanged,
  productChanges,
  productPriceSummary,
  productStatusLabel,
  productStatusTagType,
  productToDraft,
  skuUnitSummary,
} from './products'
import type { LevelOption, ProductDraft } from './products'

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 120, bar: 60 },
  { span: 200, bar: 80 },
  { span: 140, bar: 60 },
  { span: 90, bar: 50 },
  { span: 150, bar: 65 },
  { span: 120, bar: 55 },
  { span: 150, bar: 60 },
]

const filters = reactive({
  keyword: '',
  categoryId: '',
  status: '' as '' | ProductStatus,
  onlyOnSale: false,
})

const page = ref(1)
const pageSize = ref(PAGE_SIZE)
const total = ref(0)
const items = ref<AdminProduct[]>([])
const categories = ref<AdminCategory[]>([])
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)

const categorySelectOptions = computed(() => categoryOptions(categories.value))

function apiErrorText(caught: ApiError, options: { priceChanged?: boolean } = {}): string {
  if (caught.status === 403) {
    if (options.priceChanged && !hasPermission('price.edit')) {
      return '保存价格变更需要价格维护权限（price.edit），请联系管理员开通后重试'
    }
    if (!hasPermission('catalog.edit')) {
      return '当前账号没有商品维护权限（catalog.edit），请联系管理员开通后重试'
    }
    return '当前账号无权执行该操作，请联系管理员确认权限范围'
  }
  return errorSummary(caught)
}

const hasActiveFilters = computed(
  () =>
    Boolean(filters.keyword.trim()) ||
    Boolean(filters.categoryId) ||
    Boolean(filters.status) ||
    filters.onlyOnSale,
)

async function loadCategories(): Promise<void> {
  try {
    const res = await fetchAdminCategories()
    categories.value = res.items
  } catch (caught) {
    if (caught instanceof ApiError) {
      categories.value = []
      return
    }
    throw caught
  }
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  try {
    const res = await fetchAdminProducts({
      keyword: filters.keyword.trim() || undefined,
      category_id: filters.categoryId ? Number(filters.categoryId) : undefined,
      status: filters.status || undefined,
      only_on_sale: filters.onlyOnSale ? true : undefined,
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

function search(): void {
  page.value = 1
  void load()
}

function resetFilters(): void {
  filters.keyword = ''
  filters.categoryId = ''
  filters.status = ''
  filters.onlyOnSale = false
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

// ---------------------------------------------------------------- 详情

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<AdminProduct | null>(null)

async function openDetail(row: AdminProduct): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchAdminProduct(row.product_id)
  } catch (caught) {
    if (caught instanceof ApiError) {
      detailVisible.value = false
      ElMessage.error(apiErrorText(caught))
      return
    }
    throw caught
  } finally {
    detailLoading.value = false
  }
}

// ---------------------------------------------------------------- 编辑

const levels = ref<LevelOption[]>([])
const levelsLoaded = ref(false)

const editVisible = ref(false)
const editLoading = ref(false)
const editTarget = ref<AdminProduct | null>(null)
const editDraft = ref<ProductDraft | null>(null)
const editOriginalDraft = ref<ProductDraft | null>(null)
const editFieldErrors = reactive<Record<string, string>>({})

const editConfirmVisible = ref(false)
const editConfirmChanges = ref<ChangeItem[]>([])
const editConfirmError = ref('')
const editConfirmDetail = ref('')
const editSaving = ref(false)
const pendingEditPayload = ref<ProductUpdatePayload | null>(null)

function clearEditFieldErrors(): void {
  for (const key of Object.keys(editFieldErrors)) delete editFieldErrors[key]
}

async function ensureLevels(): Promise<void> {
  if (levelsLoaded.value) return
  try {
    const res = await fetchLevels(false)
    levels.value = res.items.map((item) => ({ level_id: item.level_id, name: item.name }))
  } catch {
    levels.value = []
  } finally {
    levelsLoaded.value = true
  }
}

async function openEdit(row: AdminProduct): Promise<void> {
  editVisible.value = true
  editLoading.value = true
  editTarget.value = null
  editDraft.value = null
  editOriginalDraft.value = null
  clearEditFieldErrors()
  editConfirmVisible.value = false
  editConfirmError.value = ''
  editConfirmDetail.value = ''
  try {
    await ensureLevels()
    const product = await fetchAdminProduct(row.product_id)
    const draft = productToDraft(product, levels.value)
    editTarget.value = product
    editOriginalDraft.value = structuredClone(draft)
    editDraft.value = draft
  } catch (caught) {
    if (caught instanceof ApiError) {
      editVisible.value = false
      ElMessage.error(apiErrorText(caught))
      return
    }
    throw caught
  } finally {
    editLoading.value = false
  }
}

function addSku(): void {
  if (!editDraft.value) return
  editDraft.value.skus.push({
    code: '',
    spec_text: '',
    base_unit: '',
    weightKg: '',
    units: [
      {
        unit_name: '',
        factor_to_base: '1',
        priceYuan: '',
        min_order_qty: '1',
        sellable: true,
        level_prices: [],
      },
    ],
  })
}

function removeSku(skuIndex: number): void {
  if (!editDraft.value) return
  editDraft.value.skus.splice(skuIndex, 1)
}

function addUnit(skuIndex: number): void {
  const sku = editDraft.value?.skus[skuIndex]
  if (!sku) return
  sku.units.push({
    unit_name: '',
    factor_to_base: '1',
    priceYuan: '',
    min_order_qty: '1',
    sellable: true,
    level_prices: levels.value.map((level) => ({
      level_id: level.level_id,
      level_name: level.name,
      amountYuan: '',
      coupon_allowed: true,
    })),
  })
}

function removeUnit(skuIndex: number, unitIndex: number): void {
  const sku = editDraft.value?.skus[skuIndex]
  if (!sku) return
  sku.units.splice(unitIndex, 1)
}

function submitEdit(): void {
  const draft = editDraft.value
  const original = editOriginalDraft.value
  const target = editTarget.value
  if (!draft || !original || !target) return
  clearEditFieldErrors()
  const validation = buildProductUpdatePayload(draft)
  if (!validation.payload) {
    Object.assign(editFieldErrors, validation.errors)
    ElMessage.warning('请检查商品表单填写')
    return
  }
  const changes = productChanges(target, original, draft, categories.value)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的变更')
    return
  }
  pendingEditPayload.value = validation.payload
  editConfirmChanges.value = changes
  editConfirmError.value = ''
  editConfirmDetail.value = ''
  editConfirmVisible.value = true
}

async function confirmEdit(): Promise<void> {
  const target = editTarget.value
  const payload = pendingEditPayload.value
  if (!target || !payload) return
  editSaving.value = true
  editConfirmError.value = ''
  editConfirmDetail.value = ''
  try {
    const saved = await updateAdminProduct(
      target.product_id,
      payload,
      newIdempotencyKey('product-update'),
    )
    ElMessage.success(`商品「${saved.name}」已保存`)
    editConfirmVisible.value = false
    editVisible.value = false
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422) {
        for (const item of caught.details) editFieldErrors[item.field] = humanizeReason(item.reason)
      }
      const priceChanged =
        editOriginalDraft.value && editDraft.value
          ? draftPriceChanged(editOriginalDraft.value, editDraft.value)
          : false
      editConfirmError.value = apiErrorText(caught, { priceChanged })
      editConfirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    editSaving.value = false
  }
}

// ---------------------------------------------------------------- 批量上下架

const selectedRows = ref<AdminProduct[]>([])
const batchConfirmVisible = ref(false)
const batchConfirmError = ref('')
const batchConfirmDetail = ref('')
const batchSaving = ref(false)
const pendingBatch = ref<{
  status: ProductStatus
  items: { product_id: number; status: string }[]
  changes: ChangeItem[]
  key: string
} | null>(null)

const batchResultVisible = ref(false)
const batchResult = ref<BatchProductStatusResult | null>(null)
const pendingProducts = ref<AdminProduct[]>([])

interface BatchResultRow {
  product_id: number
  label: string
  ok: boolean
  resultText: string
  detail: string
}

const batchResultRows = computed<BatchResultRow[]>(() => {
  const result = batchResult.value
  if (!result) return []
  const productMap = new Map(pendingProducts.value.map((item) => [item.product_id, item]))
  const labelOf = (productId: number): string => {
    const target = productMap.get(productId)
    return target ? `${target.code} ${target.name}` : `未知商品（${productId}）`
  }
  return [
    ...result.succeeded.map((item) => ({
      product_id: item.product_id,
      label: labelOf(item.product_id),
      ok: true,
      resultText: '成功',
      detail: `已设为「${productStatusLabel(item.status)}」`,
    })),
    ...result.failed.map((item) => ({
      product_id: item.product_id,
      label: labelOf(item.product_id),
      ok: false,
      resultText: '失败',
      detail: batchFailureText(item.code, item.reason),
    })),
  ]
})

function onSelectionChange(rows: AdminProduct[]): void {
  selectedRows.value = rows
}

function openBatch(status: ProductStatus): void {
  const selectionError = batchSelectionError(selectedRows.value.length)
  if (selectionError) {
    ElMessage.warning(selectionError)
    return
  }
  const rows = selectedRows.value.slice(0, MAX_BATCH_STATUS_ITEMS)
  pendingProducts.value = [...rows]
  pendingBatch.value = {
    status,
    items: rows.map((row) => ({ product_id: row.product_id, status })),
    changes: batchStatusChanges(rows, status),
    key: newIdempotencyKey('product-batch-status'),
  }
  batchConfirmError.value = ''
  batchConfirmDetail.value = ''
  batchConfirmVisible.value = true
}

async function confirmBatch(): Promise<void> {
  const pending = pendingBatch.value
  if (!pending) return
  batchSaving.value = true
  batchConfirmError.value = ''
  batchConfirmDetail.value = ''
  try {
    const result = await batchProductStatus(pending.items, pending.key)
    batchResult.value = result
    batchConfirmVisible.value = false
    batchResultVisible.value = true
    await load()
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 409) {
        const conflict = describeConflict(caught)
        batchConfirmError.value = conflict
          ? conflict.message
          : apiErrorText(caught)
        if (caught.code === 'STATE_CONFLICT') {
          ElMessage.warning('该批次仍在处理中，请稍后重试')
        }
        batchConfirmDetail.value = technicalDetail(caught)
        return
      }
      batchConfirmError.value = apiErrorText(caught)
      batchConfirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    batchSaving.value = false
  }
}

onMounted(() => {
  void loadCategories()
  void load()
})
</script>

<template>
  <div class="product-list-view">
    <PageHeader title="商品管理" description="商品列表、详情编辑与批量上下架（金额统一按分存储）">
      <template #actions>
        <el-button
          :disabled="selectedRows.length === 0"
          data-test="product-batch-on"
          @click="openBatch('on')"
        >
          批量上架（{{ selectedRows.length }}）
        </el-button>
        <el-button
          :disabled="selectedRows.length === 0"
          data-test="product-batch-off"
          @click="openBatch('off')"
        >
          批量下架（{{ selectedRows.length }}）
        </el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form inline @submit.prevent="search">
          <el-form-item label="关键字">
            <el-input
              v-model="filters.keyword"
              placeholder="商品名 / 商品编码"
              clearable
              style="width: 200px"
              data-test="product-keyword"
            />
          </el-form-item>
          <el-form-item label="分类">
            <el-select
              v-model="filters.categoryId"
              clearable
              placeholder="全部分类"
              style="width: 200px"
              data-test="product-category-filter"
            >
              <el-option
                v-for="option in categorySelectOptions"
                :key="option.id"
                :label="option.label"
                :value="String(option.id)"
              />
            </el-select>
          </el-form-item>
          <el-form-item label="状态">
            <el-select
              v-model="filters.status"
              clearable
              placeholder="全部状态"
              style="width: 120px"
              data-test="product-status-filter"
            >
              <el-option label="草稿" value="draft" />
              <el-option label="已上架" value="on" />
              <el-option label="已下架" value="off" />
            </el-select>
          </el-form-item>
          <el-form-item>
            <el-checkbox v-model="filters.onlyOnSale" data-test="product-only-on-sale">
              仅上架
            </el-checkbox>
          </el-form-item>
          <el-form-item>
            <el-button type="primary" data-test="product-search" @click="search">查询</el-button>
            <el-button data-test="product-reset" @click="resetFilters">重置</el-button>
          </el-form-item>
        </el-form>
      </div>

      <el-alert
        v-if="forbidden"
        type="error"
        :closable="false"
        show-icon
        title="当前账号无权访问商品管理"
      >
        请联系管理员确认是否已开通商品维护权限。
      </el-alert>
      <ErrorState
        v-else-if="error"
        title="商品列表加载失败"
        :error="error"
        @retry="load"
      />

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-empty v-else-if="!forbidden && !error && items.length === 0">
        <template #description>
          <p class="empty-title">{{ hasActiveFilters ? '没有符合条件的商品' : '还没有商品' }}</p>
          <p class="el-empty__desc">
            {{ hasActiveFilters ? '可以调整关键字或清空筛选条件后重试' : '可先维护商品分类，再补充商品资料' }}
          </p>
        </template>
        <el-button
          v-if="hasActiveFilters"
          type="primary"
          data-test="product-empty-reset"
          @click="resetFilters"
        >
          清空筛选
        </el-button>
        <el-button v-else type="primary" data-test="product-empty-refresh" @click="load">
          刷新列表
        </el-button>
      </el-empty>

      <el-table
        v-else-if="!forbidden && !error"
        :data="items"
        v-loading="loading"
        row-key="product_id"
        data-test="product-table"
        @selection-change="onSelectionChange"
      >
        <el-table-column type="selection" width="44" />
        <el-table-column prop="code" label="商品编码" width="120">
          <template #default="{ row }"><span class="mono">{{ row.code }}</span></template>
        </el-table-column>
        <el-table-column prop="name" label="商品名称" min-width="180" />
        <el-table-column prop="category_name" label="分类" width="140" />
        <el-table-column label="状态" width="100">
          <template #default="{ row }">
            <el-tag :type="productStatusTagType(row.status)" size="small" disable-transitions>
              {{ productStatusLabel(row.status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="价格区间" width="170" align="right">
          <template #default="{ row }">
            <span class="num">{{ productPriceSummary(row) }}</span>
          </template>
        </el-table-column>
        <el-table-column label="规格 / 单位" width="130">
          <template #default="{ row }">{{ skuUnitSummary(row) }}</template>
        </el-table-column>
        <el-table-column label="操作" width="140" fixed="right">
          <template #default="{ row }">
            <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
            <el-button link type="primary" size="small" @click="openEdit(row)">编辑</el-button>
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
        批量上下架单次最多 {{ MAX_BATCH_STATUS_ITEMS }} 条，逐条独立事务、部分成功；失败明细在结果弹窗中列出。
      </p>
    </el-card>

    <!-- 详情 -->
    <el-dialog v-model="detailVisible" title="商品详情" width="820px">
      <div v-loading="detailLoading">
        <template v-if="detail">
          <el-descriptions :column="2" border size="small">
            <el-descriptions-item label="商品名称">{{ detail.name }}</el-descriptions-item>
            <el-descriptions-item label="商品编码">
              <span class="mono">{{ detail.code }}</span>
            </el-descriptions-item>
            <el-descriptions-item label="分类">{{ detail.category_name }}</el-descriptions-item>
            <el-descriptions-item label="状态">
              <el-tag :type="productStatusTagType(detail.status)" size="small" disable-transitions>
                {{ productStatusLabel(detail.status) }}
              </el-tag>
            </el-descriptions-item>
            <el-descriptions-item label="主图键" :span="2">
              <span v-if="detail.image_keys.length === 0">—</span>
              <el-tag
                v-for="key in detail.image_keys"
                :key="key"
                size="small"
                disable-transitions
                class="key-tag"
              >
                {{ key }}
              </el-tag>
            </el-descriptions-item>
          </el-descriptions>

          <h4 class="section-title">规格 / 单位 / 等级价</h4>
          <div v-for="sku in detail.skus" :key="sku.sku_id" class="sku-block">
            <div class="sku-head">
              <span class="mono">{{ sku.code || '—' }}</span>
              <span>{{ sku.spec_text || '（无规格）' }}</span>
              <span class="muted">基础单位：{{ sku.base_unit }}</span>
              <span class="muted">
                估重：{{ sku.weight_kg_milli === null ? '—' : `${sku.weight_kg_milli / 1000} kg` }}
              </span>
            </div>
            <el-table :data="sku.units" size="small" border>
              <el-table-column prop="unit_name" label="销售单位" width="110" />
              <el-table-column prop="factor_to_base" label="换算倍数" width="90" align="right" />
              <el-table-column label="基础价" width="120" align="right">
                <template #default="{ row }">
                  <span class="num">{{ formatCent(row.base_price_cent) }} 元</span>
                </template>
              </el-table-column>
              <el-table-column prop="min_order_qty" label="起订量" width="80" align="right" />
              <el-table-column label="可售" width="70">
                <template #default="{ row }">{{ row.sellable ? '是' : '否' }}</template>
              </el-table-column>
              <el-table-column label="等级价" min-width="180">
                <template #default="{ row }">
                  <span v-if="row.level_prices.length === 0">—</span>
                  <span v-for="price in row.level_prices" :key="price.level_id" class="level-price">
                    #{{ price.level_id }}：
                    <span class="num">
                      {{ price.amount_cent === null ? '按等级折扣' : `${formatCent(price.amount_cent)} 元` }}
                    </span>
                    <template v-if="!price.coupon_allowed">（不可用券）</template>
                  </span>
                </template>
              </el-table-column>
            </el-table>
          </div>

          <h4 class="section-title">商品详情 HTML</h4>
          <pre class="detail-html">{{ detail.detail_html || '—' }}</pre>
        </template>
      </div>
      <template #footer>
        <el-button @click="detailVisible = false">关闭</el-button>
      </template>
    </el-dialog>

    <!-- 编辑 -->
    <el-dialog v-model="editVisible" title="编辑商品" width="920px" :close-on-click-modal="false">
      <div v-loading="editLoading">
        <template v-if="editDraft && editTarget">
          <el-alert
            v-if="Object.keys(editFieldErrors).length > 0"
            type="warning"
            :closable="false"
            show-icon
            class="edit-alert"
            :title="Object.values(editFieldErrors).slice(0, 3).join('；')"
          />
          <el-form label-width="100px" class="edit-form">
            <div class="form-grid">
              <el-form-item label="商品名称" required :error="editFieldErrors.name">
                <el-input v-model="editDraft.name" maxlength="100" data-test="edit-product-name" />
              </el-form-item>
              <el-form-item label="商品编号" :error="editFieldErrors.code">
                <el-input
                  v-model="editDraft.code"
                  maxlength="40"
                  placeholder="留空保持不变；自动编号仅允许改一次"
                  data-test="edit-product-code"
                />
              </el-form-item>
              <el-form-item label="商品分类" required :error="editFieldErrors.category_id">
                <el-select v-model="editDraft.category_id" placeholder="请选择分类" data-test="edit-product-category">
                  <el-option
                    v-for="option in categorySelectOptions"
                    :key="option.id"
                    :label="option.label"
                    :value="option.id"
                  />
                </el-select>
              </el-form-item>
              <el-form-item label="状态">
                <el-select v-model="editDraft.status" data-test="edit-product-status">
                  <el-option label="草稿" value="draft" />
                  <el-option label="已上架" value="on" />
                  <el-option label="已下架" value="off" />
                </el-select>
              </el-form-item>
            </div>

            <el-form-item label="主图键">
              <el-input
                v-model="editDraft.image_keys_text"
                type="textarea"
                :rows="2"
                placeholder="每行一个公开文件键（顺序即轮播顺序）"
                data-test="edit-product-images"
              />
            </el-form-item>

            <el-form-item label="商品详情">
              <el-input
                v-model="editDraft.detail_html"
                type="textarea"
                :rows="4"
                placeholder="富文本 HTML（保存时服务端白名单清洗，最多 50000 字）"
                data-test="edit-product-detail"
              />
            </el-form-item>
          </el-form>

          <div class="sku-editor-head">
            <h4 class="section-title">规格 / 单位 / 等级价</h4>
            <el-button size="small" data-test="edit-add-sku" @click="addSku">添加规格</el-button>
          </div>
          <div v-for="(sku, skuIndex) in editDraft.skus" :key="skuIndex" class="sku-block">
            <div class="sku-edit-row">
              <el-input v-model="sku.code" placeholder="规格编码" size="small" style="width: 120px" />
              <el-input v-model="sku.spec_text" placeholder="规格描述" size="small" style="width: 150px" />
              <el-input v-model="sku.base_unit" placeholder="基础单位（如 瓶）" size="small" style="width: 130px" />
              <el-input v-model="sku.weightKg" placeholder="估重 kg（可空）" size="small" style="width: 130px" />
              <el-button link type="danger" size="small" @click="removeSku(skuIndex)">删除规格</el-button>
              <el-button link type="primary" size="small" @click="addUnit(skuIndex)">添加单位</el-button>
            </div>
            <div v-for="(unit, unitIndex) in sku.units" :key="unitIndex" class="unit-block">
              <div class="sku-edit-row">
                <el-input v-model="unit.unit_name" placeholder="单位名称" size="small" style="width: 110px" />
                <el-input v-model="unit.factor_to_base" placeholder="换算倍数" size="small" style="width: 90px" />
                <el-input v-model="unit.priceYuan" placeholder="基础价（元）" size="small" style="width: 110px" />
                <el-input v-model="unit.min_order_qty" placeholder="起订量" size="small" style="width: 80px" />
                <el-checkbox v-model="unit.sellable" size="small">可售</el-checkbox>
                <el-button link type="danger" size="small" @click="removeUnit(skuIndex, unitIndex)">
                  删除单位
                </el-button>
              </div>
              <div v-if="unit.level_prices.length > 0" class="level-edit-grid">
                <div v-for="level in unit.level_prices" :key="level.level_id" class="level-edit-item">
                  <span class="muted">{{ level.level_name }}：</span>
                  <el-input
                    v-model="level.amountYuan"
                    size="small"
                    placeholder="留空=按折扣"
                    style="width: 110px"
                  />
                  <el-checkbox v-model="level.coupon_allowed" size="small">可用券</el-checkbox>
                </div>
              </div>
            </div>
          </div>
        </template>
      </div>
      <template #footer>
        <el-button @click="editVisible = false">取消</el-button>
        <el-button type="primary" :loading="editLoading" data-test="edit-product-submit" @click="submitEdit">
          保存商品
        </el-button>
      </template>
    </el-dialog>

    <ChangeConfirmDialog
      v-model="editConfirmVisible"
      title="确认保存商品变更"
      :changes="editConfirmChanges"
      :loading="editSaving"
      :error="editConfirmError"
      :error-detail="editConfirmDetail"
      confirm-text="确认保存"
      note="保存后立即生效；若价格发生实际变更，后端会额外校验 price.edit 授权。"
      @confirm="confirmEdit"
    />

    <ChangeConfirmDialog
      v-model="batchConfirmVisible"
      :title="`确认批量${pendingBatch?.status === 'on' ? '上架' : '下架'}`"
      :changes="pendingBatch?.changes ?? []"
      :loading="batchSaving"
      :error="batchConfirmError"
      :error-detail="batchConfirmDetail"
      confirm-text="确认批量提交"
      note="逐条独立事务、部分成功；单条失败不影响其余条目生效。"
      width="720px"
      @confirm="confirmBatch"
    />

    <el-dialog v-model="batchResultVisible" title="批量上下架结果" width="620px">
      <template v-if="batchResult">
        <el-alert
          :type="batchResult.failed.length > 0 ? 'warning' : 'success'"
          :closable="false"
          show-icon
          :title="batchResultText(batchResult)"
          data-test="batch-result-summary"
        />
        <div class="result-block">
          <h4 class="section-title">逐条结果</h4>
          <el-table :data="batchResultRows" size="small" border data-test="batch-result-table">
            <el-table-column label="商品（编码 + 名称）" min-width="240">
              <template #default="{ row }">
                <span class="mono">{{ row.label }}</span>
              </template>
            </el-table-column>
            <el-table-column label="结果" width="90">
              <template #default="{ row }">
                <el-tag :type="row.ok ? 'success' : 'danger'" size="small" disable-transitions>
                  {{ row.resultText }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column prop="detail" label="说明" min-width="200" />
          </el-table>
        </div>
      </template>
      <template #footer>
        <el-button type="primary" @click="batchResultVisible = false">知道了</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.product-list-view {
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

.key-tag {
  margin-right: var(--space-2);
}

.section-title {
  margin: var(--space-4) 0 var(--space-2);
  color: var(--color-text-primary);
  font-size: var(--font-subheading-size);
  font-weight: var(--font-subheading-weight);
  line-height: var(--font-subheading-line-height);
}

.sku-block {
  margin-bottom: var(--space-4);
  padding: var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-card);
  background: var(--color-bg-subtle);
}

.sku-head {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-3);
  margin-bottom: var(--space-2);
  font-size: var(--font-table-size);
  line-height: var(--font-table-line-height);
  color: var(--color-text-primary);
}

.muted {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.level-price {
  display: inline-block;
  margin-right: var(--space-3);
}

.detail-html {
  max-height: 240px;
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

.edit-alert {
  margin-bottom: var(--space-3);
}

.edit-form {
  margin-bottom: var(--space-2);
}

.form-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 0 var(--space-4);
}

.sku-editor-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.sku-edit-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
  margin-bottom: var(--space-2);
}

.unit-block {
  margin-left: var(--space-4);
  padding: var(--space-2);
  border-left: 2px solid var(--color-border-default);
}

.level-edit-grid {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2) var(--space-4);
  padding-left: var(--space-2);
}

.level-edit-item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}

.result-block {
  margin-top: var(--space-4);
}

.result-tags {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
}
</style>
