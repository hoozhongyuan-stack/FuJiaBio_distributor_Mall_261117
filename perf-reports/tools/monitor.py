#!/usr/bin/env python3
"""Samples app CPU/RSS, PostgreSQL connections and host load during a load run.

Connection string for read-only pg_stat_activity sampling is read from
MON_DATABASE_URL; no credentials are stored in this file.
"""

import argparse
import json
import os
import subprocess
import time
from pathlib import Path

CLK_TCK = os.sysconf(os.sysconf_names["SC_CLK_TCK"])


def read_proc(pid: int):
    stat = Path(f"/proc/{pid}/stat").read_text().split()
    utime = int(stat[13])
    stime = int(stat[14])
    threads = int(stat[19])
    rss_pages = int(stat[23])
    page_size = os.sysconf("SC_PAGE_SIZE")
    return {
        "cpu_ticks": utime + stime,
        "threads": threads,
        "rss_mb": round(rss_pages * page_size / (1024 * 1024), 1),
    }


def sample_db():
    url = os.environ.get("MON_DATABASE_URL")
    if not url:
        return None
    sql = (
        "SELECT COALESCE(json_agg(row_to_json(t)), '[]'::json) FROM ("
        "SELECT count(*) AS total, "
        "count(*) FILTER (WHERE state='active') AS active, "
        "count(*) FILTER (WHERE state='idle') AS idle, "
        "count(*) FILTER (WHERE state='idle in transaction') AS idle_in_tx, "
        "count(*) FILTER (WHERE wait_event_type='Lock') AS waiting_lock "
        "FROM pg_stat_activity WHERE datname=current_database()"
        ") t;"
    )
    proc = subprocess.run(
        ["psql", url, "-Atq", "-c", sql], text=True, capture_output=True, timeout=10
    )
    if proc.returncode != 0:
        return {"error": proc.stderr.strip()[:200]}
    try:
        rows = json.loads(proc.stdout.strip() or "[]")
        return rows[0] if rows else {}
    except Exception as exc:  # noqa: BLE001
        return {"error": str(exc)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--label", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--interval", type=float, default=3.0)
    parser.add_argument("--duration", type=float, default=0.0)
    parser.add_argument("--pid", type=int, default=0)
    args = parser.parse_args()

    pid = args.pid
    if not pid:
        proc = subprocess.run(["pgrep", "-x", "b2b-app"], text=True, capture_output=True)
        pids = [p for p in proc.stdout.split() if p.strip()]
        pid = int(pids[0]) if pids else 0

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    started = time.time()
    prev_ticks = None
    prev_ts = None
    with out.open("w", encoding="utf-8") as handle:
        while True:
            now = time.time()
            elapsed = now - started
            if args.duration and elapsed > args.duration:
                break
            record = {
                "ts": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now)),
                "elapsed_s": round(elapsed, 2),
                "label": args.label,
            }
            if pid and Path(f"/proc/{pid}/stat").exists():
                proc_stats = read_proc(pid)
                if prev_ticks is not None and now > prev_ts:
                    cpu_pct = (proc_stats["cpu_ticks"] - prev_ticks) / CLK_TCK / (now - prev_ts) * 100.0
                    record["app_cpu_pct"] = round(cpu_pct, 1)
                prev_ticks = proc_stats["cpu_ticks"]
                prev_ts = now
                record["app_rss_mb"] = proc_stats["rss_mb"]
                record["app_threads"] = proc_stats["threads"]
            db = sample_db()
            if db is not None:
                record["db"] = db
            try:
                load = Path("/proc/loadavg").read_text().split()
                record["load1"] = float(load[0])
                record["load5"] = float(load[1])
            except Exception:  # noqa: BLE001
                pass
            try:
                mem = {}
                for line in Path("/proc/meminfo").read_text().splitlines():
                    key, val = line.split(":", 1)
                    if key in ("MemTotal", "MemAvailable"):
                        mem[key] = int(val.strip().split()[0]) // 1024
                record["mem_available_mb"] = mem.get("MemAvailable")
            except Exception:  # noqa: BLE001
                pass
            handle.write(json.dumps(record, ensure_ascii=False) + "\n")
            handle.flush()
            time.sleep(args.interval)


if __name__ == "__main__":
    main()
