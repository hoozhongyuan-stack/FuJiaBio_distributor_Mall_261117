/**
 * 收货地址列表（MP-P13 / W-05）：默认标记 / 设为默认 / 编辑 / 删除确认 / 新增地址。
 *
 * 只调现有端点：`GET/POST/PUT/DELETE /customers/me/addresses*`；
 * 代客等非客户身份按契约 403，页面给 E3 提示并回「我的」。
 */

import { Address, deleteAddress, fetchAddresses, setDefaultAddress } from '../../../utils/api'
import { DatasetEvent } from '../../../utils/events'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

interface AddressRowView {
  address_id: number
  receiver: string
  phone: string
  full_address: string
  is_default: boolean
}

type AddressListData = {
  loading: boolean
  loaded: boolean
  timedOut: boolean
  skeletonState: string
  skeletonSlow: boolean
  reduceMotion: boolean
  errorMessage: string
  noticeMessage: string
  requestId: string
  forbidden: boolean
  addresses: AddressRowView[]
  actingId: number
}

const initialData: AddressListData = {
  loading: true,
  loaded: false,
  timedOut: false,
  skeletonState: 'loading',
  skeletonSlow: false,
  reduceMotion: false,
  errorMessage: '',
  noticeMessage: '',
  requestId: '',
  forbidden: false,
  addresses: [],
  actingId: 0,
}

function toRow(address: Address): AddressRowView {
  return {
    address_id: address.address_id,
    receiver: address.receiver,
    phone: address.phone,
    full_address: `${address.province}${address.city}${address.district}${address.detail}`,
    is_default: address.is_default,
  }
}

Page({
  data: initialData as AddressListData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load()
  },

  async onPullDownRefresh() {
    await this.load()
    wx.stopPullDownRefresh()
  },

  async load() {
    const showSkeleton = !this.data.loaded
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
      noticeMessage: '',
      requestId: '',
      forbidden: false,
    })
    try {
      const addresses = await fetchAddresses()
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({ addresses: addresses.map(toRow) })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        this.setData({ forbidden: true, loading: false, loaded: true })
        if (showSkeleton) gate.finish()
        return
      }
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ errorMessage: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true, noticeMessage: view.message })
      }
    }
  },

  retry() {
    void this.load()
  },

  goAdd() {
    wx.navigateTo({ url: '/pages/address/edit/index' })
  },

  goEdit(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (id <= 0) return
    wx.navigateTo({ url: `/pages/address/edit/index?addressId=${id}` })
  },

  async onSetDefault(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    const target = this.data.addresses.find((item) => item.address_id === id)
    if (target === undefined || target.is_default) return
    try {
      await setDefaultAddress(id)
      wx.showToast({ title: '已设为默认地址', icon: 'success' })
      await this.load()
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    }
  },

  onDelete(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    const target = this.data.addresses.find((item) => item.address_id === id)
    if (target === undefined) return
    wx.showModal({
      title: '删除此收货地址？',
      content: `${target.receiver} ${target.phone}`,
      confirmText: '确认删除',
      success: (res) => {
        if (res.confirm) void this.remove(id)
      },
    })
  },

  async remove(id: number) {
    try {
      await deleteAddress(id)
      wx.showToast({ title: '地址已删除', icon: 'success' })
      await this.load()
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    }
  },

  goProfile() {
    wx.switchTab({ url: '/pages/profile/index' })
  },

  goBack() {
    if (getCurrentPages().length > 1) {
      wx.navigateBack({ delta: 1 })
      return
    }
    wx.switchTab({ url: '/pages/profile/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
