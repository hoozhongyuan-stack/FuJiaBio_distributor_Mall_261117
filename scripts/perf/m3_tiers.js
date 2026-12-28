#!/usr/bin/env node
// M3 §5.10 分档压测编排：50 / 100 / 200 并发 × 每档 15 分钟。
//
// 用法（在预发/部署环境执行；写场景需 ALLOW_WRITE=1）：
//   M3_BASE_URL=http://127.0.0.1:8080 M3_TOKEN=<staff-token> ALLOW_WRITE=1 \
//   node scripts/perf/m3_tiers.js \
//     --fixtures scripts/perf/m3_fixtures.json \
//     --scenarios print-view,outbound,grab,sign,batch-print \
//     --tiers 50,100,200 --duration-seconds 900 --report-dir perf-reports
//
// 口径（评审 N6）：
// - 只读场景（print-view）与写场景分离执行；写场景必须显式 ALLOW_WRITE=1；
// - 写场景夹具必须按档提供（{"outbound":{"50":[...],"100":[...],"200":[...]}}），
//   禁止多档复用同一批夹具；只读场景可用数组（循环复用）；
// - 每档独立进程执行，报告 2xx 服务延迟 P95、成功率、业务拒绝率、非预期错误率、40P01；
// - 任一组合未通过（2xx P95 超阈值 / 成功率不足 / 业务拒绝率超限 / 非预期错误率 ≥0.1% /
//   出现 40P01 / 写场景夹具耗尽）则退出码非 0。

'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const WRITE_SCENARIOS = new Set(['outbound', 'grab', 'sign', 'batch-print']);

function parseArgs(argv) {
  const args = {
    fixtures: '',
    scenarios: ['print-view', 'outbound', 'grab', 'sign', 'batch-print'],
    tiers: [50, 100, 200],
    durationSeconds: 900,
    reportDir: 'perf-reports',
  };
  for (let i = 2; i < argv.length; i += 1) {
    const key = argv[i];
    const value = argv[i + 1];
    switch (key) {
      case '--fixtures':
        args.fixtures = value;
        i += 1;
        break;
      case '--scenarios':
        args.scenarios = value.split(',').map((item) => item.trim()).filter(Boolean);
        i += 1;
        break;
      case '--tiers':
        args.tiers = value
          .split(',')
          .map((item) => Number(item.trim()))
          .filter((item) => Number.isFinite(item) && item > 0);
        i += 1;
        break;
      case '--duration-seconds':
        args.durationSeconds = Number(value);
        i += 1;
        break;
      case '--report-dir':
        args.reportDir = value;
        i += 1;
        break;
      case '--help':
      case '-h':
        console.log(
          'M3_BASE_URL=... M3_TOKEN=... ALLOW_WRITE=1 node scripts/perf/m3_tiers.js --fixtures FILE [--scenarios print-view,outbound] [--tiers 50,100,200] [--duration-seconds 900] [--report-dir DIR]'
        );
        process.exit(0);
        break;
      default:
        throw new Error(`未知参数：${key}`);
    }
  }
  if (!args.fixtures) throw new Error('缺少 --fixtures');
  if (!process.env.M3_BASE_URL) throw new Error('缺少环境变量 M3_BASE_URL');
  if (!process.env.M3_TOKEN) throw new Error('缺少环境变量 M3_TOKEN');
  return args;
}

