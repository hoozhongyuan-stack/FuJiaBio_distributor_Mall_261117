/**
 * 商品详情页（MP-P03 / W-03）：主图/名称/价格/规格说明 + 优惠券行 + 采购说明 + 底部操作条，
 * 以及「选择规格」弹层（MP-M02）：多规格切换、销售单位、可购库存、起订量、数量（99 上限）、
 * 小计（整数分计算）与加入购物车。
 *
 * 口径：
 * - 只调 `GET /products/{id}` 与 `POST /cart/items`；价格与库存可见性由后端脱敏决定；
 * - 设计稿「规格切换换商品」为演示逻辑（疑点 #11），这里按真实多规格模型切换同一商品的不同 SKU；
 * - 设计稿写死的起订/起送文案（如 400 元）不照搬，起订量取单位字段、起送额以结算页试算为准。
 */

import {
  addCartItem,
  downloadPublicImage,
  fetchProductDetail,
  ProductDetail,
  ProductSku,
  ProductUnit,
} from '../../../utils/api'
import { fieldLabel } from '../../../utils/customer'
import { fenTextOrDash } from '../../../utils/money'
import {
  clampSkuQty,
  defaultSkuUnitId,
  findSkuUnit,
  resolvePublicFileImage,
  skuMaxQty,
  skuPriceText,
  skuStockText,
  skuSubtotalCent,
  SKU_QTY_MAX,
  unitAvailable,
  unitFactorText,
} from '../../../utils/catalog'
import { InputEvent } from '../../../utils/events'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { hasToken } from '../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'
import { setCartBadge } from '../../../utils/tabbar'

interface SpecOptionView {
  sku_id: number
  spec_text: string
  active: boolean
}

interface UnitOptionView {
  sku_unit_id: number
  label: string
  active: boolean
  disabled: boolean
}

type ProductDetailData = {
  productId: number
  openSkuOnLoad: boolean
  detail: ProductDetail | null
  loading: boolean
  loaded: boolean
  timedOut: boolean
  skeletonState: string
  skeletonSlow: boolean
  reduceMotion: boolean
  errorMessage: string
  requestId: string
  notFound: boolean
  name: string
  cover_url: string
  categoryName: string
  priceText: string
  priceVisible: boolean
  specSummary: string
  detailHtml: string
  mainActionText: string
  mainActionMode: 'sku' | 'register' | 'login'
  sheetVisible: boolean
  specOptions: SpecOptionView[]
  unitOptions: UnitOptionView[]
  selectedSkuId: number
  selectedUnitId: number
  selectedSpecText: string
  selectedUnitName: string
  factorText: string
  minOrderQty: number
  maxQty: number
  qty: number
  unitPriceText: string
  subtotalText: string
  stockText: string
  canAddNow: boolean
  adding: boolean
  submitError: string
  fieldError: string
}

const initialData: ProductDetailData = {
  productId: 0,
  openSkuOnLoad: false,
  detail: null,
  loading: true,
  loaded: false,
  timedOut: false,
  skeletonState: 'loading',
  skeletonSlow: false,
  reduceMotion: false,
  errorMessage: '',
  requestId: '',
  notFound: false,
  name: '',
  cover_url: '',
  categoryName: '',
  priceText: '—',
  priceVisible: false,
  specSummary: '',
  detailHtml: '',
  mainActionText: '选择规格',
  mainActionMode: 'sku',
  sheetVisible: false,
  specOptions: [],
  unitOptions: [],
  selectedSkuId: 0,
  selectedUnitId: 0,
  selectedSpecText: '',
  selectedUnitName: '',
  factorText: '',
  minOrderQty: 1,
  maxQty: SKU_QTY_MAX,
  qty: 1,
  unitPriceText: '登录审核后查看',
  subtotalText: '—',
  stockText: '登录后查看',
  canAddNow: false,
  adding: false,
  submitError: '',
  fieldError: '',
}

function firstUnit(sku: ProductSku | undefined): ProductUnit | null {
  if (sku === undefined) return null
  return sku.units.find((unit) => unitAvailable(unit)) ?? sku.units[0] ?? null
}

