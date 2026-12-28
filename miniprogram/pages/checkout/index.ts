/**
 * 结算页：购物车 → 默认仓 → 地址 → 券 → 试算 → 提交订单。
 *
 * 关键口径：
 * - 报价只算不占；券、地址、仓库、时段任一变化都重新报价（`POST /quotes`）；
 * - 提交订单带 `quote_version`，后端重算发现变化返回 409 `QUOTE_CHANGED`，本页自动重新试算；
 * - `Idempotency-Key` 在每次报价成功后生成一次，重复点击复用同一把键，报价变了才换键；
 * - 代客身份下地址接口按契约 403，本页降级为「由客户自填」且不传 `address_id`。
 */

import {
  Address,
  Cart,
  CouponInstanceItem,
  createQuote,
  ExpectedSlot,
  fetchAddresses,
  fetchCart,
  fetchCoupons,
  fetchWarehouses,
  PaymentMethod,
  Quote,
  submitOrder,
  Warehouse,
} from '../../utils/api'
import { CartRowView, cartQuoteLines, summarizeCart } from '../../utils/cart'
import { fieldLabel } from '../../utils/customer'
import { DatasetEvent, InputEvent } from '../../utils/events'
import { fenTextOrDash, fenToYuan } from '../../utils/money'
import { formatDateTime, paymentMethodText, thresholdText } from '../../utils/format'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError, newIdempotencyKey } from '../../utils/request'
import {
  clearActingScope,
  getActingCustomerProfile,
  readScopedCache,
  writeScopedCache,
} from '../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'

interface FieldErrorView {
  label: string
  reason: string
}

function toFieldErrorViews(details: Array<{ field: string; reason: string }>): FieldErrorView[] {
  return details.map((detail) => ({ label: fieldLabel(detail.field), reason: detail.reason }))
}

interface CouponOptionView {
  coupon_instance_id: number
  coupon_id: number
  name: string
  face_text: string
  threshold_text: string
  expires_text: string
  unavailable_reason: string
  selected: boolean
  disabled: boolean
}

interface QuoteCouponView {
  name: string
  discount_text: string
  sort_no: number
}

interface AddressOptionView {
  address_id: number
  receiver: string
  phone: string
  detail: string
  is_default: boolean
}

interface PaymentOptionView {
  value: string
  label: string
  selected: boolean
}

