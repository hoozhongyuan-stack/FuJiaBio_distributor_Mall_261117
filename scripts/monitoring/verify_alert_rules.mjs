#!/usr/bin/env node
// G5-5 告警规则离线验证：
// 1) 解析 monitoring/prometheus/rules/g5-5.yml，确认规则引用的指标都在场景基线里；
// 2) 对每个场景（outbox 积压、导出失败、归档失败、403 峰值等）按规则表达式求值，
//    断言预期告警触发；healthy 场景断言零告警。
//
// 说明：本脚本是项目内轻量求值器（支持 sum/max/min/avg/increase 与比较运算符，
// 不做 for 持续时间等待）；Prometheus/promtool 在真实环境仍应执行
// `promtool check rules` 与 `promtool test rules`。

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { parseYaml } from "../../contracts/yaml-mini.mjs";

const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const rulesPath = path.join(root, "monitoring/prometheus/rules/g5-5.yml");
const scenariosPath = path.join(root, "monitoring/scenarios/g5-5-scenarios.json");

const rulesDoc = parseYaml(fs.readFileSync(rulesPath, "utf8"));
const scenariosDoc = JSON.parse(fs.readFileSync(scenariosPath, "utf8"));

const rules = [];
for (const group of rulesDoc.groups ?? []) {
  for (const rule of group.rules ?? []) {
    if (!rule.alert) continue;
    rules.push({
      name: rule.alert,
      expr: String(rule.expr ?? "").trim(),
      severity: rule.labels?.severity ?? "unknown",
    });
  }
}

if (rules.length === 0) {
  console.error("未解析到任何告警规则，请检查 YAML 格式");
  process.exit(1);
}

const names = new Set();
for (const rule of rules) {
  if (names.has(rule.name)) {
    console.error(`告警名重复：${rule.name}`);
    process.exit(1);
  }
  names.add(rule.name);
}

const sampleKey = (metric, labels) =>
  `${metric}{${Object.keys(labels)
    .sort()
    .map((key) => `${key}=${JSON.stringify(String(labels[key]))}`)
    .join(",")}}`;

const nowEpoch = Number(scenariosDoc.now_epoch ?? Math.floor(Date.now() / 1000));
const derivedAgeMetrics = [
  [
    "b2b_report_daily_orders_latest_rebuilt_timestamp_seconds",
    "b2b_report_daily_orders_latest_rebuilt_age_seconds",
  ],
  [
    "b2b_report_daily_stock_latest_rebuilt_timestamp_seconds",
    "b2b_report_daily_stock_latest_rebuilt_age_seconds",
  ],
];

function mergeSamples(baseline, overrides) {
  const map = new Map();
  for (const sample of baseline) {
    map.set(sampleKey(sample.metric, sample.labels ?? {}), {
      metric: sample.metric,
      labels: sample.labels ?? {},
      value: Number(sample.value),
    });
  }
  for (const sample of overrides) {
    map.set(sampleKey(sample.metric, sample.labels ?? {}), {
      metric: sample.metric,
      labels: sample.labels ?? {},
      value: Number(sample.value),
    });
  }
  // 年龄不再由场景外部常量喂入：统一由 latest_rebuilt_timestamp 与固定 now_epoch 推导，
  // 与真库查询 now() - MAX(rebuilt_at) 语义一致。
  for (const [timestampMetric, ageMetric] of derivedAgeMetrics) {
    const timestampSample = map.get(sampleKey(timestampMetric, {}));
    if (timestampSample) {
      map.set(sampleKey(ageMetric, {}), {
        metric: ageMetric,
        labels: {},
        value: Math.max(0, nowEpoch - timestampSample.value),
      });
    }
  }
  return [...map.values()];
}

function parseSelector(selector) {
  const text = selector.trim();
  const match = text.match(/^([a-zA-Z_:][a-zA-Z0-9_:]*)(?:\{(.*)\})?$/);
  if (!match) {
    throw new Error(`无法解析选择器：${selector}`);
  }
  const metric = match[1];
  const labels = {};
  const raw = match[2] ?? "";
  if (raw.trim() !== "") {
    for (const pair of raw.split(",")) {
      const item = pair.trim().match(/^([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*"((?:[^"\\]|\\.)*)"$/);
      if (!item) throw new Error(`无法解析标签：${pair}（选择器 ${selector}）`);
      labels[item[1]] = item[2].replace(/\\"/g, '"').replace(/\\\\/g, "\\");
    }
  }
  return { metric, labels };
}

function select(samples, selector) {
  const { metric, labels } = parseSelector(selector);
  return samples.filter(
    (sample) =>
      sample.metric === metric &&
      Object.entries(labels).every(([key, value]) => sample.labels[key] === value),
  );
}

function evaluateExpr(expr, samples) {
  const compare = expr.match(/^(.+?)\s*(==|!=|>=|<=|>|<)\s*(-?[0-9.]+)$/);
  if (!compare) throw new Error(`不支持的表达式：${expr}`);
  const lhs = compare[1].trim();
  const op = compare[2];
  const rhs = Number(compare[3]);

  let value;
  const agg = lhs.match(/^(sum|max|min|avg|increase)\((.*)\)$/);
  if (agg) {
    const fn = agg[1];
    const inner = agg[2].trim();
    const range = inner.match(/^(.+)\[[^\]]+\]$/);
    const selector = range ? range[1].trim() : inner;
    const selected = select(samples, selector);
    if (fn === "increase") {
      // 离线单点样本：把样本值视为窗口增量（真实 Prometheus 按 counter 增量计算）。
      value = selected.reduce((acc, sample) => acc + sample.value, 0);
    } else {
      const values = selected.map((sample) => sample.value);
      if (values.length === 0) return false;
      if (fn === "sum") value = values.reduce((acc, v) => acc + v, 0);
      if (fn === "max") value = Math.max(...values);
      if (fn === "min") value = Math.min(...values);
      if (fn === "avg") value = values.reduce((acc, v) => acc + v, 0) / values.length;
    }
  } else {
    const selected = select(samples, lhs);
    if (selected.length === 0) return false;
    value = selected[0].value;
  }

  switch (op) {
    case "==":
      return value === rhs;
    case "!=":
      return value !== rhs;
    case ">":
      return value > rhs;
    case "<":
      return value < rhs;
    case ">=":
      return value >= rhs;
    case "<=":
      return value <= rhs;
    default:
      return false;
  }
}

