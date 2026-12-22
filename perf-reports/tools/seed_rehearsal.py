#!/usr/bin/env python3
"""Seeds an isolated local rehearsal database for M3 §5.10 load testing.

No credentials are embedded: the migrator connection string is read from
SEED_DATABASE_URL. Fixture JSON (which contains ephemeral local session tokens)
is written outside the repository; only a sanitized manifest is written to the
workspace.
"""

import argparse
import hashlib
import json
import os
import secrets
import subprocess
import sys
import time
from pathlib import Path

from argon2 import PasswordHasher

TAG = "PF1222"
STAFF_LOGIN = "pf_rehearsal_staff"
STAFF_PASSWORD = os.environ.get("SEED_STAFF_PASSWORD") or secrets.token_urlsafe(24)


def psql(sql: str) -> str:
    url = os.environ.get("SEED_DATABASE_URL")
    if not url:
        raise SystemExit("SEED_DATABASE_URL is required")
    proc = subprocess.run(
        ["psql", url, "-v", "ON_ERROR_STOP=1", "-Atq", "-c", sql],
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise SystemExit(f"psql failed: {proc.stderr.strip()}")
    return proc.stdout.strip()


def scalar(sql: str) -> str:
    out = psql(sql)
    if not out:
        raise SystemExit(f"expected a value from: {sql[:120]}")
    return out.splitlines()[-1]


def insert_returning_id(sql: str) -> int:
    return int(scalar(sql))


def build_courier_sql(code: str, openid: str, name: str, phone: str, token: str) -> str:
    token_hash = hashlib.sha256(token.encode()).hexdigest()
    return f"""
WITH u AS (
  INSERT INTO users (openid, phone) VALUES ('{openid}', '{phone}') RETURNING id
), idn AS (
  INSERT INTO identities (user_id, kind, code)
  SELECT u.id, 'courier', '{code}' FROM u RETURNING id, user_id
), c AS (
  INSERT INTO couriers (identity_id, name, phone)
  SELECT idn.id, '{name}', '{phone}' FROM idn
)
INSERT INTO sessions (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
SELECT idn.user_id, decode('{token_hash}', 'hex'), 'mini', idn.id, 1, now() + interval '1 day'
FROM idn;
"""


def seed(args: argparse.Namespace) -> None:
    meta_path = Path(args.meta)
    fixtures_path = Path(args.fixtures)
    manifest_path = Path(args.manifest)
    t0 = time.time()

    # ---- base catalog / customer / staff / courier -------------------------
    wh_id = insert_returning_id(
        f"INSERT INTO warehouses (code, name, is_default) VALUES ('PFWH{TAG}', 'M3压测演练仓', false) RETURNING id"
    )
    cat_id = insert_returning_id(
        f"INSERT INTO categories (name) VALUES ('PF分类{TAG}') RETURNING id"
    )
    prod_id = insert_returning_id(
        f"INSERT INTO products (code, name, category_id, status) VALUES ('PFPROD{TAG}', 'M3啤酒 330ml', {cat_id}, 'on') RETURNING id"
    )
    sku_id = insert_returning_id(
        f"INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status) VALUES ({prod_id}, 'PFSKU{TAG}', '330ml×12', '瓶', 0.5, 'on') RETURNING id"
    )
    unit_id = insert_returning_id(
        f"INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent) VALUES ({sku_id}, '箱', 12, 4800) RETURNING id"
    )
    psql(
        f"""
        INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
        VALUES ({wh_id}, {sku_id}, 5000000, 0, 16250000);
        INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
        VALUES ({wh_id}, {sku_id}, 'opening', 5000000, 16250000, 'opening_import_row_seed');
        """
    )

    cust_user_id = insert_returning_id(
        f"INSERT INTO users (openid, phone) VALUES ('pf_rehearsal_customer_{TAG}', '13300001222') RETURNING id"
    )
    cust_identity_id = insert_returning_id(
        f"INSERT INTO identities (user_id, kind, code) VALUES ({cust_user_id}, 'customer', 'PFCUST{TAG}') RETURNING id"
    )
    cust_id = insert_returning_id(
        f"INSERT INTO customers (identity_id, company_name, phone, status, approved_at) VALUES ({cust_identity_id}, 'PF演练客户{TAG}', '13300001222', 'approved', now()) RETURNING id"
    )

    group_id = insert_returning_id(
        f"""
        INSERT INTO permission_groups
          (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost)
        VALUES ('PF-perf-group-{TAG}', true, '{{}}', 'all', 'all',
          ARRAY['print.execute','order.edit','order.view','outbound.confirm',
                'delivery.manage','collection.confirm','receipt.confirm','cost.view'], true)
        RETURNING id
        """
    )
    staff_pw_hash = PasswordHasher().hash(STAFF_PASSWORD).replace("'", "''")
    staff_user_id = insert_returning_id(
        f"INSERT INTO users (openid) VALUES ('pf_rehearsal_staff_{TAG}') RETURNING id"
    )
    staff_identity_id = insert_returning_id(
        f"INSERT INTO identities (user_id, kind, code) VALUES ({staff_user_id}, 'staff', 'PFSTAFF{TAG}') RETURNING id"
    )
    psql(
        f"""
        INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
        VALUES ({staff_identity_id}, '{STAFF_LOGIN}', '{staff_pw_hash}', {group_id});
        """
    )

    main_courier_token = secrets.token_hex(32)
    main_courier_code = f"PFCOURIER{TAG}"
    psql(build_courier_sql(main_courier_code, f"pf_rehearsal_courier_{TAG}", "演练配送员", "13200001222", main_courier_token))
    main_courier_id = int(
        scalar(
            f"SELECT id FROM couriers WHERE identity_id = (SELECT id FROM identities WHERE code = '{main_courier_code}')"
        )
    )

    # ---- shared SQL helpers -------------------------------------------------
    def order_insert_sql(order_no: str, status: str, quote_var: str = "q_id", order_var: str = "o_id") -> str:
        return ""

    def seed_outbound_tier(tier: int, count: int) -> list[dict]:
        prefix = f"XS2026PFO{TAG}{tier}"
        block = f"""
DO $do$
DECLARE
  i int;
  q_id bigint;
  o_id bigint;
  order_no text;
BEGIN
  FOR i IN 1..{count} LOOP
    order_no := '{prefix}' || lpad(i::text, 5, '0');
    INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
    VALUES ({cust_id}, 'self', {wh_id}, 48000, 48000, now() + interval '1 day') RETURNING id INTO q_id;
    INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                        payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                        receiver, receiver_phone, receiver_address)
    VALUES (order_no, q_id, {cust_id}, {cust_user_id}, 'self', {wh_id}, 'cod', 'pending_outbound',
            48000, 48000, 0, '客户甲收货人', '13900004444', '深圳市南山区演练路 44 号')
    RETURNING id INTO o_id;
    INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                             factor_to_base, qty, base_qty, unit_price_cent, price_source,
                             line_amount_cent, net_amount_cent, delivery_fee_cent)
    VALUES (o_id, {sku_id}, {unit_id}, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
            4800, 'base', 48000, 48000, 300);
    UPDATE stock_balances SET reserved = reserved + 120 WHERE warehouse_id = {wh_id} AND sku_id = {sku_id};
    INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
    VALUES ({wh_id}, {sku_id}, 'reserve', 0, 120, 'order', o_id);
    INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
    VALUES (o_id, {wh_id}, {sku_id}, 120, 'active');
  END LOOP;
END $do$;
        """
        psql(block)
        return [
            {"order_no": f"{prefix}{i:05d}", "key_prefix": f"perf-out-{TAG}-{tier}-{i}"}
            for i in range(1, count + 1)
        ]

    def seed_grab_tier(tier: int, count: int) -> list[dict]:
        oprefix = f"XS2026PFG{TAG}{tier}"
        tprefix = f"PS2026PFG{TAG}{tier}"
        block = f"""
DO $do$
DECLARE
  i int;
  q_id bigint;
  o_id bigint;
  order_no text;
  task_no text;
BEGIN
  FOR i IN 1..{count} LOOP
    order_no := '{oprefix}' || lpad(i::text, 5, '0');
    task_no := '{tprefix}' || lpad(i::text, 5, '0');
    INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
    VALUES ({cust_id}, 'self', {wh_id}, 48000, 48000, now() + interval '1 day') RETURNING id INTO q_id;
    INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                        payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                        receiver, receiver_phone, receiver_address)
    VALUES (order_no, q_id, {cust_id}, {cust_user_id}, 'self', {wh_id}, 'cod', 'pending_grab',
            48000, 48000, 0, '客户甲收货人', '13900004444', '深圳市南山区演练路 44 号')
    RETURNING id INTO o_id;
    INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                             factor_to_base, qty, base_qty, unit_price_cent, price_source,
                             line_amount_cent, net_amount_cent, delivery_fee_cent)
    VALUES (o_id, {sku_id}, {unit_id}, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
            4800, 'base', 48000, 48000, 300);
    INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, grab_published_at)
    VALUES (task_no, o_id, {wh_id}, 'pending_grab', NULL, now());
  END LOOP;
END $do$;
        """
        psql(block)
        return [{"task_no": f"{tprefix}{i:05d}"} for i in range(1, count + 1)]

    def seed_sign_tier(tier: int, count: int) -> list[dict]:
        oprefix = f"XS2026PFS{TAG}{tier}"
        tprefix = f"PS2026PFS{TAG}{tier}"
        block = f"""
DO $do$
DECLARE
  i int;
  q_id bigint;
  o_id bigint;
  item_id bigint;
  order_no text;
  task_no text;
BEGIN
  FOR i IN 1..{count} LOOP
    order_no := '{oprefix}' || lpad(i::text, 5, '0');
    task_no := '{tprefix}' || lpad(i::text, 5, '0');
    INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
    VALUES ({cust_id}, 'self', {wh_id}, 48000, 48000, now() + interval '1 day') RETURNING id INTO q_id;
    INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                        payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                        receiver, receiver_phone, receiver_address)
    VALUES (order_no, q_id, {cust_id}, {cust_user_id}, 'self', {wh_id}, 'cod', 'delivering',
            48000, 48000, 0, '客户甲收货人', '13900004444', '深圳市南山区演练路 44 号')
    RETURNING id INTO o_id;
    INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                             factor_to_base, qty, base_qty, unit_price_cent, price_source,
                             line_amount_cent, net_amount_cent, delivery_fee_cent)
    VALUES (o_id, {sku_id}, {unit_id}, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
            4800, 'base', 48000, 48000, 300) RETURNING id INTO item_id;
    INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id,
                                grab_published_at, started_at)
    VALUES (task_no, o_id, {wh_id}, 'delivering', {main_courier_id}, now(), now());
  END LOOP;
END $do$;
        """
        psql(block)
        rows = psql(
            f"""
            SELECT t.task_no || '|' || oi.id
            FROM delivery_tasks t
            JOIN orders o ON o.id = t.order_id
            JOIN order_items oi ON oi.order_id = o.id
            WHERE t.task_no LIKE '{tprefix}%'
            ORDER BY t.task_no
            """
        ).splitlines()
        mapping = {}
        for row in rows:
            task_no, item_id = row.split("|")
            mapping[task_no] = int(item_id)
        out = []
        for i in range(1, count + 1):
            task_no = f"{tprefix}{i:05d}"
            out.append(
                {
                    "task_no": task_no,
                    "body": {
                        "signer_name": "客户甲收货人",
                        "items": [{"order_item_id": mapping[task_no], "qty_received": 10}],
                        "recovery_items": [],
                        "actual_collected_cent": 48000,
                        "pay_channel": "cash",
                    },
                }
            )
        return out

    def seed_pending_print_orders(prefix: str, count: int) -> list[str]:
        block = f"""
DO $do$
DECLARE
  i int;
  q_id bigint;
  o_id bigint;
  order_no text;
BEGIN
  FOR i IN 1..{count} LOOP
    order_no := '{prefix}' || lpad(i::text, 5, '0');
    INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
    VALUES ({cust_id}, 'self', {wh_id}, 48000, 48000, now() + interval '1 day') RETURNING id INTO q_id;
    INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                        payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                        receiver, receiver_phone, receiver_address)
    VALUES (order_no, q_id, {cust_id}, {cust_user_id}, 'self', {wh_id}, 'cod', 'pending_print',
            48000, 48000, 0, '客户甲收货人', '13900004444', '深圳市南山区演练路 44 号')
    RETURNING id INTO o_id;
    INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                             factor_to_base, qty, base_qty, unit_price_cent, price_source,
                             line_amount_cent, net_amount_cent, delivery_fee_cent)
    VALUES (o_id, {sku_id}, {unit_id}, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
            4800, 'base', 48000, 48000, 300);
  END LOOP;
END $do$;
        """
        psql(block)
        return [f"{prefix}{i:05d}" for i in range(1, count + 1)]

    # ---- fixtures -----------------------------------------------------------
    fixtures = {}
    manifest = {
        "tag": TAG,
        "warehouse_id": wh_id,
        "sku_id": sku_id,
        "sku_unit_id": unit_id,
        "customer_id": cust_id,
        "staff_login_name": STAFF_LOGIN,
        "courier_count_for_u107": 100,
        "tiers": args.tiers,
        "counts": {},
        "disjoint_prefixes": [
            "XS2026PFP" + TAG,
            "XS2026PFO" + TAG,
            "XS2026PFG" + TAG,
            "XS2026PFS" + TAG,
            "XS2026PFB" + TAG,
            "XS2026PFU" + TAG,
        ],
    }

    print_view_orders = seed_pending_print_orders(f"XS2026PFP{TAG}", 4)
    fixtures["print-view"] = [{"order_no": no} for no in print_view_orders]
    manifest["counts"]["print-view"] = len(print_view_orders)

    fixtures["outbound"] = {}
    fixtures["grab"] = {}
    fixtures["sign"] = {}
    fixtures["batch-print"] = {}
    manifest["counts"]["outbound"] = {}
    manifest["counts"]["grab"] = {}
    manifest["counts"]["sign"] = {}
    manifest["counts"]["batch-print"] = {}

    for tier in args.tiers:
        fixtures["outbound"][str(tier)] = seed_outbound_tier(tier, args.outbound)
        fixtures["grab"][str(tier)] = seed_grab_tier(tier, args.grab)
        fixtures["sign"][str(tier)] = seed_sign_tier(tier, args.sign)
        batch_orders = seed_pending_print_orders(f"XS2026PFB{TAG}{tier}", args.batch)
        fixtures["batch-print"][str(tier)] = [
            {"order_nos": [no], "key_prefix": f"perf-batch-{TAG}-{tier}-{idx}"}
            for idx, no in enumerate(batch_orders, start=1)
        ]
        manifest["counts"]["outbound"][str(tier)] = args.outbound
        manifest["counts"]["grab"][str(tier)] = args.grab
        manifest["counts"]["sign"][str(tier)] = args.sign
        manifest["counts"]["batch-print"][str(tier)] = args.batch

    # ---- U107: 100 distinct couriers and fresh pending_grab tasks ----------
    u107_couriers = []
    courier_sql = []
    for i in range(1, args.u107_couriers + 1):
        token = secrets.token_hex(32)
        code = f"PFU{TAG}{i:03d}"
        courier_sql.append(
            build_courier_sql(code, f"pf_u107_{TAG}_{i:03d}", f"U107配送员{i:03d}", f"132000{i:05d}", token)
        )
        u107_couriers.append({"index": i, "token": token, "code": code})
    psql("\n".join(courier_sql))

    def seed_u107_task(order_no: str, task_no: str) -> None:
        psql(
            f"""
DO $do$
DECLARE
  q_id bigint;
  o_id bigint;
BEGIN
  INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
  VALUES ({cust_id}, 'self', {wh_id}, 48000, 48000, now() + interval '1 day') RETURNING id INTO q_id;
  INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                      payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                      receiver, receiver_phone, receiver_address)
  VALUES ('{order_no}', q_id, {cust_id}, {cust_user_id}, 'self', {wh_id}, 'cod', 'pending_grab',
          48000, 48000, 0, '客户甲收货人', '13900004444', '深圳市南山区演练路 44 号')
  RETURNING id INTO o_id;
  INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                           factor_to_base, qty, base_qty, unit_price_cent, price_source,
                           line_amount_cent, net_amount_cent, delivery_fee_cent)
  VALUES (o_id, {sku_id}, {unit_id}, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
          4800, 'base', 48000, 48000, 300);
  INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, grab_published_at)
  VALUES ('{task_no}', o_id, {wh_id}, 'pending_grab', NULL, now());
END $do$;
            """
        )

    warm_task_no = f"PS2026PFUW{TAG}"
    warm_order_no = f"XS2026PFUW{TAG}"
    seed_u107_task(warm_order_no, warm_task_no)
    u107_tasks = []
    for r in range(1, args.u107_rounds + 1):
        task_no = f"PS2026PFU{TAG}{r}"
        order_no = f"XS2026PFU{TAG}{r}"
        seed_u107_task(order_no, task_no)
        u107_tasks.append({"round": r, "task_no": task_no, "order_no": order_no})

    # ---- outputs ------------------------------------------------------------
    meta = {
        "tag": TAG,
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "staff_login_name": STAFF_LOGIN,
        "staff_password": STAFF_PASSWORD,
        "main_courier_token": main_courier_token,
        "main_courier_id": main_courier_id,
        "u107_couriers": u107_couriers,
        "u107_warm": {"task_no": warm_task_no, "order_no": warm_order_no},
        "u107_tasks": u107_tasks,
        "print_view_orders": print_view_orders,
        "batch_orders": {
            str(tier): [f["order_nos"][0] for f in fixtures["batch-print"][str(tier)]]
            for tier in args.tiers
        },
        "base": {
            "warehouse_id": wh_id,
            "sku_id": sku_id,
            "sku_unit_id": unit_id,
            "customer_id": cust_id,
            "customer_user_id": cust_user_id,
            "staff_identity_id": staff_identity_id,
        },
    }
    fixtures_path.parent.mkdir(parents=True, exist_ok=True)
    meta_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    fixtures_path.write_text(json.dumps(fixtures, ensure_ascii=False), encoding="utf-8")
    os.chmod(fixtures_path, 0o600)
    meta_path.write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
    os.chmod(meta_path, 0o600)
    manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(
        json.dumps(
            {
                "seeded": True,
                "elapsed_seconds": round(time.time() - t0, 2),
                "fixtures_path": str(fixtures_path),
                "meta_path": str(meta_path),
                "manifest_path": str(manifest_path),
                "counts": manifest["counts"],
            },
            ensure_ascii=False,
        )
    )


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--fixtures", default="/tmp/m3_fixtures.json")
    parser.add_argument("--meta", default="/tmp/perf_seed_meta.json")
    parser.add_argument(
        "--manifest",
        default=str(Path(__file__).resolve().parent.parent / "raw" / "fixtures-manifest.json"),
    )
    parser.add_argument("--tiers", nargs="+", type=int, default=[50, 100, 200])
    parser.add_argument("--outbound", type=int, default=300)
    parser.add_argument("--grab", type=int, default=300)
    parser.add_argument("--sign", type=int, default=200)
    parser.add_argument("--batch", type=int, default=40)
    parser.add_argument("--u107-couriers", type=int, default=100)
    parser.add_argument("--u107-rounds", type=int, default=3)
    args = parser.parse_args()
    seed(args)


if __name__ == "__main__":
    main()
