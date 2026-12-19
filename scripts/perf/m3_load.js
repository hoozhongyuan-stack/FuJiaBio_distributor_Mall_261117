#!/usr/bin/env node
// M3 履约压测执行器（零依赖，Node 18+ 内置 fetch）。
//
// 用法：
//   # 只读场景（print-view）可直接运行
//   node scripts/perf/m3_load.js \
//     --base-url http://127.0.0.1:8080 --token <staff-token> \
//     --scenario print-view --concurrency 50 --duration-seconds 900 \
//     --fixtures scripts/perf/m3_fixtures.json --report perf-reports/print-view-50.json
//
//   # 写场景（outbound / grab / sign / batch-print）必须显式 ALLOW_WRITE=1 或 --allow-write
//   ALLOW_WRITE=1 node scripts/perf/m3_load.js ... --scenario outbound ...
//
// 场景与夹具（--fixtures JSON）：
//   print-view   [{"order_no":"XS..."}]                                  只读 GET /orders/{no}/delivery-note
//   outbound     [{"order_no":"XS...","key_prefix":"perf-out"}]          写 POST /orders/{no}/outbound
//   grab         [{"task_no":"PS...","token":"..."}]                     写 POST /delivery-tasks/{no}/grab
//   sign         [{"task_no":"PS...","token":"...","body":{...}}]        写 POST /delivery-tasks/{no}/sign
//   batch-print  [{"order_nos":["XS..."],"key_prefix":"perf-batch"}]     写 POST /print-jobs/batch
//
// 夹具可按档位提供（写场景多档必须按档提供，禁止跨档复用）：
//   { "outbound": { "50": [...], "100": [...], "200": [...] }, "print-view": [...] }
// 写场景夹具一次性消费（每个请求取下一个夹具，不循环复用）；耗尽即判失败。
// 只读场景允许循环复用。
//
// 口径（评审 B2/N6）：
// - 延迟同时报告「全部样本」与「仅 2xx」两套；门禁只按 2xx 服务延迟判定，
//   409/422 业务拒绝单独计数（不计入服务延迟）；
// - 成功门禁：success_2xx > 0 且 success_rate >= --min-success-rate（默认 0.99）；
//   业务拒绝率 <= --max-business-reject-rate（默认 0.01）；
// - 5xx、网络错误、响应体含 40P01 记非预期错误，非预期错误率必须 < 0.1%；
// - 写场景必须显式 ALLOW_WRITE=1；base-url 仅允许回环/私网/local/test/internal，
//   公网地址需显式加入 M3_ALLOWED_HOSTS；
// - --dry-run 只打印计划请求数/首条请求，不发网络请求；
// - 报告为 JSON，可直接作为 docs/M3-验收证据.md 的压测附件。

'use strict';

const fs = require('node:fs');
const path = require('node:path');

const SCENARIO_META = {
  'print-view': { write: false, p95LimitMs: 300 },
  outbound: { write: true, p95LimitMs: 800 },
  grab: { write: true, p95LimitMs: 500 },
  sign: { write: true, p95LimitMs: 800 },
  'batch-print': { write: true, p95LimitMs: 3000 },
};

