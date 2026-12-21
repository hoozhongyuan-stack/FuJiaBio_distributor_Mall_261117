/**
 * 触发浏览器下载（CSV 导出 / 私有附件）。
 *
 * 附件与导出都带鉴权头，不能直接用 `<a href>`，因此统一先取回 Blob 再落盘。
 */
export function saveBlob(blob: Blob, fileName: string): void {
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = fileName
  anchor.style.display = 'none'
  document.body.appendChild(anchor)
  anchor.click()
  document.body.removeChild(anchor)
  URL.revokeObjectURL(url)
}
