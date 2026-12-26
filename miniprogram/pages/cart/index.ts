/**
 * 购物车：勾选/全选 + 行列表 + 数量步进 + 删除选中/单行删除 + 优惠券入口与起送差额 + 去结算。
 *
 * 金额全部来自后端（`*_cent` / `line_amount_cent`），本页只做展示与整数分累加；
 * 起送差额取 `POST /quotes` 试算（券在结算页选择，购物车只作入口，见 B1 登记）；
 * 任一失效行存在时不允许结算。
 */

import {
  Cart,
  createQuote,
  downloadPublicImage,
  fetchCart,
  fetchProductDetail,
  fetchProducts,
  fetchWarehouses,
  ProductDetail,
  removeCartItem,
  updateCartItem,
} from '../../utils/api'
import {
  clampSkuQty,
  defaultSkuUnitId,
  findSkuUnit,
  skuMaxQty,
  skuPriceText,
  skuStockText,
  skuSubtotalCent,
  SKU_QTY_MAX,
  unitAvailable,
} from '../../utils/catalog'
import { fieldLabel } from '../../utils/customer'
import {
  cartQuoteLines,
  CartSelectionRow,
  summarizeCart,
  summarizeCartSelection,
} from '../../utils/cart'
import { mapWithConcurrency, resolvePublicFileImage } from '../../utils/catalog'
import { DatasetEvent } from '../../utils/events'
import { fenToYuan } from '../../utils/money'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError } from '../../utils/request'
import { hasToken } from '../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import { setCartBadge, syncTabBar } from '../../utils/tabbar'

interface RowDataset {
  id: number
  delta: number
}

/** 购物车封面换链并发上限（与分类/常购一致）。 */
const CART_COVER_CONCURRENCY = 6

