#!/usr/bin/env python3
"""Aggregates M3 §5.10 rehearsal run reports and monitoring logs into
perf-reports/summary.json and perf-reports/summary.md.

Reads only files already produced under perf-reports/; contains no credentials.
"""

import json
import os
import re
from datetime import datetime, timedelta, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUNS = ROOT / "runs"
RAW = ROOT / "raw"

SCENARIO_ORDER = ["print-view", "outbound", "grab", "sign", "batch-print"]


def load_json(path: Path):
    if not path.exists():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def parse_ts(text: str) -> datetime:
    return datetime.fromisoformat(text.replace("Z", "+00:00")).astimezone(timezone.utc)


def monitor_summary(path: Path, start: datetime | None = None, end: datetime | None = None):
    if not path.exists():
        return None
    records = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        rec = json.loads(line)
        ts = parse_ts(rec["ts"])
        if start and ts < start:
            continue
        if end and ts > end:
            continue
        records.append(rec)
    if not records:
        return {"samples": 0}

    cpu = [r["app_cpu_pct"] for r in records if "app_cpu_pct" in r]
    rss = [r["app_rss_mb"] for r in records if "app_rss_mb" in r]
    load1 = [r["load1"] for r in records if "load1" in r]
    mem = [r["mem_available_mb"] for r in records if "mem_available_mb" in r]

    def db_vals(key):
        out = []
        for r in records:
            db = r.get("db")
            if isinstance(db, dict) and isinstance(db.get(key), (int, float)):
                out.append(db[key])
        return out

    total = db_vals("total")
    active = db_vals("active")
    idle = db_vals("idle")
    idle_tx = db_vals("idle_in_tx")
    waiting = db_vals("waiting_lock")

    def avg(values):
        return round(sum(values) / len(values), 2) if values else None

    return {
        "samples": len(records),
        "first_ts": records[0]["ts"],
        "last_ts": records[-1]["ts"],
        "app_cpu_pct_one_core_100": {"avg": avg(cpu), "max": max(cpu) if cpu else None},
        "app_rss_mb": {"max": max(rss) if rss else None, "last": rss[-1] if rss else None},
        "db_connections_total": {
            "max": max(total) if total else None,
            "avg": avg(total),
            "note": "includes the monitor's own psql connection; app pool max is 24",
        },
        "db_active": {"max": max(active) if active else None, "avg": avg(active)},
        "db_idle": {"max": max(idle) if idle else None, "avg": avg(idle)},
        "db_idle_in_transaction": {"max": max(idle_tx) if idle_tx else None, "avg": avg(idle_tx)},
        "db_waiting_lock": {"max": max(waiting) if waiting else None, "avg": avg(waiting)},
        "host_load1": {"max": max(load1) if load1 else None, "avg": avg(load1)},
        "host_mem_available_mb_min": min(mem) if mem else None,
    }


def compact_report(report: dict, report_path: str) -> dict:
    return {
        "report_path": report_path,
        "scenario": report.get("scenario"),
        "write_scenario": report.get("write_scenario"),
        "fixture_reuse": report.get("fixture_reuse"),
        "tier": report.get("tier"),
        "concurrency": report.get("concurrency"),
        "duration_seconds_requested": report.get("duration_seconds"),
        "duration_ms_actual": report.get("duration_ms"),
        "fixtures_total": report.get("fixtures_total"),
        "fixtures_used": report.get("fixtures_used"),
        "fixtures_exhausted": report.get("fixtures_exhausted"),
        "total_requests": report.get("total_requests"),
        "requests_per_second": report.get("requests_per_second"),
        "success_2xx": report.get("success_2xx"),
        "success_rate": report.get("success_rate"),
        "business_rejected_409_422": report.get("business_rejected_409_422"),
        "business_reject_rate": report.get("business_reject_rate"),
        "unexpected_errors": report.get("unexpected_errors"),
        "unexpected_error_rate": report.get("unexpected_error_rate"),
        "deadlock_40p01": report.get("deadlock_40p01"),
        "status_counts": report.get("status_counts"),
        "latency_ms_2xx": report.get("latency_ms_2xx"),
        "latency_ms_all": report.get("latency_ms_all"),
        "thresholds": report.get("thresholds"),
        "passed": report.get("passed"),
        "fail_reasons": report.get("fail_reasons"),
        "generated_at": report.get("generated_at"),
    }