Page({
  data: initialData as ProductDetailData,

  onLoad(query: Record<string, string | undefined>) {
    const productId = Number(query.productId === undefined ? '' : query.productId)
    const openSku = query.openSku === '1'
    this.setData({ productId, openSkuOnLoad: openSku })
    if (!Number.isFinite(productId) || productId <= 0) {
      this.setData({ loading: false, loaded: true, notFound: true })
      return
    }
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    const showSkeleton = this.data.detail === null
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false, loaded: true })
      },
    )
    if (showSkeleton) gate.start()
    this.setData({
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
      notFound: false,
    })
    try {
      const detail = await fetchProductDetail(this.data.productId)
      if (showSkeleton && gate.isTimedOut()) return
      // GET /files/{id} 需登录态：游客直接返回空串走占位，不发注定 401 的请求
      const coverPath = await resolvePublicFileImage(detail.images[0], downloadPublicImage, hasToken())
      if (showSkeleton && gate.isTimedOut()) return
      this.applyDetail(detail, coverPath)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
      if (this.data.openSkuOnLoad && detail.skus.length > 0) {
        this.setData({ openSkuOnLoad: false })
        this.openSkuSheet()
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 404) {
        this.setData({ loading: false, loaded: true, notFound: true })
        if (showSkeleton) gate.finish()
        return
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    }
  },

  applyDetail(detail: ProductDetail, coverPath: string) {
    let priceVisible = false
    let minPrice: number | null = null
    let maxPrice: number | null = null
    let firstSpec = ''
    for (const sku of detail.skus) {
      if (firstSpec === '') firstSpec = sku.spec_text
      for (const unit of sku.units) {
        if (unit.price_cent !== null && unit.price_cent !== undefined) {
          priceVisible = true
          if (minPrice === null || unit.price_cent < minPrice) minPrice = unit.price_cent
          if (maxPrice === null || unit.price_cent > maxPrice) maxPrice = unit.price_cent
        }
      }
    }
    let priceText = '登录审核后查看'
    if (priceVisible && minPrice !== null && maxPrice !== null) {
      priceText =
        minPrice === maxPrice
          ? `¥${fenTextOrDash(minPrice)}`
          : `¥${fenTextOrDash(minPrice)}~${fenTextOrDash(maxPrice)}`
    }
    const loggedIn = hasToken()
    const mainActionMode: 'sku' | 'register' | 'login' = priceVisible ? 'sku' : loggedIn ? 'register' : 'login'
    const mainActionText = mainActionMode === 'sku' ? '选择规格' : mainActionMode === 'register' ? '申请审核' : '去登录'
    const cover = coverPath
    this.setData({
      detail,
      name: detail.name,
      cover_url: cover,
      categoryName: detail.category_name,
      priceText,
      priceVisible,
      specSummary: firstSpec,
      detailHtml: detail.detail_html,
      mainActionMode,
      mainActionText,
    })
    if (this.data.sheetVisible) this.refreshSheet()
  },

  openSkuSheet() {
    const detail = this.data.detail
    if (detail === null) return
    if (detail.skus.length === 0 || detail.skus.every((sku) => sku.units.length === 0)) {
      wx.showToast({ title: '该商品暂无可售规格', icon: 'none' })
      return
    }
    if (!this.data.priceVisible) {
      this.onMainAction()
      return
    }
    const unitId = defaultSkuUnitId(detail)
    const choice = unitId === null ? null : findSkuUnit(detail, unitId)
    if (choice === null) return
    this.setData(
      {
        sheetVisible: true,
        selectedSkuId: choice.sku.sku_id,
        selectedUnitId: choice.unit.sku_unit_id,
        qty: clampSkuQty(choice.unit.min_order_qty, choice.unit.min_order_qty, choice.unit.stock_available),
        submitError: '',
        fieldError: '',
      },
      () => {
        this.refreshSheet()
      },
    )
  },

  closeSkuSheet() {
    if (this.data.adding) return
    this.setData({ sheetVisible: false, submitError: '', fieldError: '' })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  onSpecTap(event: { currentTarget: { dataset: { id?: number } } }) {
    const detail = this.data.detail
    if (detail === null || this.data.adding) return
    const skuId = Number(event.currentTarget.dataset.id)
    const sku = detail.skus.find((item) => item.sku_id === skuId)
    if (sku === undefined) return
    const unit = firstUnit(sku)
    if (unit === null) return
    this.setData(
      {
        selectedSkuId: skuId,
        selectedUnitId: unit.sku_unit_id,
        qty: clampSkuQty(unit.min_order_qty, unit.min_order_qty, unit.stock_available),
        submitError: '',
        fieldError: '',
      },
      () => {
        this.refreshSheet()
      },
    )
  },

  onUnitTap(event: { currentTarget: { dataset: { id?: number } } }) {
    const detail = this.data.detail
    if (detail === null || this.data.adding) return
    const unitId = Number(event.currentTarget.dataset.id)
    const choice = findSkuUnit(detail, unitId)
    if (choice === null) return
    if (!unitAvailable(choice.unit)) {
      wx.showToast({ title: '该规格暂时缺货或不可售', icon: 'none' })
      return
    }
    this.setData(
      {
        selectedUnitId: unitId,
        qty: clampSkuQty(choice.unit.min_order_qty, choice.unit.min_order_qty, choice.unit.stock_available),
        submitError: '',
        fieldError: '',
      },
      () => {
        this.refreshSheet()
      },
    )
  },

  refreshSheet() {
    const detail = this.data.detail
    if (detail === null) return
    const choice = findSkuUnit(detail, this.data.selectedUnitId)
    if (choice === null) return
    const { sku, unit } = choice
    const baseUnit = sku.base_unit
    const minOrderQty = unit.min_order_qty > 0 ? unit.min_order_qty : 1
    const maxQty = skuMaxQty(unit)
    const qty = clampSkuQty(this.data.qty, minOrderQty, unit.stock_available)
    const subtotal = skuSubtotalCent(unit, qty)
    const specOptions: SpecOptionView[] = detail.skus.map((item) => ({
      sku_id: item.sku_id,
      spec_text: item.spec_text,
      active: item.sku_id === sku.sku_id,
    }))
    const unitOptions: UnitOptionView[] = sku.units.map((item) => ({
      sku_unit_id: item.sku_unit_id,
      label: item.factor_to_base > 1 ? `${item.unit_name}（${item.factor_to_base} ${baseUnit}）` : item.unit_name,
      active: item.sku_unit_id === unit.sku_unit_id,
      disabled: !unitAvailable(item),
    }))
    this.setData({
      specOptions,
      unitOptions,
      selectedSkuId: sku.sku_id,
      selectedUnitId: unit.sku_unit_id,
      selectedSpecText: sku.spec_text,
      selectedUnitName: unit.unit_name,
      factorText: unitFactorText(unit, baseUnit),
      minOrderQty,
      maxQty,
      qty,
      unitPriceText: skuPriceText(unit),
      subtotalText: subtotal === null ? '—' : `¥${fenTextOrDash(subtotal)}`,
      stockText: skuStockText(unit, baseUnit),
      canAddNow:
        unitAvailable(unit) &&
        unit.price_cent !== null &&
        unit.price_cent !== undefined &&
        maxQty >= minOrderQty &&
        qty > 0,
    })
  },

  onQtyMinus() {
    if (this.data.adding) return
    const choice = this.data.detail === null ? null : findSkuUnit(this.data.detail, this.data.selectedUnitId)
    const stock = choice === null ? null : choice.unit.stock_available
    this.setData({ qty: clampSkuQty(this.data.qty - 1, this.data.minOrderQty, stock) }, () => {
      this.refreshSheet()
    })
  },

  onQtyPlus() {
    if (this.data.adding) return
    const choice = this.data.detail === null ? null : findSkuUnit(this.data.detail, this.data.selectedUnitId)
    const stock = choice === null ? null : choice.unit.stock_available
    const maxQty = choice === null ? SKU_QTY_MAX : skuMaxQty(choice.unit)
    if (this.data.qty >= maxQty) {
      wx.showToast({ title: `最多可购 ${maxQty} 件`, icon: 'none' })
      return
    }
    this.setData({ qty: clampSkuQty(this.data.qty + 1, this.data.minOrderQty, stock) }, () => {
      this.refreshSheet()
    })
  },

  onQtyInput(event: InputEvent) {
    if (this.data.adding) return
    const choice = this.data.detail === null ? null : findSkuUnit(this.data.detail, this.data.selectedUnitId)
    const stock = choice === null ? null : choice.unit.stock_available
    const parsed = Number(event.detail.value)
    this.setData({ qty: clampSkuQty(Number.isFinite(parsed) ? parsed : this.data.minOrderQty, this.data.minOrderQty, stock) }, () => {
      this.refreshSheet()
    })
  },

  async onAddToCart() {
    if (this.data.adding) return
    const detail = this.data.detail
    if (detail === null) return
    const choice = findSkuUnit(detail, this.data.selectedUnitId)
    if (choice === null) return
    if (!this.data.canAddNow) {
      wx.showToast({ title: '该规格暂不可加购', icon: 'none' })
      return
    }
    const qty = clampSkuQty(this.data.qty, this.data.minOrderQty, choice.unit.stock_available)
    this.setData({ adding: true, submitError: '', fieldError: '' })
    try {
      const cart = await addCartItem(choice.unit.sku_unit_id, qty)
      const count = cart.items.reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      this.setData({ adding: false, sheetVisible: false })
      wx.showToast({ title: '已加入购物车', icon: 'success' })
    } catch (error) {
      let fieldError = ''
      if (isApiError(error) && error.details !== undefined && error.details.length > 0) {
        fieldError = error.details.map((item) => `${fieldLabel(item.field)}：${item.reason}`).join('；')
      }
      const view = describeError(error)
      this.setData({ adding: false, submitError: view.message, fieldError })
    }
  },

  onMainAction() {
    if (this.data.mainActionMode === 'login') {
      wx.switchTab({ url: '/pages/index/index' })
      return
    }
    if (this.data.mainActionMode === 'register') {
      wx.navigateTo({ url: '/pages/register/index' })
      return
    }
    this.openSkuSheet()
  },

  goCart() {
    wx.switchTab({ url: '/pages/cart/index' })
  },

  goCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  goIndex() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  retry() {
    void this.load()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