function parseArgs(argv) {
  const args = {
    baseUrl: 'http://127.0.0.1:8080',
    token: '',
    scenario: '',
    tier: null,
    concurrency: 50,
    durationSeconds: 900,
    fixtures: '',
    report: '',
    p95LimitMs: null,
    errorRateLimit: 0.001,
    minSuccessRate: 0.99,
    maxBusinessRejectRate: 0.01,
    allowWrite: false,
    dryRun: false,
  };
  for (let i = 2; i < argv.length; i += 1) {
    const key = argv[i];
    const value = argv[i + 1];
    switch (key) {
      case '--base-url':
        args.baseUrl = value;
        i += 1;
        break;
      case '--token':
        args.token = value;
        i += 1;
        break;
      case '--scenario':
        args.scenario = value;
        i += 1;
        break;
      case '--tier':
        args.tier = value;
        i += 1;
        break;
      case '--concurrency':
        args.concurrency = Number(value);
        i += 1;
        break;
      case '--duration-seconds':
        args.durationSeconds = Number(value);
        i += 1;
        break;
      case '--fixtures':
        args.fixtures = value;
        i += 1;
        break;
      case '--report':
        args.report = value;
        i += 1;
        break;
      case '--p95-limit-ms':
        args.p95LimitMs = Number(value);
        i += 1;
        break;
      case '--error-rate-limit':
        args.errorRateLimit = Number(value);
        i += 1;
        break;
      case '--min-success-rate':
        args.minSuccessRate = Number(value);
        i += 1;
        break;
      case '--max-business-reject-rate':
        args.maxBusinessRejectRate = Number(value);
        i += 1;
        break;
      case '--allow-write':
        args.allowWrite = true;
        break;
      case '--dry-run':
        args.dryRun = true;
        break;
      case '--help':
      case '-h':
        console.log(
          'node scripts/perf/m3_load.js --base-url URL --token TOKEN --scenario print-view|outbound|grab|sign|batch-print [--tier 50|100|200] --concurrency N --duration-seconds N --fixtures FILE [--report FILE] [--dry-run] [--allow-write]'
        );
        process.exit(0);
        break;
      default:
        throw new Error(`未知参数：${key}`);
    }
  }
  if (!args.scenario || !SCENARIO_META[args.scenario]) {
    throw new Error(`缺少或未知 --scenario（支持：${Object.keys(SCENARIO_META).join(' / ')}）`);
  }
  if (!args.fixtures) throw new Error('缺少 --fixtures');
  if (!Number.isFinite(args.concurrency) || args.concurrency <= 0) {
    throw new Error('--concurrency 必须为正数');
  }
  if (!Number.isFinite(args.durationSeconds) || args.durationSeconds <= 0) {
    throw new Error('--duration-seconds 必须为正数');
  }
  return args;
}

function isPrivateOrLocalHost(hostname) {
  const host = hostname.toLowerCase();
  if (host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]') {
    return true;
  }
  if (host.endsWith('.local') || host.endsWith('.test') || host.endsWith('.internal')) {
    return true;
  }
  if (/^10\./.test(host) || /^192\.168\./.test(host)) return true;
  if (/^172\.(1[6-9]|2\d|3[01])\./.test(host)) return true;
  return false;
}

function validateBaseUrl(baseUrl) {
  let url;
  try {
    url = new URL(baseUrl);
  } catch (error) {
    throw new Error(`--base-url 非法：${baseUrl}`);
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error(`--base-url 协议必须是 http/https：${baseUrl}`);
  }
  const allowed = (process.env.M3_ALLOWED_HOSTS || '')
    .split(',')
    .map((item) => item.trim().toLowerCase())
    .filter(Boolean);
  const host = url.hostname.toLowerCase();
  if (!isPrivateOrLocalHost(host) && !allowed.includes(host)) {
    throw new Error(
      `拒绝访问非回环/私网地址 ${host}；如确为预发/测试域名，请显式加入环境变量 M3_ALLOWED_HOSTS`
    );
  }
  return url;
}

function selectFixtures(fixturesByScenario, scenario, tier) {
  const raw = fixturesByScenario[scenario];
  if (Array.isArray(raw)) {
    return { fixtures: raw, perTier: false };
  }
  if (raw && typeof raw === 'object') {
    const key = tier === null ? String(raw.default ?? '') : String(tier);
    const list = raw[key];
    if (!Array.isArray(list) || list.length === 0) {
      throw new Error(`夹具 ${scenario} 缺少档位 ${key} 的数组（按档提供：{"${scenario}":{"50":[...],"100":[...],"200":[...]}}）`);
    }
    return { fixtures: list, perTier: true };
  }
  throw new Error(`夹具文件缺少场景 ${scenario} 的数组或按档对象`);
}

