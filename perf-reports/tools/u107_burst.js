#!/usr/bin/env node
// U107 100-concurrent grab burst against the running rehearsal service.
// Keeps 2xx (single winner) latency and 409 queue latency strictly separate.
// Tokens/task numbers are read from a local metadata file outside the repo.

'use strict';

const fs = require('node:fs');

function parseArgs(argv) {
  const args = { meta: '/tmp/perf_seed_meta.json', out: '', baseUrl: 'http://127.0.0.1:8080', rounds: 3 };
  for (let i = 2; i < argv.length; i += 1) {
    const key = argv[i];
    const value = argv[i + 1];
    if (key === '--meta') { args.meta = value; i += 1; }
    else if (key === '--out') { args.out = value; i += 1; }
    else if (key === '--base-url') { args.baseUrl = value; i += 1; }
    else if (key === '--rounds') { args.rounds = Number(value); i += 1; }
    else throw new Error(`unknown arg: ${key}`);
  }
  return args;
}

function stats(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const pct = (ratio) => {
    if (sorted.length === 0) return 0;
    const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
    return Number(sorted[idx].toFixed(2));
  };
  return {
    count: sorted.length,
    p50: pct(0.5),
    p95: pct(0.95),
    p99: pct(0.99),
    max: sorted.length ? Number(sorted[sorted.length - 1].toFixed(2)) : 0,
    min: sorted.length ? Number(sorted[0].toFixed(2)) : 0,
  };
}

async function main() {
  const args = parseArgs(process.argv);
  const meta = JSON.parse(fs.readFileSync(args.meta, 'utf8'));
  const base = args.baseUrl.replace(/\/$/, '');
  const couriers = meta.u107_couriers;
  if (!Array.isArray(couriers) || couriers.length !== 100) {
    throw new Error('U107 requires exactly 100 courier tokens in metadata');
  }

  const runConcurrent = async (requests) => {
    const started = process.hrtime.bigint();
    const results = await Promise.all(
      requests.map(async (req) => {
        const t0 = process.hrtime.bigint();
        try {
          const response = await fetch(req.url, {
            method: req.method,
            headers: req.headers,
            body: req.body,
          });
          const text = await response.text();
          const elapsedMs = Number(process.hrtime.bigint() - t0) / 1e6;
          let body = null;
          try { body = JSON.parse(text); } catch { /* ignore */ }
          return { status: response.status, elapsedMs, body };
        } catch (error) {
          const elapsedMs = Number(process.hrtime.bigint() - t0) / 1e6;
          return { status: 'ERROR', elapsedMs, error: String(error) };
        }
      })
    );
    return { wallMs: Number(process.hrtime.bigint() - started) / 1e6, results };
  };

  const grabRequests = (taskNo, keyPrefix) =>
    couriers.map((c, idx) => ({
      url: `${base}/api/v1/delivery-tasks/${encodeURIComponent(taskNo)}/grab`,
      method: 'POST',
      headers: {
        authorization: `Bearer ${c.token}`,
        'idempotency-key': `perf-u107-${keyPrefix}-${idx}`,
        'content-type': 'application/json',
      },
      body: '{}',
    }));

  // Warm-up 1: 100 concurrent read-only pool queries (pool/runtime warm-up, not measured).
  const warmStart = Date.now();
  const warmPool = await runConcurrent(
    couriers.map((c) => ({
      url: `${base}/api/v1/delivery-tasks?scope=pool`,
      method: 'GET',
      headers: { authorization: `Bearer ${c.token}` },
      body: undefined,
    }))
  );
  const warmPoolStatuses = {};
  for (const r of warmPool.results) warmPoolStatuses[r.status] = (warmPoolStatuses[r.status] || 0) + 1;

  // Warm-up 2: 100 concurrent grab on a disposable task (not measured).
  const warmTask = meta.u107_warm.task_no;
  const warmGrab = await runConcurrent(grabRequests(warmTask, 'warm'));
  const warmGrabStatuses = {};
  for (const r of warmGrab.results) warmGrabStatuses[r.status] = (warmGrabStatuses[r.status] || 0) + 1;

  const rounds = [];
  const tasks = meta.u107_tasks.slice(0, args.rounds);
  for (const task of tasks) {
    const outcome = await runConcurrent(grabRequests(task.task_no, `r${task.round}`));
    const successLatencies = [];
    const conflictLatencies = [];
    const allLatencies = [];
    const statuses = {};
    const conflictBodyMissingFields = [];
    for (const r of outcome.results) {
      allLatencies.push(r.elapsedMs);
      statuses[r.status] = (statuses[r.status] || 0) + 1;
      if (r.status === 200) {
        successLatencies.push(r.elapsedMs);
      } else if (r.status === 409) {
        conflictLatencies.push(r.elapsedMs);
        if (!r.body || typeof r.body.current_status !== 'string' || !Array.isArray(r.body.allowed_actions)) {
          conflictBodyMissingFields.push(1);
        }
      }
    }
    const total = outcome.results.length;
    const successCount = successLatencies.length;
    const conflictCount = conflictLatencies.length;
    const unexpected = total - successCount - conflictCount;
    const successLatency = successCount === 1 ? Number(successLatencies[0].toFixed(2)) : null;
    const conflictStats = stats(conflictLatencies);
    const allStats = stats(allLatencies);
    const successWithin500 = successCount === 1 && successLatencies[0] <= 500;
    const conflictP95Within500 = conflictStats.p95 <= 500;
    rounds.push({
      round: task.round,
      task_no: task.task_no,
      concurrency: total,
      wall_ms: Number(outcome.wallMs.toFixed(2)),
      status_counts: statuses,
      success_count: successCount,
      conflict_count: conflictCount,
      unexpected_count: unexpected,
      success_request_latency_ms: successLatency,
      conflict_409_latency_ms: conflictStats,
      all_latency_ms: allStats,
      conflict_409_body_shape_ok: conflictBodyMissingFields.length === 0,
      gates: {
        single_success: successCount === 1,
        success_request_latency_le_500ms: successWithin500,
        conflict_409_p95_le_500ms: conflictP95Within500,
        unexpected_zero: unexpected === 0,
      },
      passed: successCount === 1 && successWithin500 && conflictP95Within500 && unexpected === 0,
    });
  }

  const report = {
    scenario: 'u107-concurrent-grab',
    note: '100 concurrent couriers grab the same task; 2xx (single winner) latency and 409 queue latency are reported separately; 409 is a business rejection, not a 2xx service latency sample.',
    base_url: base,
    generated_at: new Date().toISOString(),
    warmups: {
      pool_warmup_100: { status_counts: warmPoolStatuses, wall_ms: Number(warmPool.wallMs.toFixed(2)) },
      grab_warmup_100: {
        task_no: warmTask,
        status_counts: warmGrabStatuses,
        wall_ms: Number(warmGrab.wallMs.toFixed(2)),
      },
    },
    measured_rounds: rounds,
    passed: rounds.every((r) => r.passed),
    elapsed_ms: Date.now() - warmStart,
  };
  const text = `${JSON.stringify(report, null, 2)}\n`;
  if (args.out) {
    fs.mkdirSync(require('node:path').dirname(args.out), { recursive: true });
    fs.writeFileSync(args.out, text, 'utf8');
  }
  console.log(text);
}

main().catch((error) => {
  console.error(`[u107_burst] ${error.stack || error}`);
  process.exit(1);
});
