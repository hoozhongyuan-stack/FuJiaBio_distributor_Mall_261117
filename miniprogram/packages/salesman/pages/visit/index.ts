/**
 * 拜访打卡（MP-P23 / W-14）：客户下拉 + 定位 + 仅现场拍照 + 确认打卡 + 拜访记录。
 *
 * 端点：`GET /admin/customers/{id}`（指定客户水合）、`POST /files`（私密照片）、
 * `POST /sales/visits`、`GET /sales/visits?customer_id=`；客户选择走 `customer-picker` 页。
 * 后端要求：`source=camera` + `photo_file_id`（私密文件）+ 经纬度缺一不可；表单页不铺骨架。
 */

import {
  createSalesVisit,
  CustomerDetail,
  downloadProofFile,
  fetchCustomerDetail,
  fetchSalesVisits,
  SalesVisitRecord,
  uploadProofFile,
} from '../../../../utils/api'
import { detectImageMime, isUploadSizeAllowed } from '../../../../utils/aftersale'
import {
  CustomerPickerSelection,
  fieldLabel,
  takeCustomerPickerSelection,
} from '../../../../utils/customer'
import { DatasetEvent } from '../../../../utils/events'
import { formatDateTime } from '../../../../utils/format'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

interface VisitHistoryView {
  visit_id: number
  checked_in_at_text: string
  location_text: string
  address_text: string
  photo_file_id: number
}

interface FieldErrorView {
  field: string
  label: string
  reason: string
}