type CheckoutData = {
  cart: Cart | null
  quote: Quote | null
  /** 报价序号：只认最后一次请求的结果，避免慢响应覆盖新报价。 */
  quoteSeq: number
  /** 提交订单的幂等键：同一份报价重复点击复用，报价变化才更换。 */
  orderKey: string
  warehouseIds: number[]
  loading: boolean
  loadError: string
  loadErrorKind: string
  loadErrorTitle: string
  requestId: string
  items: CartRowView[]
  actingCompany: string
  warehouseNames: string[]
  warehouseIndex: number
  addressMode: string
  addressHint: string
  addressDetailText: string
  addressLabels: string[]
  addressIndex: number
  addresses: AddressOptionView[]
  coupons: CouponOptionView[]
  selectedCouponCount: number
  quoteCoupons: QuoteCouponView[]
  goodsAmountText: string
  discountAmountText: string
  payableText: string
  minOrderGapCent: number
  minOrderGapText: string
  quoteExpiresText: string
  paymentOptions: PaymentOptionView[]
  paymentMethodIndex: number
  slotLabels: string[]
  slotIndex: number
  remark: string
  /** 从购物车勾选带入的行 item_id（空数组表示全部可结算行，兼容代客购物车入口）。 */
  selectedItemIds: number[]
  needsAddressRefresh: boolean
  submitting: boolean
  quoting: boolean
  fieldErrors: FieldErrorView[]
  errorMessage: string
  quoteErrorKind: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

const SLOT_VALUES: Array<ExpectedSlot | null> = [null, 'am', 'pm']

/** 默认仓优先（契约保证默认仓排最前，这里再兜一层）。 */
function pickDefaultWarehouse(warehouses: Warehouse[]): Warehouse {
  const defaultOne = warehouses.find((item) => item.is_default)
  return defaultOne === undefined ? (warehouses[0] as Warehouse) : defaultOne
}

const initialData: CheckoutData = {
  cart: null,
  quote: null,
  quoteSeq: 0,
  orderKey: '',
  warehouseIds: [],
  loading: true,
  loadError: '',
  loadErrorKind: '',
  loadErrorTitle: '',
  requestId: '',
  items: [],
  actingCompany: '',
  warehouseNames: [],
  warehouseIndex: 0,
  addressMode: 'customer',
  addressHint: '',
  addressDetailText: '',
  addressLabels: [],
  addressIndex: 0,
  addresses: [],
  coupons: [],
  selectedCouponCount: 0,
  quoteCoupons: [],
  goodsAmountText: '—',
  discountAmountText: '—',
  payableText: '—',
  minOrderGapCent: 0,
  minOrderGapText: '',
  quoteExpiresText: '—',
  paymentOptions: [],
  paymentMethodIndex: 0,
  slotLabels: ['不限', '上午', '下午'],
  slotIndex: 0,
  remark: '',
  selectedItemIds: [],
  needsAddressRefresh: false,
  submitting: false,
  quoting: false,
  fieldErrors: [],
  errorMessage: '',
  quoteErrorKind: '',
  reduceMotion: false,
  skeletonState: 'loading',
  skeletonSlow: false,
  timedOut: false,
}

Page({
  data: initialData,

  onLoad(query?: Record<string, string | undefined>) {
    const rawIds = query === undefined || query.item_ids === undefined ? '' : query.item_ids
    const selectedItemIds = rawIds
      .split(',')
      .map((part) => Number(part))
      .filter((id) => Number.isFinite(id) && id > 0)
    this.setData({ selectedItemIds })
    void this.init()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    if (this.data.needsAddressRefresh) {
      this.setData({ needsAddressRefresh: false })
      if (this.data.cart !== null) {
        void this.refreshAddressesAndQuote()
      }
    }
  },

  async refreshAddressesAndQuote() {
    await this.loadAddresses()
    await this.requestQuote()
  },

  goAddressList() {
    this.setData({ needsAddressRefresh: true })
    wx.navigateTo({ url: '/pages/address/list/index' })
  },

  async init() {
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, quoting: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false })
      },
    )
    this.setData({
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      loadError: '',
      loadErrorKind: '',
      loadErrorTitle: '',
      requestId: '',
      fieldErrors: [],
      errorMessage: '',
      quoteErrorKind: '',
      quote: null,
      orderKey: '',
    })
    const profile = getActingCustomerProfile()
    this.setData({ actingCompany: profile === null ? '' : profile.company_name })
    gate.start()

    try {
      const cart = await fetchCart()
      if (gate.isTimedOut()) return
      const summary = summarizeCart(cart)
      if (!summary.can_checkout) {
        const kind = summary.blocked ? 'blocked' : summary.price_visible ? 'empty-cart' : 'price-hidden'
        const title = summary.blocked
          ? '购物车有不可结算商品'
          : summary.price_visible
            ? '购物车没有可结算商品'
            : '当前身份暂不展示采购价'
        const reason = summary.blocked
          ? `购物车有不可结算商品：${summary.block_reason}`
          : summary.price_visible
            ? '购物车没有可结算商品'
            : '当前身份暂不展示价格，无法结算'
        this.setData({ loadError: reason, loadErrorKind: kind, loadErrorTitle: title })
        gate.finish()
        return
      }
      const selectedRows =
        this.data.selectedItemIds.length === 0
          ? summary.rows
          : summary.rows.filter((row) => this.data.selectedItemIds.indexOf(row.item_id) >= 0)
      if (selectedRows.length === 0) {
        this.setData({
          loadError: '购物车没有勾选可结算商品',
          loadErrorKind: 'empty-cart',
          loadErrorTitle: '购物车没有可结算商品',
        })
        gate.finish()
        return
      }
      this.setData({ cart, items: selectedRows })

      const warehouses = await fetchWarehouses()
      if (gate.isTimedOut()) return
      if (warehouses.length === 0) {
        this.setData({
          loadError: '没有可用仓库，请联系业务员',
          loadErrorKind: 'no-warehouse',
          loadErrorTitle: '没有可用仓库',
        })
        gate.finish()
        return
      }
      const defaultWarehouse = pickDefaultWarehouse(warehouses)
      this.setData({
        warehouseIds: warehouses.map((item) => item.warehouse_id),
        warehouseNames: warehouses.map((item) => item.name),
        warehouseIndex: Math.max(
          0,
          warehouses.findIndex((item) => item.warehouse_id === defaultWarehouse.warehouse_id),
        ),
      })

      await this.loadAddresses()
      if (gate.isTimedOut()) return
      await this.loadCoupons()
      if (gate.isTimedOut()) return
      await this.requestQuote()
      if (gate.isTimedOut()) return
      gate.finish()
    } catch (error) {
      if (gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({
        loadError: view.message,
        loadErrorKind: 'network',
        loadErrorTitle: '内容没加载出来',
        requestId: view.request_id,
      })
      gate.finish()
    }
  },

  /** 地址：客户身份读自己的地址；代客身份按契约 403，降级为「由客户自填」。 */
  async loadAddresses() {
    const cached = readScopedCache<Address[]>('addresses')
    if (cached !== null && cached.length > 0) {
      this.applyAddresses(cached)
    }
    try {
      const addresses = await fetchAddresses()
      writeScopedCache('addresses', addresses)
      this.applyAddresses(addresses)
    } catch (error) {
      if (isApiError(error) && (error.status === 403 || error.status === 401)) {
        this.setData({
          addressMode: 'assist',
          addressHint: '代客下单不使用本人地址，收货信息由客户自填',
          addressDetailText: '',
          addresses: [],
          addressLabels: [],
          addressIndex: 0,
        })
        return
      }
      this.setData({
        addressMode: 'none',
        addressHint: `地址加载失败：${describeError(error).message}（本次不带地址）`,
        addressDetailText: '',
        addresses: [],
        addressLabels: [],
        addressIndex: 0,
      })
    }
  },

  applyAddresses(addresses: Address[]) {
    if (addresses.length === 0) {
      this.setData({
        addressMode: 'none',
        addressHint: '还没有收货地址，本次不带地址下单',
        addressDetailText: '',
        addresses: [],
        addressLabels: [],
        addressIndex: 0,
      })
      return
    }
    const defaultIndex = Math.max(
      0,
      addresses.findIndex((item) => item.is_default),
    )
    const views = addresses.map((item) => ({
      address_id: item.address_id,
      receiver: item.receiver,
      phone: item.phone,
      detail: `${item.province}${item.city}${item.district}${item.detail}`,
      is_default: item.is_default,
    }))
    const selected = views[defaultIndex]
    this.setData({
      addressMode: 'customer',
      addressHint: '',
      addressDetailText: selected === undefined ? '' : selected.detail,
      addresses: views,
      addressLabels: addresses.map((item) => `${item.receiver} ${item.phone} ${item.district}`),
      addressIndex: defaultIndex,
    })
  },

  /** 可用券：接口失败时清空列表并提示，不影响商品与下单。 */
  async loadCoupons() {
    try {
      const response = await fetchCoupons('available')
      this.applyCoupons(response.items)
    } catch (error) {
      this.setData({ coupons: [], selectedCouponCount: 0 })
      if (!(isApiError(error) && (error.status === 403 || error.status === 401))) {
        wx.showToast({ title: `券列表加载失败：${describeError(error).message}`, icon: 'none' })
      }
    }
  },

  applyCoupons(items: CouponInstanceItem[]) {
    const selected = this.selectedCouponIds()
    this.setData({
      coupons: items.map((item) => {
        const reason = item.unavailable_reason === null ? '' : item.unavailable_reason
        return {
          coupon_instance_id: item.coupon_instance_id,
          coupon_id: item.coupon_id,
          name: item.name,
          face_text: fenToYuan(item.face_cent),
          threshold_text: thresholdText(item.threshold_cent),
          expires_text: formatDateTime(item.expires_at),
          unavailable_reason: reason,
          selected: selected.indexOf(item.coupon_instance_id) >= 0,
          disabled: reason !== '',
        }
      }),
      selectedCouponCount: selected.length,
    })
    this.refreshCouponDisabled()
  },

  /** 同一活动券（同 `coupon_id`）每单限一张：已选一张后，同活动的其它券置灰。 */
  refreshCouponDisabled() {
    const selected = this.selectedCouponIds()
    const coupons = this.data.coupons.map((option) => {
      const isSelected = selected.indexOf(option.coupon_instance_id) >= 0
      const sameActivitySelected = this.data.coupons.some(
        (other) =>
          other.selected &&
          other.coupon_id === option.coupon_id &&
          other.coupon_instance_id !== option.coupon_instance_id,
      )
      return {
        ...option,
        selected: isSelected,
        disabled: option.unavailable_reason !== '' || (sameActivitySelected && !isSelected),
      }
    })
    this.setData({ coupons, selectedCouponCount: selected.length })
  },

  selectedCouponIds(): number[] {
    return this.data.coupons.filter((item) => item.selected).map((item) => item.coupon_instance_id)
  },

  currentAddressId(): number | null {
    if (this.data.addressMode !== 'customer') return null
    const address = this.data.addresses[this.data.addressIndex]
    return address === undefined ? null : address.address_id
  },

  currentSlot(): ExpectedSlot | null {
    const slot = SLOT_VALUES[this.data.slotIndex]
    return slot === undefined ? null : slot
  },

  currentPaymentMethod(): string {
    const option = this.data.paymentOptions[this.data.paymentMethodIndex]
    return option === undefined ? '' : option.value
  },

  warehouseId(): number {
    const id = this.data.warehouseIds[this.data.warehouseIndex]
    return id === undefined ? 0 : id
  },

  async requestQuote() {
    const cart = this.data.cart
    if (cart === null) return
    const selected =
      this.data.selectedItemIds.length === 0 ? undefined : this.data.selectedItemIds
    const lines = cartQuoteLines(cart, selected)
    if (lines.length === 0) return

    const seq = this.data.quoteSeq + 1
    const retrySkeleton = this.data.quote === null && !this.data.loading
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, quoting: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false })
      },
    )
    if (retrySkeleton) {
      this.setData({ timedOut: false, skeletonSlow: false })
      gate.start()
    }
    this.setData({
      quoteSeq: seq,
      quoting: true,
      errorMessage: '',
      requestId: '',
      fieldErrors: [],
      quoteErrorKind: '',
    })
    try {
      const quote = await createQuote({
        warehouse_id: this.warehouseId(),
        address_id: this.currentAddressId(),
        items: lines,
        coupon_instance_ids: this.selectedCouponIds(),
        expected_slot: this.currentSlot(),
      })
      if (seq !== this.data.quoteSeq) return
      if (retrySkeleton && gate.isTimedOut()) return
      // 参数变了就换一把新的幂等键：旧键对应的是旧报价。
      this.setData({ quote, orderKey: newIdempotencyKey('order') })
      this.applyQuote(quote)
    } catch (error) {
      if (seq !== this.data.quoteSeq) return
      if (retrySkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.details !== undefined) {
        this.setData({ fieldErrors: toFieldErrorViews(error.details) })
      }
      const view = describeError(error)
      const networkError =
        !isApiError(error) || error.status === 0 || error.status === 408 || error.status === 429 || error.status >= 500
      this.setData({
        errorMessage: view.message,
        requestId: view.request_id,
        quoteErrorKind: networkError ? 'network' : 'business',
      })
    } finally {
      if (seq === this.data.quoteSeq) this.setData({ quoting: false })
      if (retrySkeleton) gate.finish()
    }
  },

  applyQuote(quote: Quote) {
    const paymentOptions = quote.payment_methods.map((method) => ({
      value: method,
      label: paymentMethodText(method),
    }))
    const current = this.currentPaymentMethod()
    const preferred = paymentOptions.findIndex((option) => option.value === current)
    const fallback = paymentOptions.findIndex((option) => option.value === 'online')
    const methodIndex = preferred >= 0 ? preferred : fallback >= 0 ? fallback : 0

    this.setData({
      paymentOptions: paymentOptions.map((option, index) => ({ ...option, selected: index === methodIndex })),
      paymentMethodIndex: methodIndex,
      goodsAmountText: fenTextOrDash(quote.goods_amount_cent),
      discountAmountText: fenTextOrDash(quote.discount_cent),
      payableText: fenTextOrDash(quote.payable_cent),
      minOrderGapCent: quote.min_order_gap_cent,
      minOrderGapText: quote.min_order_gap_cent > 0 ? `还差 ¥${fenToYuan(quote.min_order_gap_cent)} 起送` : '',
      quoteExpiresText: formatDateTime(quote.expires_at),
      // 只展示真正产生抵扣的券；不可用的券由券列表的 `unavailable_reason` 说明。
      quoteCoupons: quote.coupons
        .filter((coupon) => coupon.discount_cent > 0)
        .map((coupon) => ({
          name: coupon.name,
          discount_text: fenTextOrDash(coupon.discount_cent),
          sort_no: coupon.sort_no,
        })),
    })
  },

  onWarehouseChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    this.setData({ warehouseIndex: Number(event.detail.value) })
    void this.requestQuote()
  },

  onAddressChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const index = Number(event.detail.value)
    const address = this.data.addresses[index]
    this.setData({
      addressIndex: index,
      addressDetailText: address === undefined ? '' : address.detail,
    })
    void this.requestQuote()
  },

  onSlotChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    this.setData({ slotIndex: Number(event.detail.value) })
    void this.requestQuote()
  },

  onPaymentMethodTap(event: DatasetEvent<{ method: string }>) {
    const method = event.currentTarget.dataset.method
    const index = this.data.paymentOptions.findIndex((option) => option.value === method)
    if (index < 0) return
    this.setData({
      paymentMethodIndex: index,
      paymentOptions: this.data.paymentOptions.map((option, i) => ({ ...option, selected: i === index })),
    })
  },

  onCouponTap(event: DatasetEvent<{ id: number }>) {
    const id = event.currentTarget.dataset.id
    const option = this.data.coupons.find((item) => item.coupon_instance_id === id)
    if (option === undefined) return
    if (option.unavailable_reason !== '') {
      wx.showToast({ title: option.unavailable_reason, icon: 'none' })
      return
    }
    if (!option.selected && option.disabled) {
      wx.showToast({ title: '同一活动的券每单限用一张', icon: 'none' })
      return
    }

    this.setData({
      coupons: this.data.coupons.map((item) =>
        item.coupon_instance_id === id ? { ...item, selected: !item.selected } : item,
      ),
    })
    this.refreshCouponDisabled()
    void this.requestQuote()
  },

  onRemarkInput(event: InputEvent) {
    this.setData({ remark: event.detail.value })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  /** 结束代客：二次确认后清理代客范围并回业务员工作台；提交中禁用避免覆盖成功跳转。 */
  onEndActing() {
    if (this.data.submitting) return
    wx.showModal({
      title: '结束代客',
      content: '结束后将清空当前代客客户的价格、地址与券缓存',
      success: (res) => {
        if (!res.confirm) return
        clearActingScope()
        wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
      },
    })
  },

  retryLoad() {
    void this.init()
  },

  retryQuote() {
    void this.requestQuote()
  },

  async onSubmit() {
    if (this.data.submitting) return
    const quote = this.data.quote
    if (quote === null) {
      wx.showToast({ title: '报价还没算好，请稍候', icon: 'none' })
      return
    }
    if (this.data.quoting) {
      wx.showToast({ title: '正在重新试算，请稍候', icon: 'none' })
      return
    }
    if (this.data.minOrderGapCent > 0) {
      wx.showToast({ title: this.data.minOrderGapText, icon: 'none' })
      return
    }
    const method = this.currentPaymentMethod()
    if (method === '') {
      wx.showToast({ title: '当前没有可用的支付方式', icon: 'none' })
      return
    }
    const orderKey = this.data.orderKey === '' ? newIdempotencyKey('order') : this.data.orderKey

    this.setData({ submitting: true, orderKey, errorMessage: '', requestId: '', fieldErrors: [] })
    try {
      const order = await submitOrder(
        {
          quote_id: quote.quote_id,
          payment_method: method as PaymentMethod,
          quote_version: quote.quote_version,
          remark: this.data.remark.trim(),
          expected_slot: this.currentSlot(),
        },
        orderKey,
      )
      wx.redirectTo({ url: `/pages/order/result/index?orderNo=${order.order_no}` })
    } catch (error) {
      if (isApiError(error) && error.status === 409 && error.code === 'QUOTE_CHANGED') {
        wx.showToast({ title: '价格已变化，已重新试算', icon: 'none', duration: 2000 })
        this.setData({ orderKey: newIdempotencyKey('order') })
        await this.requestQuote()
        return
      }
      if (isApiError(error) && error.status === 422 && error.details !== undefined) {
        this.setData({ fieldErrors: toFieldErrorViews(error.details) })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    } finally {
      this.setData({ submitting: false })
    }
  },
})
