/**
 * 配送员端 P2 体验收尾：六项收口（node --test）。
 *
 * 口径：
 * 1) 转单凭证图片已整项摘除（0031 回退：无迁移/无后端字段/无小程序回显）；
 * 2) 任务费用逐单说明 + 配送员收入试算器（口径以现有 fee/费用字段为准，不新增计费规则）；
 * 3) 大厅列表展示待抢任务数量（首屏未成功前显示「—」，不暴露确定性 0）；
 * 4) 终态任务详情隐藏空的底部操作条（底栏隐藏时同步去掉 180rpx 底部预留）；
 * 5) 转单申请表单按 can_transfer 门控：不可转单时不展示入口或给出明确原因，不再以提交后 409 兜底；
 * 6) 契约 P-DEL-1/P-DEL-2 变异覆盖由 contracts/check.test.mjs 负责（本文件只做静态锚点）。
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import test from 'node:test'

const ROOT = fileURLToPath(new URL('../', import.meta.url))

test('P2 静态：凭证摘除、试算器、待抢数量、终态隐藏空底栏、can_transfer 门控锚点', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')

  // 1) 转单凭证图片已整项摘除（0031 回退）
  const detailWxml = read('packages/delivery/pages/task/detail/index.wxml')
  const detailTs = read('packages/delivery/pages/task/detail/index.ts')
  assert.ok(!detailTs.includes('proof_file_id'), '任务详情 TS 不再映射 transfers[].proof_file_id（已摘除）')
  assert.ok(!detailTs.includes('proof_image_path'), '任务详情 TS 不再加载凭证图片回显路径（已摘除）')
  assert.ok(!detailTs.includes('loadTransferProofImages'), '任务详情不再提供凭证图片加载方法（已摘除）')
  assert.ok(!detailWxml.includes('transfer-proof-image'), '交接历史行不再回显凭证图片（已摘除）')

  const apiTs = read('utils/api.ts')
  // TransferRecord/TransferRequest 不再声明 proof_file_id（SignRecordSummary 保留合法签收字段）
  const transferRecordMatch = apiTs.match(/export interface TransferRecord \{[^}]*\}/)
  const transferRequestMatch = apiTs.match(/export interface TransferRequest \{[^}]*\}/)
  assert.ok(transferRecordMatch && !transferRecordMatch[0].includes('proof_file_id'), 'TransferRecord 不再声明 proof_file_id（已摘除）')
  assert.ok(transferRequestMatch && !transferRequestMatch[0].includes('proof_file_id'), 'TransferRequest 不再声明 proof_file_id（已摘除）')

  // 2) 任务费用逐单说明 + 收入试算器
  const feesTs = read('packages/delivery/pages/fees/index.ts')
  const feesWxml = read('packages/delivery/pages/fees/index.wxml')
  assert.ok(feesTs.includes('calculatorOrders'), 'fees 页需支持收入试算器输入（预计单量）')
  assert.ok(feesTs.includes('calculatorFeePerOrder'), 'fees 页需支持收入试算器输入（单笔收益）')
  assert.ok(feesTs.includes('calculatorHint'), 'fees 页需展示口径说明（沿用现有 fee 字段）')
  assert.ok(feesTs.includes('pricedCount'), '均值分母需只用有费用单数（pricedCount），杜绝 null 行拉低均值')
  assert.ok(feesTs.includes('recalcCalculator'), '输入即时重算（recalcCalculator）')
  assert.ok(feesWxml.includes('收入试算器'), 'fees 页需展示「收入试算器」卡片')
  assert.ok(feesWxml.includes('逐单计费依据'), 'fees 页需保留「逐单计费依据」明细')
  assert.ok(feesWxml.includes('仅试算，不影响结算'), '试算器需标注「仅试算，不影响结算」')

  // 3) 大厅列表展示待抢任务数量
  const poolWxml = read('packages/delivery/pages/pool/index.wxml')
  assert.ok(poolWxml.includes('待抢任务'), '大厅工具栏需展示「待抢任务」计数')
  assert.ok(poolWxml.includes('{{total}}'), '待抢数量需使用后端 meta.total 全量口径')

  // 4) 终态任务详情隐藏空的底部操作条
  assert.ok(
    detailWxml.includes("detail.can_start || detail.can_transfer || detail.can_reject || detail.can_sign"),
    '底部操作条需按四动作任一为 true 才渲染（终态全 false 时隐藏）',
  )

  // 5) 转单申请表单按 can_transfer 门控
  const transferTs = read('packages/delivery/pages/transfer/index.ts')
  const transferWxml = read('packages/delivery/pages/transfer/index.wxml')
  assert.ok(transferTs.includes('canTransfer'), '转单页需维护 canTransfer 门控状态')
  assert.ok(transferTs.includes('transferBlockedReason'), '转单页需维护不可转单原因')
  assert.ok(transferTs.includes("actions.indexOf('transfer') >= 0"), '按 allowed_actions 含 transfer 判定 can_transfer')
  assert.ok(transferTs.includes('hasAnyPending'), '任意 pending（含他人 pending）时不展示入口')
  assert.ok(transferTs.includes('hasCollected'), '代收金额 collected_cent>0 也算入门控')
  assert.ok(transferTs.includes('isStalePending'), '重派遗留 stale pending 也算入门控')
  assert.ok(transferTs.includes('当前任务状态'), '不可转单时给出明确原因（任务状态/可执行动作）')
  assert.ok(transferWxml.includes('wx:elif="{{!canTransfer}}"'), '不可转单时不展示表单，改为原因提示')
  assert.ok(transferWxml.includes('wx:else'), '可转单时才渲染申请表单')
  assert.ok(transferWxml.includes('去撤回'), '已有 pending 时给出就地「去撤回」出口')
  assert.ok(transferWxml.includes('submitSuccess'), '提交成功改中性结果态')
  assert.ok(transferWxml.includes('noPermission'), '403/404 无权限态')

  // 6) 契约 P-DEL-1/P-DEL-2 变异覆盖锚点（契约侧由 contracts/check.test.mjs 实现）
  const contractTest = read('../contracts/check.test.mjs')
  assert.ok(contractTest.includes('P-DEL-1'), '契约测试需标注 P-DEL-1（header example 与 Content-Type 缺失变异）')
  assert.ok(contractTest.includes('P-DEL-2'), '契约测试需标注 P-DEL-2（print-jobs confirm/fail、transfer accept/reject content 缺失变异）')
  assert.ok(contractTest.includes('147'), '变异总量断言需同步更新为 147')
})