interface VisitData {
  preferredCustomerId: number
  selectedCustomerId: number
  selectedLabel: string
  selectedContact: string
  selectedAddress: string
  customerError: string
  loading: boolean
  loadError: string
  errorKind: string
  requestId: string
  forbidden: boolean
  latitude: number | null
  longitude: number | null
  accuracy: number | null
  locationText: string
  locating: boolean
  locationError: string
  photoPath: string
  photoFileId: number | null
  photoKey: string
  uploadingPhoto: boolean
  photoError: string
  photoRequestId: string
  submitting: boolean
  errorMessage: string
  submitRequestId: string
  fieldErrors: FieldErrorView[]
  history: VisitHistoryView[]
  historyLoading: boolean
  historyLoaded: boolean
  historyError: string
  historyRequestId: string
  reduceMotion: boolean
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function addressTextOf(detail: CustomerDetail): string {
  const address =
    detail.addresses.find((item) => item.is_default) ?? detail.addresses[0]
  if (address === undefined) return ''
  return `${address.province}${address.city}${address.district}${address.detail}`
}

function toHistory(item: SalesVisitRecord): VisitHistoryView {
  return {
    visit_id: item.visit_id,
    checked_in_at_text: formatDateTime(item.checked_in_at),
    location_text: `纬度 ${item.latitude.toFixed(6)} · 经度 ${item.longitude.toFixed(6)}`,
    address_text: item.address_text === '' ? '未填写拜访地址' : item.address_text,
    photo_file_id: item.photo_file_id,
  }
}

Page({
  data: {
    preferredCustomerId: 0,
    selectedCustomerId: 0,
    selectedLabel: '',
    selectedContact: '',
    selectedAddress: '',
    customerError: '',
    loading: true,
    loadError: '',
    errorKind: '',
    requestId: '',
    forbidden: false,
    latitude: null,
    longitude: null,
    accuracy: null,
    locationText: '尚未定位',
    locating: false,
    locationError: '',
    photoPath: '',
    photoFileId: null,
    photoKey: '',
    uploadingPhoto: false,
    photoError: '',
    photoRequestId: '',
    submitting: false,
    errorMessage: '',
    submitRequestId: '',
    fieldErrors: [],
    history: [],
    historyLoading: false,
    historyLoaded: false,
    historyError: '',
    historyRequestId: '',
    reduceMotion: false,
  } as VisitData,

  onLoad(query?: Record<string, string | undefined>) {
    this.setData({ reduceMotion: getReduceMotion() })
    const raw = query === undefined ? '' : query.customer_id ?? ''
    const preferred = Number(raw)
    void this.load(preferred > 0 ? preferred : 0)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    if (this.data.loading) return
    const selection = takeCustomerPickerSelection()
    if (selection !== null) {
      this.applySelection(selection)
      void Promise.all([this.loadCustomerAddress(selection.customer_id), this.loadHistory()])
    }
  },

  onPullDownRefresh() {
    const preferred =
      this.data.selectedCustomerId > 0
        ? this.data.selectedCustomerId
        : this.data.preferredCustomerId
    void this.load(preferred).then(() => wx.stopPullDownRefresh())
  },

  applySelection(selection: CustomerPickerSelection) {
    this.setData({
      loading: false,
      preferredCustomerId: selection.customer_id,
      selectedCustomerId: selection.customer_id,
      selectedLabel: selection.company_name,
      selectedContact: `${selection.contact_name} · ${selection.phone}`,
      selectedAddress: '',
      customerError: '',
      loadError: '',
      errorKind: '',
      requestId: '',
      forbidden: false,
      errorMessage: '',
      fieldErrors: [],
      history: [],
      historyLoaded: false,
      historyError: '',
      historyRequestId: '',
    })
  },

  async load(preferredCustomerId: number) {
    this.setData({
      loading: true,
      preferredCustomerId: preferredCustomerId > 0 ? preferredCustomerId : 0,
      selectedCustomerId: 0,
      selectedLabel: '',
      selectedContact: '',
      selectedAddress: '',
      customerError: '',
      loadError: '',
      errorKind: '',
      requestId: '',
      forbidden: false,
      errorMessage: '',
      fieldErrors: [],
      history: [],
      historyLoaded: false,
      historyError: '',
      historyRequestId: '',
    })
    if (preferredCustomerId <= 0) {
      this.setData({ loading: false })
      return
    }
    try {
      const detail = await fetchCustomerDetail(preferredCustomerId)
      if (this.data.preferredCustomerId !== preferredCustomerId) return
      const address = addressTextOf(detail)
      this.setData({
        loading: false,
        selectedCustomerId: detail.customer_id,
        selectedLabel: detail.company_name,
        selectedContact: `${detail.contact_name} · ${detail.phone}`,
        selectedAddress: address === '' ? '未维护客户地址' : address,
        customerError: '',
        history: [],
        historyLoaded: false,
      })
      await this.loadHistory()
    } catch (error) {
      if (this.data.preferredCustomerId !== preferredCustomerId) return
      if (isApiError(error) && error.status === 403) {
        this.setData({ forbidden: true, loading: false })
        return
      }
      if (isApiError(error) && error.status === 404) {
        this.setData({
          loading: false,
          selectedCustomerId: 0,
          selectedLabel: '',
          selectedContact: '',
          selectedAddress: '',
          customerError: '指定的客户不存在或不在你的客户范围，请重新选择客户',
        })
        return
      }
      const view = describeError(error)
      this.setData({
        loading: false,
        errorKind: isOfflineError(error) ? 'offline' : 'failed',
        loadError: view.message,
        requestId: view.request_id,
      })
    }
  },

  goCustomerPicker() {
    wx.navigateTo({
      url: `/packages/salesman/pages/customer-picker/index?selected_id=${this.data.selectedCustomerId}`,
    })
  },

  async loadCustomerAddress(customerId: number) {
    try {
      const detail = await fetchCustomerDetail(customerId)
      if (customerId !== this.data.selectedCustomerId) return
      const address = addressTextOf(detail)
      this.setData({ selectedAddress: address === '' ? '未维护客户地址' : address })
    } catch {
      if (customerId !== this.data.selectedCustomerId) return
      this.setData({ selectedAddress: '未维护客户地址' })
    }
  },

  async loadHistory() {
    const customerId = this.data.selectedCustomerId
    if (customerId <= 0) {
      this.setData({ history: [], historyLoaded: true, historyLoading: false })
      return
    }
    this.setData({ historyLoading: true, historyError: '', historyRequestId: '' })
    try {
      const response = await fetchSalesVisits({ customer_id: customerId, limit: 50 })
      if (customerId !== this.data.selectedCustomerId) return
      this.setData({
        history: (response.items === undefined ? [] : response.items).map(toHistory),
        historyLoading: false,
        historyLoaded: true,
        historyError: '',
        historyRequestId: '',
      })
    } catch (error) {
      if (customerId !== this.data.selectedCustomerId) return
      const view = describeError(error)
      this.setData({
        historyLoading: false,
        historyLoaded: false,
        historyError: view.message,
        historyRequestId: view.request_id,
      })
    }
  },

  onLocate() {
    if (this.data.locating) return
    this.setData({ locating: true, locationError: '' })
    wx.getLocation({
      type: 'gcj02',
      success: (res) => {
        const accuracy =
          typeof res.accuracy === 'number' && Number.isFinite(res.accuracy)
            ? Math.ceil(res.accuracy)
            : null
        const accuracyText = accuracy === null ? '' : `（精度约 ${accuracy} 米）`
        this.setData({
          locating: false,
          latitude: res.latitude,
          longitude: res.longitude,
          accuracy,
          locationText: `纬度 ${res.latitude.toFixed(6)} · 经度 ${res.longitude.toFixed(6)}${accuracyText}`,
          locationError: '',
        })
      },
      fail: () => {
        this.setData({
          locating: false,
          locationText: '尚未定位',
          locationError: '定位失败，请检查定位权限后重试',
        })
      },
    })
  },

  onTakePhoto() {
    if (this.data.uploadingPhoto) return
    wx.chooseImage({
      count: 1,
      sizeType: ['compressed'],
      sourceType: ['camera'],
      success: (res) => {
        const first = res.tempFiles[0]
        const path = first !== undefined ? first.path : res.tempFilePaths[0] ?? ''
        if (path === '') return
        this.setData({
          photoPath: path,
          photoFileId: null,
          photoKey: newIdempotencyKey('visit-photo'),
          photoError: '',
          photoRequestId: '',
        })
        void this.uploadPhoto(path)
      },
      fail: () => {
        this.setData({ photoError: '无法打开相机，请检查相机权限后重试' })
      },
    })
  },

  async uploadPhoto(path: string) {
    if (path === '' || this.data.uploadingPhoto) return
    const key =
      this.data.photoKey !== '' && this.data.photoPath === path
        ? this.data.photoKey
        : newIdempotencyKey('visit-photo')
    let raw: string | ArrayBuffer
    try {
      raw = wx.getFileSystemManager().readFileSync(path)
    } catch {
      this.setData({
        uploadingPhoto: false,
        photoError: '读取图片失败，请重试',
        photoKey: '',
      })
      return
    }
    if (typeof raw === 'string') {
      this.setData({
        uploadingPhoto: false,
        photoError: '读取图片失败，请重试',
        photoKey: '',
      })
      return
    }
    const bytes = new Uint8Array(raw)
    const mime = detectImageMime(bytes)
    if (mime === null) {
      this.setData({ uploadingPhoto: false, photoError: '只支持 JPG / PNG 图片', photoKey: '' })
      return
    }
    if (!isUploadSizeAllowed(bytes.byteLength)) {
      this.setData({ uploadingPhoto: false, photoError: '图片大小不能超过 5MB', photoKey: '' })
      return
    }
    this.setData({ uploadingPhoto: true, photoError: '', photoRequestId: '', photoKey: key })
    try {
      const uploaded = await uploadProofFile(raw, mime, key)
      this.setData({
        uploadingPhoto: false,
        photoFileId: uploaded.id,
        photoPath: path,
        photoKey: '',
        photoError: '',
        photoRequestId: '',
      })
    } catch (error) {
      if (isSessionTerminated(error)) {
        this.setData({ uploadingPhoto: false })
        return
      }
      const view = describeError(error)
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const first = details[0]
        this.setData({
          uploadingPhoto: false,
          photoPath: path,
          photoFileId: null,
          photoKey: '',
          photoError: first === undefined ? error.message : `${fieldLabel(first.field)}：${first.reason}`,
          photoRequestId: error.request_id,
        })
        return
      }
      // 网络/5xx：保留幂等键，重试同一张图复用。
      this.setData({
        uploadingPhoto: false,
        photoPath: path,
        photoFileId: null,
        photoKey: key,
        photoError: view.message,
        photoRequestId: view.request_id,
      })
    }
  },

  onRetryPhoto() {
    if (this.data.uploadingPhoto || this.data.photoPath === '' || this.data.photoKey === '') return
    void this.uploadPhoto(this.data.photoPath)
  },

  onRemovePhoto() {
    if (this.data.uploadingPhoto) return
    this.setData({
      photoPath: '',
      photoFileId: null,
      photoKey: '',
      photoError: '',
      photoRequestId: '',
    })
  },

  onPreviewPhoto() {
    if (this.data.photoPath === '') return
    wx.previewImage({ urls: [this.data.photoPath], current: this.data.photoPath })
  },

  async onSubmit() {
    if (this.data.submitting) return
    if (this.data.selectedCustomerId <= 0) {
      this.setData({
        errorMessage: '请选择拜访客户',
        fieldErrors: [{ field: 'customer_id', label: fieldLabel('customer_id'), reason: '请选择拜访客户' }],
      })
      return
    }
    if (this.data.latitude === null || this.data.longitude === null) {
      this.setData({
        errorMessage: '请先获取现场定位',
        fieldErrors: [
          { field: 'latitude', label: fieldLabel('latitude'), reason: '请先获取现场定位' },
        ],
      })
      return
    }
    if (this.data.photoFileId === null) {
      this.setData({
        errorMessage: this.data.uploadingPhoto ? '现场照片上传中，请稍候' : '请现场拍摄拜访照片',
        fieldErrors: [
          {
            field: 'photo_file_id',
            label: fieldLabel('photo_file_id'),
            reason: this.data.uploadingPhoto ? '现场照片上传中' : '请现场拍摄拜访照片',
          },
        ],
      })
      return
    }
    if (this.data.uploadingPhoto) {
      this.setData({ errorMessage: '现场照片上传中，请稍候' })
      return
    }
    this.setData({ submitting: true, errorMessage: '', submitRequestId: '', fieldErrors: [] })
    try {
      await createSalesVisit({
        customer_id: this.data.selectedCustomerId,
        latitude: this.data.latitude,
        longitude: this.data.longitude,
        address_text: this.data.selectedAddress === '未维护客户地址' ? '' : this.data.selectedAddress,
        photo_file_id: this.data.photoFileId,
        source: 'camera',
      })
      this.setData({
        submitting: false,
        photoPath: '',
        photoFileId: null,
        photoKey: '',
        photoError: '',
        photoRequestId: '',
        latitude: null,
        longitude: null,
        accuracy: null,
        locationText: '尚未定位',
        locationError: '',
      })
      wx.showToast({ title: '拜访打卡成功', icon: 'success' })
      await this.loadHistory()
    } catch (error) {
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const fieldErrors = details.map((item) => ({
          field: item.field,
          label: fieldLabel(item.field),
          reason: item.reason,
        }))
        this.setData({
          submitting: false,
          errorMessage: fieldErrors.length === 0 ? error.message : '请检查打卡信息',
          submitRequestId: error.request_id,
          fieldErrors,
        })
        return
      }
      const view = describeError(error)
      this.setData({
        submitting: false,
        errorMessage:
          isApiError(error) && error.status === 403
            ? '当前身份不能拜访打卡'
            : view.message,
        submitRequestId: view.request_id,
      })
      if (isApiError(error) && error.status === 403) {
        wx.showToast({ title: '当前身份不能拜访打卡', icon: 'none' })
      }
    }
  },

  onPreviewHistoryPhoto(event: DatasetEvent<{ id: number }>) {
    const fileId = Number(event.currentTarget.dataset.id)
    if (fileId <= 0) return
    void this.openHistoryPhoto(fileId)
  },

  async openHistoryPhoto(fileId: number) {
    try {
      const path = await downloadProofFile(fileId)
      wx.previewImage({ urls: [path], current: path })
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },

  retry() {
    const preferred =
      this.data.selectedCustomerId > 0
        ? this.data.selectedCustomerId
        : this.data.preferredCustomerId
    void this.load(preferred)
  },

  retryHistory() {
    void this.loadHistory()
  },

  copyRequestId() {
    const requestId =
      this.data.requestId || this.data.photoRequestId || this.data.submitRequestId || this.data.historyRequestId
    if (requestId === '') return
    wx.setClipboardData({ data: requestId })
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
