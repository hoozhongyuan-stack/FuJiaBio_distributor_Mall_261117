/**
 * 新增/编辑收货地址（MP-M07 / W-05）：
 * 字段对齐后端契约 `CustomerAddressInput`（receiver/phone/province/city/district/detail/is_default）；
 * 设计稿演示为单行「详细地址」，后端要求省/市/区/详细地址结构化，按后端真实能力落表并登记。
 *
 * 表单页首次进入不用骨架（states-spec §04），只有提交按钮 loading。
 */

import {
  Address,
  createAddress,
  fetchAddresses,
  updateAddress,
} from '../../../utils/api'
import {
  FieldIssue,
  toAddressInput,
  validateAddressForm,
} from '../../../utils/customer'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'

type FieldName = 'receiver' | 'phone' | 'province' | 'city' | 'district' | 'detail'

type AddressEditData = {
  addressId: number
  isEdit: boolean
  loading: boolean
  loadError: string
  receiver: string
  phone: string
  province: string
  city: string
  district: string
  detail: string
  isDefault: boolean
  fieldErrors: Record<string, string>
  errorMessage: string
  requestId: string
  submitting: boolean
  reduceMotion: boolean
}

const initialData: AddressEditData = {
  addressId: 0,
  isEdit: false,
  loading: false,
  loadError: '',
  receiver: '',
  phone: '',
  province: '',
  city: '',
  district: '',
  detail: '',
  isDefault: false,
  fieldErrors: {},
  errorMessage: '',
  requestId: '',
  submitting: false,
  reduceMotion: false,
}

function issuesToMap(issues: FieldIssue[]): Record<string, string> {
  const map: Record<string, string> = {}
  for (const issue of issues) map[issue.field] = issue.message
  return map
}

Page({
  data: initialData as AddressEditData,

  onLoad(query: Record<string, string | undefined>) {
    const addressId = Number(query.addressId === undefined ? '' : query.addressId)
    const isEdit = Number.isFinite(addressId) && addressId > 0
    this.setData({ addressId: isEdit ? addressId : 0, isEdit, loading: isEdit })
    if (isEdit) void this.loadAddress(addressId)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  async loadAddress(addressId: number) {
    try {
      const addresses = await fetchAddresses()
      const address = addresses.find((item: Address) => item.address_id === addressId)
      if (address === undefined) {
        this.setData({ loading: false, loadError: '该地址不存在或已删除' })
        return
      }
      this.setData({
        loading: false,
        receiver: address.receiver,
        phone: address.phone,
        province: address.province,
        city: address.city,
        district: address.district,
        detail: address.detail,
        isDefault: address.is_default,
      })
    } catch (error) {
      this.setData({ loading: false, loadError: describeError(error).message })
    }
  },

  retryLoad() {
    if (this.data.isEdit) {
      this.setData({ loading: true, loadError: '' })
      void this.loadAddress(this.data.addressId)
    }
  },

  onFieldInput(event: {
    detail: { value: string }
    currentTarget: { dataset: { field?: FieldName } }
  }) {
    const field = event.currentTarget.dataset.field
    if (field === undefined) return
    const patch: Record<string, unknown> = { [field]: event.detail.value, errorMessage: '', requestId: '' }
    this.setData(patch)
  },

  onToggleDefault() {
    this.setData({ isDefault: !this.data.isDefault })
  },

  async onSubmit() {
    if (this.data.submitting) return
    const input = toAddressInput({
      receiver: this.data.receiver,
      phone: this.data.phone,
      province: this.data.province,
      city: this.data.city,
      district: this.data.district,
      detail: this.data.detail,
      is_default: this.data.isDefault,
    })
    const issues = validateAddressForm({
      receiver: input.receiver,
      phone: input.phone,
      province: input.province,
      city: input.city,
      district: input.district,
      detail: input.detail,
      is_default: input.is_default === true,
    })
    if (issues.length > 0) {
      this.setData({ fieldErrors: issuesToMap(issues) })
      wx.showToast({ title: issues[0].message, icon: 'none' })
      return
    }
    this.setData({ submitting: true, fieldErrors: {}, errorMessage: '', requestId: '' })
    try {
      if (this.data.isEdit) {
        await updateAddress(this.data.addressId, input)
      } else {
        await createAddress(input)
      }
      this.setData({ submitting: false })
      wx.showToast({ title: this.data.isEdit ? '地址已保存' : '地址已新增', icon: 'success' })
      if (getCurrentPages().length > 1) {
        wx.navigateBack({ delta: 1 })
      } else {
        wx.redirectTo({ url: '/pages/address/list/index' })
      }
    } catch (error) {
      const next: Record<string, unknown> = { submitting: false }
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) map[detail.field] = detail.reason
        next.fieldErrors = map
      }
      const view = describeError(error)
      next.errorMessage = view.message
      next.requestId = view.request_id
      this.setData(next)
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