def main():
    manifest = load_json(RAW / "fixtures-manifest.json")
    attempts = []
    for path in sorted(RUNS.glob("*.attempt*.json")):
        rep = load_json(path)
        attempts.append(
            {
                "file": str(path.relative_to(ROOT)),
                "scenario": rep.get("scenario"),
                "tier": rep.get("tier"),
                "status_counts": rep.get("status_counts"),
                "total_requests": rep.get("total_requests"),
                "fail_reasons": rep.get("fail_reasons"),
                "note": (
                    "同 actor 跨档复用幂等键 perf-grab/perf-sign-<seq> 导致 409 IDEMPOTENCY_KEY_REUSED；改用每档独立配送员 actor 后重跑"
                    if "key-collision" in path.name
                    else "签收任务仍绑定原配送员、请求 token 为另一配送员导致 403 非责任人；将对应档任务改绑到匹配 actor 后重跑（不改生产代码）"
                ),
            }
        )

    # ---- print-view full 15 min ----
    pv_dir = ROOT / "print-view-15m"
    pv_tiers_summary = load_json(pv_dir / "summary.json")
    pv_results = []
    for tier in [50, 100, 200]:
        path = pv_dir / f"print-view-{tier}.json"
        rep = load_json(path)
        if not rep:
            continue
        end = parse_ts(rep["generated_at"])
        start = end - timedelta(milliseconds=rep.get("duration_ms", 0)) - timedelta(seconds=1)
        end_window = end + timedelta(seconds=1)
        item = compact_report(rep, str(path.relative_to(ROOT)))
        item["monitor"] = monitor_summary(RAW / "monitor-print-view-15m.jsonl", start, end_window)
        pv_results.append(item)

    # ---- write smokes ----
    smoke_results = []
    for scenario in ["outbound", "grab", "sign", "batch-print"]:
        for tier in [50, 100, 200]:
            path = RUNS / f"{scenario}-{tier}.json"
            rep = load_json(path)
            if not rep:
                continue
            item = compact_report(rep, str(path.relative_to(ROOT)))
            item["run_type"] = "smoke_limited_not_full_15min"
            item["monitor"] = monitor_summary(RAW / f"monitor-{scenario}-{tier}.jsonl")
            smoke_results.append(item)

    # ---- U107 ----
    u107 = load_json(RUNS / "u107-100.json")

    write_passed = all(r["passed"] for r in smoke_results) if smoke_results else False
    pv_passed = bool(pv_tiers_summary and pv_tiers_summary.get("passed"))

    summary = {
        "meta": {
            "generated_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "baseline_commit": "e25103e2a58aa286c9bec12e425b41b39a744f5a",
            "baseline_ref": "main@e25103e",
            "environment": {
                "kind": "local rehearsal only (loopback, fresh database; not production, not test3, no real payment, no real customer data)",
                "database": "PostgreSQL 17.12 local cluster",
                "service_binary": "target/debug/b2b-app (development profile)",
                "db_max_connections": 24,
                "host_cpu_count": os.cpu_count(),
                "host_memory_note": "9.8 GiB total, ~8.5 GiB available during runs",
                "load_generator": "Node.js v22.23.4 single process on the same host",
                "fixture_manifest": "perf-reports/raw/fixtures-manifest.json",
                "thresholds_modified": False,
            },
        },
        "overall": {
            "full_section_5_10_matrix_15min_3tiers_completed": False,
            "b1_closed": False,
            "print_view_full_15m_passed": pv_passed,
            "write_smoke_all_passed": write_passed,
            "u107_100_grab_passed": bool(u107 and u107.get("passed")),
            "conclusion": (
                "未完成 §5.10 全量分档压测，B1 仍为未闭环上线前门禁。"
                "只读 print-view 完成 50/100/200×15min 三档实测；写场景受一次性夹具量与单机 225 分钟全矩阵时长限制，"
                "仅执行短时烟测并如实记录失败（含夹具耗尽、batch-print 连接池饥饿、outbound 200 并发 P95 超阈）。"
                "U107 100 并发抢单单列数据达标。"
            ),
        },
        "print_view_full_15m": {
            "description": "Read-only print-view via official scripts/perf/m3_tiers.js, 50/100/200 concurrency × 900s each, cyclic fixtures.",
            "m3_tiers_summary_json": str((pv_dir / "summary.json").relative_to(ROOT)) if (pv_dir / "summary.json").exists() else None,
            "m3_tiers_summary_md": str((pv_dir / "summary.md").relative_to(ROOT)) if (pv_dir / "summary.md").exists() else None,
            "raw_log": "perf-reports/raw/print-view-15m.log",
            "monitor_log": "perf-reports/raw/monitor-print-view-15m.jsonl",
            "passed": pv_passed,
            "results": pv_results,
        },
        "write_smoke_limited": {
            "description": "Short write-scenario smoke runs (requested 30s, fixtures one-shot per tier). NOT full 15-minute tier evidence and NOT a capacity pass.",
            "note": "每档独立夹具前缀；耗尽即失败并如实保留。实际运行时间随夹具耗尽提前结束。",
            "raw_commands_log": "perf-reports/raw/write-smoke.log",
            "all_passed": write_passed,
            "results": smoke_results,
        },
        "u107_100_concurrent_grab": u107,
        "preserved_harness_attempts": attempts,
        "gaps": [
            "§5.10 写场景 outbound/grab/sign/batch-print 未完成 50/100/200×15min；仅短时烟测，不能作为容量结论。",
            "单机 5 vCPU 上同一主机同时运行 Node 压测器、Rust 服务与 PostgreSQL，且压测器单进程吞吐约 1.4k rps，不能代表独立压测机/预发拓扑。",
            "写场景一次性夹具需求：按实测吞吐估计 15 分钟需每档数十万至百万级独立订单/任务/送货单，本次演练库仅准备 2000/2000/1500/100 每档并很快耗尽。",
            "test3 演练环境入口与凭据未在本任务环境中提供；未部署生产、未接真钱、未使用真实客户数据。",
            "batch-print 在 50/100/200 并发下出现 500（sqlx pool_timed_out 3s）与 P95 >3s：观测到 24 个应用连接处于 idle in transaction，batch 外层幂等占位事务与内层 batch_one 事务同时占用连接，形成连接池饥饿；属于生产实现/容量风险，本次未改生产代码。",
            "outbound 200 并发短测 2xx P95 1164.37ms > 800ms，且监控显示 stock_balances 单行锁等待（waiting_lock 峰值 23）；同仓同 SKU 串行化是容量风险，需部署环境全量复测确认。",
            "无真实独立压测客户端与外部监控/APM；CPU/内存为 /proc 采样、DB 连接为 pg_stat_activity 采样（含监控自身 1 条连接）。",
        ],
    }

    (ROOT / "summary.json").write_text(
        json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )

    def fmt(v):
        if v is None:
            return "-"
        if isinstance(v, float):
            return f"{v:.4f}" if 0 < abs(v) < 1 else f"{v:.2f}"
        return str(v)

    lines = [
        "# M3 §5.10 分档压测汇总（本地演练，2026-12-22）",
        "",
        f"- 基线：`main@e25103e`（本地回环演练环境，未部署生产）",
        f"- 生成时间：{summary['meta']['generated_at']}",
        f"- 结论：**{summary['overall']['conclusion']}**",
        f"- 阈值是否调整：否；失败样本是否删除：否",
        "",
        "## 1. 只读 print-view：50/100/200 × 15 分钟（正式 15 分钟档）",
        "",
        "| 并发 | 实际时长(s) | 样本数 | 2xx | 2xx P95(ms) | 全部 P95(ms) | 成功率 | 业务拒绝率 | 非预期错误率 | 40P01 | 结果 |",
        "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
    ]
    for r in pv_results:
        lines.append(
            "| {tier} | {dur:.1f} | {n} | {ok} | {p95} | {p95all} | {sr} | {br} | {er} | {dl} | {res} |".format(
                tier=r["concurrency"],
                dur=(r["duration_ms_actual"] or 0) / 1000,
                n=r["total_requests"],
                ok=r["success_2xx"],
                p95=fmt(r["latency_ms_2xx"]["p95"]),
                p95all=fmt(r["latency_ms_all"]["p95"]),
                sr=fmt(r["success_rate"]),
                br=fmt(r["business_reject_rate"]),
                er=fmt(r["unexpected_error_rate"]),
                dl=r["deadlock_40p01"],
                res="通过" if r["passed"] else "失败",
            )
        )
    lines += [
        "",
        "## 2. 写场景短时烟测（非 15 分钟全量，不作容量达标结论）",
        "",
        "| 场景 | 并发 | 实际时长(s) | 样本数 | 2xx | 2xx P95(ms) | 全部 P95(ms) | 成功率 | 业务拒绝率 | 非预期错误率 | 40P01 | 夹具耗尽 | 结果/原因 |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---|",
    ]
    for r in smoke_results:
        lines.append(
            "| {sc} | {tier} | {dur:.1f} | {n} | {ok} | {p95} | {p95all} | {sr} | {br} | {er} | {dl} | {ex} | {res} |".format(
                sc=r["scenario"],
                tier=r["concurrency"],
                dur=(r["duration_ms_actual"] or 0) / 1000,
                n=r["total_requests"],
                ok=r["success_2xx"],
                p95=fmt(r["latency_ms_2xx"]["p95"]),
                p95all=fmt(r["latency_ms_all"]["p95"]),
                sr=fmt(r["success_rate"]),
                br=fmt(r["business_reject_rate"]),
                er=fmt(r["unexpected_error_rate"]),
                dl=r["deadlock_40p01"],
                ex="是" if r["fixtures_exhausted"] else "否",
                res=("通过" if r["passed"] else "失败：" + "; ".join(r["fail_reasons"] or [])),
            )
        )
    lines += [
        "",
        "## 3. U107：100 并发抢单（成功请求耗时与 409 排队分开）",
        "",
        "| 轮次 | 并发 | 状态码 | 成功请求耗时(ms) | 409 排队 P95(ms) | 409 排队 P99(ms) | 全部 P95(ms) | 结果 |",
        "|---:|---:|---|---:|---:|---:|---:|---|",
    ]
    if u107:
        for r in u107.get("measured_rounds", []):
            lines.append(
                f"| {r['round']} | {r['concurrency']} | {r['status_counts']} | {r['success_request_latency_ms']} | {r['conflict_409_latency_ms']['p95']} | {r['conflict_409_latency_ms']['p99']} | {r['all_latency_ms']['p95']} | {'通过' if r['passed'] else '失败'} |"
            )
    lines += [
        "",
        "## 4. 资源与连接（监控采样摘要）",
        "",
        "| 运行 | app CPU 均值/峰值(%单核) | RSS 峰值(MB) | DB 连接总数峰值 | DB active 峰值 | DB idle in tx 峰值 | DB 等锁峰值 |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for r in pv_results:
        m = r.get("monitor") or {}
        cpu = (m.get("app_cpu_pct_one_core_100") or {})
        lines.append(
            f"| print-view-{r['concurrency']} (15m) | {fmt(cpu.get('avg'))}/{fmt(cpu.get('max'))} | {fmt((m.get('app_rss_mb') or {}).get('max'))} | {fmt((m.get('db_connections_total') or {}).get('max'))} | {fmt((m.get('db_active') or {}).get('max'))} | {fmt((m.get('db_idle_in_transaction') or {}).get('max'))} | {fmt((m.get('db_waiting_lock') or {}).get('max'))} |"
        )
    for r in smoke_results:
        m = r.get("monitor") or {}
        cpu = (m.get("app_cpu_pct_one_core_100") or {})
        lines.append(
            f"| {r['scenario']}-{r['concurrency']} (smoke) | {fmt(cpu.get('avg'))}/{fmt(cpu.get('max'))} | {fmt((m.get('app_rss_mb') or {}).get('max'))} | {fmt((m.get('db_connections_total') or {}).get('max'))} | {fmt((m.get('db_active') or {}).get('max'))} | {fmt((m.get('db_idle_in_transaction') or {}).get('max'))} | {fmt((m.get('db_waiting_lock') or {}).get('max'))} |"
        )
    lines += [
        "",
        "## 5. 缺口与复现下一步",
        "",
        *[f"- {g}" for g in summary["gaps"]],
        "",
        "原始日志：`perf-reports/raw/`；分档报告：`perf-reports/print-view-15m/`、`perf-reports/runs/`。",
        "",
    ]
    (ROOT / "summary.md").write_text("\n".join(lines), encoding="utf-8")
    print("wrote summary.json and summary.md")


if __name__ == "__main__":
    main()