// 静态检查：规则表达式中出现的指标名必须在基线样本中存在（或由 timestamp 推导的 age 指标）。
const baselineMetrics = new Set(scenariosDoc.baseline.map((sample) => sample.metric));
if (!baselineMetrics.has("up")) {
  console.error("场景基线缺少 Prometheus target `up` 样本（target-down 规则需要）");
  process.exit(1);
}
for (const [timestampMetric, ageMetric] of derivedAgeMetrics) {
  if (!baselineMetrics.has(timestampMetric)) {
    console.error(`场景基线缺少时间戳指标：${timestampMetric}（无法推导 ${ageMetric}）`);
    process.exit(1);
  }
  baselineMetrics.add(ageMetric);
}
const exprMetricRegex = /\b(b2b_[a-z0-9_]+)\b/g;
const missing = new Set();
for (const rule of rules) {
  for (const match of rule.expr.matchAll(exprMetricRegex)) {
    if (!baselineMetrics.has(match[1])) missing.add(`${rule.name}: ${match[1]}`);
  }
}
if (missing.size > 0) {
  console.error(`规则引用了场景基线中不存在的指标：\n${[...missing].join("\n")}`);
  process.exit(1);
}

let failed = 0;
for (const scenario of scenariosDoc.scenarios) {
  const samples = mergeSamples(scenariosDoc.baseline, scenario.overrides ?? []);
  const triggered = rules
    .filter((rule) => evaluateExpr(rule.expr, samples))
    .map((rule) => rule.name)
    .sort();
  const expected = [...(scenario.expected_alerts ?? [])].sort();
  const missingAlerts = expected.filter((name) => !triggered.includes(name));
  const unexpectedAlerts = triggered.filter((name) => !expected.includes(name));

  if (missingAlerts.length > 0 || unexpectedAlerts.length > 0) {
    failed += 1;
    console.error(`场景 ${scenario.name} 失败`);
    if (missingAlerts.length > 0) console.error(`  未触发预期告警：${missingAlerts.join(", ")}`);
    if (unexpectedAlerts.length > 0) console.error(`  出现非预期告警：${unexpectedAlerts.join(", ")}`);
  } else {
    console.log(`场景 ${scenario.name}: PASS（触发 ${triggered.length} 条：${triggered.join(", ") || "无"}）`);
  }
}

if (failed > 0) {
  console.error(`告警规则验证失败：${failed} 个场景不通过`);
  process.exit(1);
}
console.log(`告警规则验证通过：${rules.length} 条规则，${scenariosDoc.scenarios.length} 个场景`);

// 可选：对真实 /metrics 抓取文本求值（`--prom-file <path>`）。
const promArgIndex = process.argv.indexOf("--prom-file");
if (promArgIndex >= 0) {
  const promPath = process.argv[promArgIndex + 1];
  if (!promPath) {
    console.error("--prom-file 需要文件路径");
    process.exit(1);
  }
  const samples = [];
  for (const rawLine of fs.readFileSync(promPath, "utf8").split("\n")) {
    const line = rawLine.trim();
    if (line === "" || line.startsWith("#")) continue;
    const match = line.match(/^([a-zA-Z_:][a-zA-Z0-9_:]*)(?:\{(.*)\})?\s+(-?[0-9.eE+-]+)$/);
    if (!match) continue;
    const labels = {};
    if (match[2]) {
      for (const pair of match[2].split(",")) {
        const item = pair.trim().match(/^([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*"((?:[^"\\]|\\.)*)"$/);
        if (item) labels[item[1]] = item[2].replace(/\\"/g, '"').replace(/\\\\/g, "\\");
      }
    }
    samples.push({ metric: match[1], labels, value: Number(match[3]) });
  }
  const triggered = rules.filter((rule) => evaluateExpr(rule.expr, samples));
  console.log(
    `真实样本 ${promPath}：解析 ${samples.length} 条，触发 ${triggered.length} 条告警` +
      (triggered.length > 0
        ? `（${triggered.map((rule) => `${rule.name}[${rule.severity}]`).join(", ")}）`
        : ""),
  );
}