function main() {
  const args = parseArgs(process.argv);
  const fixturesPath = path.resolve(args.fixtures);
  const fixturesByScenario = JSON.parse(fs.readFileSync(fixturesPath, 'utf8'));

  for (const scenario of args.scenarios) {
    const raw = fixturesByScenario[scenario];
    if (WRITE_SCENARIOS.has(scenario)) {
      if (!raw || Array.isArray(raw)) {
        throw new Error(
          `写场景 ${scenario} 的夹具必须按档提供（{"${scenario}":{"50":[...],"100":[...],"200":[...]}}），禁止多档复用同一批夹具`
        );
      }
      if (process.env.ALLOW_WRITE !== '1') {
        throw new Error(`写场景 ${scenario} 需要显式设置 ALLOW_WRITE=1`);
      }
      for (const tier of args.tiers) {
        const list = raw[String(tier)];
        if (!Array.isArray(list) || list.length === 0) {
          throw new Error(`写场景 ${scenario} 缺少档位 ${tier} 的夹具数组`);
        }
      }
    } else if (!Array.isArray(raw) && (!raw || typeof raw !== 'object')) {
      throw new Error(`只读场景 ${scenario} 缺少夹具数组`);
    }
  }

  const reportDir = path.resolve(args.reportDir);
  fs.mkdirSync(reportDir, { recursive: true });
  const runner = path.join(__dirname, 'm3_load.js');
  const results = [];
  let failed = 0;

  for (const scenario of args.scenarios) {
    for (const concurrency of args.tiers) {
      const reportPath = path.join(reportDir, `${scenario}-${concurrency}.json`);
      const child = spawnSync(
        process.execPath,
        [
          runner,
          '--base-url',
          process.env.M3_BASE_URL,
          '--token',
          process.env.M3_TOKEN,
          '--scenario',
          scenario,
          '--tier',
          String(concurrency),
          '--concurrency',
          String(concurrency),
          '--duration-seconds',
          String(args.durationSeconds),
          '--fixtures',
          fixturesPath,
          '--report',
          reportPath,
        ],
        { stdio: 'inherit', env: process.env }
      );
      let report = null;
      if (fs.existsSync(reportPath)) {
        report = JSON.parse(fs.readFileSync(reportPath, 'utf8'));
      }
      const ok = child.status === 0 && report !== null && report.passed === true;
      if (!ok) failed += 1;
      results.push({
        scenario,
        write_scenario: WRITE_SCENARIOS.has(scenario),
        concurrency,
        duration_seconds: args.durationSeconds,
        exit_code: child.status,
        passed: ok,
        p95_2xx_ms: report ? report.latency_ms_2xx.p95 : null,
        p99_2xx_ms: report ? report.latency_ms_2xx.p99 : null,
        success_rate: report ? report.success_rate : null,
        business_reject_rate: report ? report.business_reject_rate : null,
        unexpected_error_rate: report ? report.unexpected_error_rate : null,
        deadlock_40p01: report ? report.deadlock_40p01 : null,
        total_requests: report ? report.total_requests : null,
        fixtures_total: report ? report.fixtures_total : null,
        fixtures_exhausted: report ? report.fixtures_exhausted : null,
        fail_reasons: report ? report.fail_reasons : null,
        report: path.relative(process.cwd(), reportPath),
      });
    }
  }

  const summary = {
    generated_at: new Date().toISOString(),
    base_url: process.env.M3_BASE_URL,
    duration_seconds: args.durationSeconds,
    tiers: args.tiers,
    scenarios: args.scenarios,
    passed: failed === 0,
    failed_combinations: failed,
    results,
  };
  fs.writeFileSync(
    path.join(reportDir, 'summary.json'),
    `${JSON.stringify(summary, null, 2)}\n`,
    'utf8'
  );
  const lines = [
    '# M3 §5.10 压测汇总',
    '',
    `- 生成时间：${summary.generated_at}`,
    `- 目标：${summary.base_url}`,
    `- 档位：${summary.tiers.join(' / ')} 并发，每档 ${summary.duration_seconds}s`,
    `- 结论：${summary.passed ? '通过' : `未通过（${failed} 个组合失败）`}`,
    '',
    '| 场景 | 并发 | 请求数 | 2xx P95(ms) | 2xx P99(ms) | 成功率 | 业务拒绝率 | 非预期错误率 | 40P01 | 结果 | 报告 |',
    '|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|',
    ...results.map(
      (item) =>
        `| ${item.scenario} | ${item.concurrency} | ${item.total_requests ?? '-'} | ${item.p95_2xx_ms ?? '-'} | ${item.p99_2xx_ms ?? '-'} | ${item.success_rate ?? '-'} | ${item.business_reject_rate ?? '-'} | ${item.unexpected_error_rate ?? '-'} | ${item.deadlock_40p01 ?? '-'} | ${item.passed ? '通过' : '失败'} | ${item.report} |`
    ),
    '',
  ];
  fs.writeFileSync(path.join(reportDir, 'summary.md'), lines.join('\n'), 'utf8');
  console.log(lines.join('\n'));
  if (!summary.passed) process.exitCode = 1;
}

try {
  main();
} catch (error) {
  console.error(`[m3_tiers] ${error.stack || error}`);
  process.exit(1);
}