interface CartData {
  loading: boolean
  loaded: boolean
  errorMessage: string
  requestId: string
  rows: CartSelectionRow[]
  goodsAmountText: string
  selectedAmountText: string
  selectedCount: number
  allSelected: boolean
  selectedIds: number[]
  selectionInitialized: boolean
  itemCount: number
  canCheckout: boolean
  blocked: boolean
  blockReason: string
  priceVisible: boolean
  updatingItemId: number
  deleting: boolean
  actingCustomerId: number
  couponHint: string
  minOrderGapText: string
  quoteSeq: number
  lastCart: Cart | null
  editSheetVisible: boolean
  editLoading: boolean
  editItemId: number
  editProductName: string
  editSpecOptions: Array<{ sku_id: number; spec_text: string; active: boolean }>
  editUnitOptions: Array<{ sku_unit_id: number; label: string; active: boolean; disabled: boolean }>
  editSelectedSkuId: number
  editSelectedUnitId: number
  editUnitName: string
  editMinQty: number
  editMaxQty: number
  editQty: number
  editUnitPriceText: string
  editSubtotalText: string
  editStockText: string
  editCanAdd: boolean
  editModifying: boolean
  editError: string
  editFieldError: string
  editDetail: ProductDetail | null
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

Page({
  data: {
    loading: true,
    loaded: false,
    errorMessage: '',
    requestId: '',
    rows: [] as CartSelectionRow[],
    goodsAmountText: '—',
    selectedAmountText: '—',
    selectedCount: 0,
    allSelected: false,
    selectedIds: [] as number[],
    selectionInitialized: false,
    itemCount: 0,
    canCheckout: false,
    blocked: false,
    blockReason: '',
    priceVisible: true,
    updatingItemId: 0,
    deleting: false,
    actingCustomerId: 0,
    couponHint: '去查看 ›',
    minOrderGapText: '',
    quoteSeq: 0,
    lastCart: null,
    editSheetVisible: false,
    editLoading: false,
    editItemId: 0,
    editProductName: '',
    editSpecOptions: [],
    editUnitOptions: [],
    editSelectedSkuId: 0,
    editSelectedUnitId: 0,
    editUnitName: '',
    editMinQty: 1,
    editMaxQty: SKU_QTY_MAX,
    editQty: 1,
    editUnitPriceText: '',
    editSubtotalText: '—',
    editStockText: '',
    editCanAdd: false,
    editModifying: false,
    editError: '',
    editFieldError: '',
    editDetail: null,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CartData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    syncTabBar(this, 2)
    void this.load()
  },

  async onPullDownRefresh() {
    await this.load()
    wx.stopPullDownRefresh()
  },

  async load() {
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        // 超时不标记 loaded，避免下拉重试时被当成有缓存内容而跳过骨架
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false, loaded: true })
      },
    )
    const showSkeleton = !this.data.loaded
    if (showSkeleton) gate.start()
    this.setData({ loading: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    try {
      const cart: Cart = await fetchCart()
      if (showSkeleton && gate.isTimedOut()) return
      await this.applyCart(cart)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({
        errorMessage: view.message,
        requestId: view.request_id,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    }
  },

  async applyCart(cart: Cart) {
    const summary = summarizeCart(cart)
    const settleableIds = summary.rows.filter((row) => row.settleable).map((row) => row.item_id)
    let selectedIds: number[]
    if (!this.data.selectionInitialized) {
      selectedIds = settleableIds
    } else {
      selectedIds = this.data.selectedIds.filter((id) => settleableIds.indexOf(id) >= 0)
    }
    const selection = summarizeCartSelection(cart, selectedIds)
    const rows = await this.hydrateCovers(selection.rows)
    setCartBadge(cart.items.reduce((sum, item) => sum + item.qty, 0))
    this.setData({
      lastCart: cart,
      rows,
      goodsAmountText: selection.goods_amount_text,
      selectedAmountText: selection.selected_amount_text,
      selectedCount: selection.selected_count,
      allSelected: selection.all_selected,
      selectedIds: selection.selected_ids,
      selectionInitialized: true,
      itemCount: summary.item_count,
      canCheckout: selection.can_checkout && !summary.blocked,
      blocked: summary.blocked,
      blockReason: summary.block_reason,
      priceVisible: summary.price_visible,
      actingCustomerId: cart.acting_customer_id === null ? 0 : cart.acting_customer_id,
    })
    void this.loadQuote(cart, selection.selected_ids)
  },

  /**
   * 购物车封面换链（B-13）：`cover_key` 经 `resolvePublicFileImage` → `GET /files/{id}`；
   * 无 token 时 `resolvePublicFileImage` 直接返回空串、不发起图片请求；失败同样降级为空串走占位图。
   */
  async hydrateCovers(rows: CartSelectionRow[]): Promise<CartSelectionRow[]> {
    const existing = new Map<number, { key: string | null; url: string }>(
      this.data.rows.map((row) => [row.item_id, { key: row.cover_key, url: row.cover_url }]),
    )
    const authenticated = hasToken()
    return mapWithConcurrency(rows, CART_COVER_CONCURRENCY, async (row) => {
      const cached = existing.get(row.item_id)
      if (cached !== undefined && cached.url !== '' && cached.key === row.cover_key) {
        return { ...row, cover_url: cached.url }
      }
      const coverUrl = await resolvePublicFileImage(row.cover_key, downloadPublicImage, authenticated)
      return { ...row, cover_url: coverUrl }
    })
  },

  /** 封面加载失败（过期/被清理）回退到无文字占位，不阻断行渲染。 */
  onCoverError(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    const rows = this.data.rows.map((row) => (row.item_id === id ? { ...row, cover_url: '' } : row))
    this.setData({ rows })
  },

  /** 购物车起送差额与券抵扣预览：复用 `POST /quotes`（不占库存/券）；失败静默降级。 */
  async loadQuote(cart: Cart, selectedIds: number[]) {
    const seq = this.data.quoteSeq + 1
    this.setData({ quoteSeq: seq })
    const lines = cartQuoteLines(cart, selectedIds)
    if (!cart.price_visible || lines.length === 0 || !hasToken()) {
      this.setData({ couponHint: '去查看 ›', minOrderGapText: '' })
      return
    }
    try {
      const warehouses = await fetchWarehouses()
      if (warehouses.length === 0) return
      const defaultWarehouse = warehouses.find((item) => item.is_default) ?? warehouses[0]
      const quote = await createQuote({ warehouse_id: defaultWarehouse.warehouse_id, items: lines })
      if (seq !== this.data.quoteSeq) return
      const hint =
        quote.discount_cent > 0 ? `已减 ¥${fenToYuan(quote.discount_cent)}` : '去查看 ›'
      const gap =
        quote.min_order_gap_cent > 0
          ? `还差 ¥${fenToYuan(quote.min_order_gap_cent)} 起送（未用券试算）`
          : '已达到起送要求'
      this.setData({ couponHint: hint, minOrderGapText: gap })
    } catch {
      if (seq !== this.data.quoteSeq) return
      this.setData({ couponHint: '去查看 ›', minOrderGapText: '' })
    }
  },

  onToggleSelect(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    const row = this.data.rows.find((item) => item.item_id === id)
    if (row === undefined || !row.selectable) return
    const next = this.data.selectedIds.indexOf(id) >= 0
      ? this.data.selectedIds.filter((item) => item !== id)
      : this.data.selectedIds.concat([id])
    this.applySelection(next)
  },

  onToggleAll() {
    const selectableIds = this.data.rows.filter((row) => row.selectable).map((row) => row.item_id)
    const next = this.data.allSelected ? [] : selectableIds
    this.applySelection(next)
  },

  applySelection(selectedIds: number[]) {
    const currentCart = this.data.lastCart
    if (currentCart === null) return
    const selection = summarizeCartSelection(currentCart, selectedIds)
    const summary = summarizeCart(currentCart)
    const coverByItem = new Map<number, string>(this.data.rows.map((row) => [row.item_id, row.cover_url]))
    const rows = selection.rows.map((row) => ({
      ...row,
      cover_url: row.cover_url !== '' ? row.cover_url : (coverByItem.get(row.item_id) ?? ''),
    }))
    this.setData({
      rows,
      selectedAmountText: selection.selected_amount_text,
      selectedCount: selection.selected_count,
      allSelected: selection.all_selected,
      selectedIds: selection.selected_ids,
      canCheckout: selection.can_checkout && !summary.blocked,
    })
    void this.loadQuote(currentCart, selection.selected_ids)
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    this.setData({ loaded: false })
    void this.load()
  },

  /** 数量步进：±1，最小 1；同一时间只允许改一行。 */
  async onStep(event: DatasetEvent<RowDataset>) {
    const { id, delta } = event.currentTarget.dataset
    if (this.data.updatingItemId !== 0) return
    const row = this.data.rows.find((item) => item.item_id === id)
    if (row === undefined) return
    const qty = row.qty + delta
    if (qty < 1) {
      wx.showToast({ title: '数量不能小于 1', icon: 'none' })
      return
    }
    await this.changeQty(id, qty)
  },

  async changeQty(itemId: number, qty: number) {
    this.setData({ updatingItemId: itemId })
    try {
      const cart = await updateCartItem(itemId, qty)
      await this.applyCart(cart)
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
    } finally {
      this.setData({ updatingItemId: 0 })
    }
  },

  onRemove(event: DatasetEvent<{ id: number }>) {
    const itemId = event.currentTarget.dataset.id
    wx.showModal({
      title: '删除商品',
      content: '确定从购物车移除该商品？',
      success: (res) => {
        if (res.confirm) void this.remove(itemId)
      },
    })
  },

  async remove(itemId: number) {
    try {
      await removeCartItem(itemId)
      await this.load()
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },

  /** 删除选中（MP-M04）：先确认，再逐行调 DELETE /cart/items/{id}。 */
  onDeleteSelected() {
    if (this.data.selectedIds.length === 0) {
      wx.showToast({ title: '请先勾选要删除的商品', icon: 'none' })
      return
    }
    if (this.data.deleting) return
    const ids = [...this.data.selectedIds]
    wx.showModal({
      title: '删除已选商品？',
      content: `确定删除选中的 ${ids.length} 个商品？`,
      confirmText: '确认删除',
      success: (res) => {
        if (res.confirm) void this.deleteSelected(ids)
      },
    })
  },

  async deleteSelected(ids: number[]) {
    this.setData({ deleting: true })
    try {
      await Promise.all(ids.map((id) => removeCartItem(id)))
      await this.load()
      wx.showToast({ title: '已删除', icon: 'success' })
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
      await this.load()
    } finally {
      this.setData({ deleting: false })
    }
  },

  goCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  /** 改规格/单位（W-03 / MP-M02 确认修改）：用现有 /products 搜索 + 详情定位商品，再 PATCH 换单位。 */
  async onOpenSpecEditor(event: DatasetEvent<{ id: number }>) {
    const itemId = Number(event.currentTarget.dataset.id)
    const row = this.data.rows.find((item) => item.item_id === itemId)
    if (row === undefined || !row.selectable || this.data.editLoading) return
    this.setData({
      editSheetVisible: true,
      editLoading: true,
      editItemId: itemId,
      editProductName: row.product_name,
      editDetail: null,
      editSpecOptions: [],
      editUnitOptions: [],
      editError: '',
      editFieldError: '',
      editModifying: false,
    })
    try {
      const response = await fetchProducts({ keyword: row.product_name, page: 1, page_size: 50 })
      const candidates = response.items.filter((item) => item.name === row.product_name)
      const details = await Promise.all(candidates.map((item) => fetchProductDetail(item.product_id)))
      const matched = details.find((detail) =>
        detail.skus.some((sku) => sku.units.some((unit) => unit.sku_unit_id === row.sku_unit_id)),
      )
      if (matched === undefined) {
        // 未命中当前 sku_unit_id 时不得回退 details[0]（可能拿错同名商品）
        this.setData({
          editLoading: false,
          editError: '未找到该商品的规格信息，请到商品详情重新选择',
        })
        return
      }
      const currentSku = matched.skus.find((sku) =>
        sku.units.some((unit) => unit.sku_unit_id === row.sku_unit_id),
      )
      const unitId = row.sku_unit_id > 0 ? row.sku_unit_id : defaultSkuUnitId(matched)
      if (unitId === null) {
        this.setData({ editLoading: false, editError: '该商品暂无可售规格' })
        return
      }
      const choice = findSkuUnit(matched, unitId)
      if (choice === null) {
        this.setData({ editLoading: false, editError: '该商品暂无可售规格' })
        return
      }
      this.setData(
        {
          editLoading: false,
          editDetail: matched,
          editSelectedSkuId: currentSku === undefined ? choice.sku.sku_id : currentSku.sku_id,
          editSelectedUnitId: choice.unit.sku_unit_id,
          editQty: clampSkuQty(row.qty, choice.unit.min_order_qty, choice.unit.stock_available),
        },
        () => {
          this.refreshEditSheet()
        },
      )
    } catch (error) {
      this.setData({ editLoading: false, editError: describeError(error).message })
    }
  },

  closeEditSheet() {
    if (this.data.editModifying) return
    this.setData({ editSheetVisible: false, editError: '', editFieldError: '' })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  onEditSpecTap(event: DatasetEvent<{ id: number }>) {
    const detail = this.data.editDetail
    if (detail === null || this.data.editModifying) return
    const skuId = Number(event.currentTarget.dataset.id)
    const sku = detail.skus.find((item) => item.sku_id === skuId)
    if (sku === undefined) return
    const unit = sku.units.find((item) => unitAvailable(item)) ?? sku.units[0]
    if (unit === undefined) return
    this.setData(
      {
        editSelectedSkuId: skuId,
        editSelectedUnitId: unit.sku_unit_id,
        editQty: clampSkuQty(unit.min_order_qty, unit.min_order_qty, unit.stock_available),
        editError: '',
        editFieldError: '',
      },
      () => {
        this.refreshEditSheet()
      },
    )
  },

  onEditUnitTap(event: DatasetEvent<{ id: number }>) {
    const detail = this.data.editDetail
    if (detail === null || this.data.editModifying) return
    const unitId = Number(event.currentTarget.dataset.id)
    const choice = findSkuUnit(detail, unitId)
    if (choice === null) return
    if (!unitAvailable(choice.unit)) {
      wx.showToast({ title: '该规格暂时缺货或不可售', icon: 'none' })
      return
    }
    this.setData(
      {
        editSelectedUnitId: unitId,
        editQty: clampSkuQty(choice.unit.min_order_qty, choice.unit.min_order_qty, choice.unit.stock_available),
        editError: '',
        editFieldError: '',
      },
      () => {
        this.refreshEditSheet()
      },
    )
  },

  onEditQtyMinus() {
    if (this.data.editModifying) return
    const choice = this.data.editDetail === null ? null : findSkuUnit(this.data.editDetail, this.data.editSelectedUnitId)
    const stock = choice === null ? null : choice.unit.stock_available
    this.setData({ editQty: clampSkuQty(this.data.editQty - 1, this.data.editMinQty, stock) }, () => {
      this.refreshEditSheet()
    })
  },

  onEditQtyPlus() {
    if (this.data.editModifying) return
    const choice = this.data.editDetail === null ? null : findSkuUnit(this.data.editDetail, this.data.editSelectedUnitId)
    const stock = choice === null ? null : choice.unit.stock_available
    const maxQty = choice === null ? SKU_QTY_MAX : skuMaxQty(choice.unit)
    if (this.data.editQty >= maxQty) {
      wx.showToast({ title: `最多可购 ${maxQty} 件`, icon: 'none' })
      return
    }
    this.setData({ editQty: clampSkuQty(this.data.editQty + 1, this.data.editMinQty, stock) }, () => {
      this.refreshEditSheet()
    })
  },

  refreshEditSheet() {
    const detail = this.data.editDetail
    if (detail === null) return
    const choice = findSkuUnit(detail, this.data.editSelectedUnitId)
    if (choice === null) return
    const { sku, unit } = choice
    const minOrderQty = unit.min_order_qty > 0 ? unit.min_order_qty : 1
    const maxQty = skuMaxQty(unit)
    const qty = clampSkuQty(this.data.editQty, minOrderQty, unit.stock_available)
    const subtotal = skuSubtotalCent(unit, qty)
    this.setData({
      editSpecOptions: detail.skus.map((item) => ({
        sku_id: item.sku_id,
        spec_text: item.spec_text,
        active: item.sku_id === sku.sku_id,
      })),
      editUnitOptions: sku.units.map((item) => ({
        sku_unit_id: item.sku_unit_id,
        label: item.factor_to_base > 1 ? `${item.unit_name}（${item.factor_to_base} ${sku.base_unit}）` : item.unit_name,
        active: item.sku_unit_id === unit.sku_unit_id,
        disabled: !unitAvailable(item),
      })),
      editSelectedSkuId: sku.sku_id,
      editSelectedUnitId: unit.sku_unit_id,
      editUnitName: unit.unit_name,
      editMinQty: minOrderQty,
      editMaxQty: maxQty,
      editQty: qty,
      editUnitPriceText: skuPriceText(unit),
      editSubtotalText: subtotal === null ? '—' : `¥${fenToYuan(subtotal)}`,
      editStockText: skuStockText(unit, sku.base_unit),
      editCanAdd: unitAvailable(unit) && maxQty >= minOrderQty && qty > 0,
    })
  },

  async onConfirmEdit() {
    if (this.data.editModifying || this.data.editItemId <= 0) return
    const detail = this.data.editDetail
    if (detail === null) return
    const choice = findSkuUnit(detail, this.data.editSelectedUnitId)
    if (choice === null) return
    if (!this.data.editCanAdd) {
      wx.showToast({ title: '该规格暂时缺货或不可售', icon: 'none' })
      return
    }
    this.setData({ editModifying: true, editError: '', editFieldError: '' })
    try {
      const cart = await updateCartItem(
        this.data.editItemId,
        clampSkuQty(this.data.editQty, this.data.editMinQty, choice.unit.stock_available),
        choice.unit.sku_unit_id,
      )
      this.setData({ editModifying: false, editSheetVisible: false })
      await this.applyCart(cart)
      wx.showToast({ title: '已修改', icon: 'success' })
    } catch (error) {
      let fieldError = ''
      if (isApiError(error) && error.details !== undefined) {
        fieldError = error.details.map((item) => `${fieldLabel(item.field)}：${item.reason}`).join('；')
      }
      this.setData({
        editModifying: false,
        editError: describeError(error).message,
        editFieldError: fieldError,
      })
    }
  },

  goCheckout() {
    if (!this.data.canCheckout) {
      if (this.data.blocked) {
        wx.showToast({ title: `请先处理：${this.data.blockReason}`, icon: 'none' })
        return
      }
      wx.showToast({ title: this.data.priceVisible ? '请先勾选要结算的商品' : '当前身份暂不展示价格', icon: 'none' })
      return
    }
    wx.navigateTo({ url: `/pages/checkout/index?item_ids=${this.data.selectedIds.join(',')}` })
  },

  goBrowse() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