function buildRequest(args, fixture, sequence) {
  const base = args.baseUrl.replace(/\/$/, '');
  const auth = fixture.token || args.token;
  const headers = { authorization: `Bearer ${auth}` };
  const scenario = args.scenario;
  if (scenario === 'outbound') {
    const key = `${fixture.key_prefix || 'perf-out'}-${sequence}`;
    return {
      url: `${base}/api/v1/orders/${encodeURIComponent(fixture.order_no)}/outbound`,
      method: 'POST',
      headers: { ...headers, 'idempotency-key': key },
      body: '',
    };
  }
  if (scenario === 'print-view') {
    return {
      url: `${base}/api/v1/orders/${encodeURIComponent(fixture.order_no)}/delivery-note`,
      method: 'GET',
      headers,
      body: null,
    };
  }
  if (scenario === 'grab') {
    return {
      url: `${base}/api/v1/delivery-tasks/${encodeURIComponent(fixture.task_no)}/grab`,
      method: 'POST',
      headers: {
        ...headers,
        'idempotency-key': `perf-grab-${sequence}`,
        'content-type': 'application/json',
      },
      body: '{}',
    };
  }
  if (scenario === 'sign') {
    return {
      url: `${base}/api/v1/delivery-tasks/${encodeURIComponent(fixture.task_no)}/sign`,
      method: 'POST',
      headers: {
        ...headers,
        'idempotency-key': `perf-sign-${sequence}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify(fixture.body || {}),
    };
  }
  if (scenario === 'batch-print') {
    return {
      url: `${base}/api/v1/print-jobs/batch`,
      method: 'POST',
      headers: {
        ...headers,
        'idempotency-key': `${fixture.key_prefix || 'perf-batch'}-${sequence}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify({ order_nos: fixture.order_nos || [], skip_printed: true }),
    };
  }
  throw new Error(`未知场景：${scenario}`);
}

function percentile(sorted, ratio) {
  if (sorted.length === 0) return 0;
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return sorted[index];
}

function latencyStats(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  return {
    count: sorted.length,
    p50: Number(percentile(sorted, 0.5).toFixed(2)),
    p95: Number(percentile(sorted, 0.95).toFixed(2)),
    p99: Number(percentile(sorted, 0.99).toFixed(2)),
    max: sorted.length === 0 ? 0 : Number(sorted[sorted.length - 1].toFixed(2)),
  };
}

async function main() {
  const args = parseArgs(process.argv);
  const meta = SCENARIO_META[args.scenario];
  validateBaseUrl(args.baseUrl);
  const allowWrite = args.allowWrite || process.env.ALLOW_WRITE === '1';
  if (meta.write && !allowWrite && !args.dryRun) {
    throw new Error(
      `场景 ${args.scenario} 为写操作；必须显式设置 ALLOW_WRITE=1 或 --allow-write 后才允许执行`
    );
  }

  const fixturesPath = path.resolve(args.fixtures);
  const fixturesByScenario = JSON.parse(fs.readFileSync(fixturesPath, 'utf8'));
  const { fixtures } = selectFixtures(fixturesByScenario, args.scenario, args.tier);
  const p95Limit = args.p95LimitMs ?? meta.p95LimitMs;

  if (args.dryRun) {
    const first = buildRequest(args, fixtures[0], 0);
    console.log(
      JSON.stringify(
        {
          dry_run: true,
          scenario: args.scenario,
          write: meta.write,
          allow_write: allowWrite,
          base_url: args.baseUrl,
          tier: args.tier,
          concurrency: args.concurrency,
          duration_seconds: args.durationSeconds,
          fixtures_total: fixtures.length,
          fixture_reuse: meta.write ? 'none (one-shot)' : 'cyclic',
          first_request: { method: first.method, url: first.url },
        },
        null,
        2
      )
    );
    return;
  }

  const allSamples = [];
  const okSamples = [];
  const statusCounts = {};
  let unexpected = 0;
  let businessRejected = 0;
  let success2xx = 0;
  let deadlock = 0;
  let sequence = 0;
  let fixturesUsed = 0;
  let fixturesExhausted = false;
  const stopAt = Date.now() + args.durationSeconds * 1000;

  const worker = async () => {
    while (Date.now() < stopAt) {
      let current;
      if (meta.write) {
        if (sequence >= fixtures.length) {
          fixturesExhausted = true;
          break;
        }
        current = sequence;
        sequence += 1;
        fixturesUsed += 1;
      } else {
        current = sequence;
        sequence += 1;
        fixturesUsed += 1;
      }
      const fixture = fixtures[meta.write ? current : current % fixtures.length];
      const request = buildRequest(args, fixture, current);
      const started = process.hrtime.bigint();
      try {
        const response = await fetch(request.url, {
          method: request.method,
          headers: request.headers,
          body: request.body,
        });
        const text = await response.text();
        const elapsedMs = Number(process.hrtime.bigint() - started) / 1e6;
        allSamples.push(elapsedMs);
        statusCounts[response.status] = (statusCounts[response.status] || 0) + 1;
        if (text.includes('40P01')) {
          deadlock += 1;
          unexpected += 1;
        } else if (response.status >= 500) {
          unexpected += 1;
        } else if (response.status === 409 || response.status === 422) {
          businessRejected += 1;
        } else if (response.status >= 200 && response.status < 300) {
          success2xx += 1;
          okSamples.push(elapsedMs);
        } else {
          unexpected += 1;
        }
      } catch (error) {
        const elapsedMs = Number(process.hrtime.bigint() - started) / 1e6;
        allSamples.push(elapsedMs);
        statusCounts.ERROR = (statusCounts.ERROR || 0) + 1;
        unexpected += 1;
        if (String(error).includes('40P01')) deadlock += 1;
      }
    }
  };

  const startedAt = Date.now();
  await Promise.all(Array.from({ length: args.concurrency }, () => worker()));
  const durationMs = Date.now() - startedAt;

  const total = allSamples.length;
  const errorRate = total === 0 ? 1 : unexpected / total;
  const successRate = total === 0 ? 0 : success2xx / total;
  const businessRejectRate = total === 0 ? 0 : businessRejected / total;
  const allStats = latencyStats(allSamples);
  const okStats = latencyStats(okSamples);
  const failReasons = [];
  if (total === 0) failReasons.push('没有发出任何请求');
  if (okStats.count === 0) failReasons.push('2xx 成功样本为 0');
  if (successRate < args.minSuccessRate) {
    failReasons.push(`成功率 ${(successRate * 100).toFixed(2)}% < ${(args.minSuccessRate * 100).toFixed(2)}%`);
  }
  if (businessRejectRate > args.maxBusinessRejectRate) {
    failReasons.push(
      `业务拒绝率 ${(businessRejectRate * 100).toFixed(2)}% > ${(args.maxBusinessRejectRate * 100).toFixed(2)}%`
    );
  }
  if (errorRate >= args.errorRateLimit) {
    failReasons.push(`非预期错误率 ${(errorRate * 100).toFixed(4)}% >= ${(args.errorRateLimit * 100).toFixed(2)}%`);
  }
  if (deadlock > 0) failReasons.push(`出现 ${deadlock} 次 40P01 死锁`);
  if (okStats.count > 0 && okStats.p95 > p95Limit) {
    failReasons.push(`2xx P95 ${okStats.p95}ms > ${p95Limit}ms`);
  }
  if (meta.write && fixturesExhausted) {
    failReasons.push(
      `写场景夹具耗尽（${fixturesUsed}/${fixtures.length}），需为该档准备足够独立夹具后再跑满 ${args.durationSeconds}s`
    );
  }
  const passed = failReasons.length === 0;

  const report = {
    scenario: args.scenario,
    write_scenario: meta.write,
    fixture_reuse: meta.write ? 'none (one-shot)' : 'cyclic',
    tier: args.tier,
    concurrency: args.concurrency,
    duration_seconds: args.durationSeconds,
    duration_ms: durationMs,
    fixtures_total: fixtures.length,
    fixtures_used: fixturesUsed,
    fixtures_exhausted: fixturesExhausted,
    total_requests: total,
    requests_per_second: durationMs === 0 ? 0 : Number((total / (durationMs / 1000)).toFixed(2)),
    success_2xx: success2xx,
    success_rate: Number(successRate.toFixed(6)),
    business_rejected_409_422: businessRejected,
    business_reject_rate: Number(businessRejectRate.toFixed(6)),
    unexpected_errors: unexpected,
    unexpected_error_rate: Number(errorRate.toFixed(6)),
    deadlock_40p01: deadlock,
    status_counts: statusCounts,
    latency_ms_2xx: okStats,
    latency_ms_all: allStats,
    thresholds: {
      p95_limit_ms_2xx: p95Limit,
      min_success_rate: args.minSuccessRate,
      max_business_reject_rate: args.maxBusinessRejectRate,
      error_rate_limit: args.errorRateLimit,
    },
    passed,
    fail_reasons: failReasons,
    generated_at: new Date().toISOString(),
  };

  if (args.report) {
    const reportPath = path.resolve(args.report);
    fs.mkdirSync(path.dirname(reportPath), { recursive: true });
    fs.writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`, 'utf8');
  }
  console.log(JSON.stringify(report, null, 2));
  if (!passed) process.exitCode = 1;
}

main().catch((error) => {
  console.error(`[m3_load] ${error.stack || error}`);
  process.exit(1);
});
