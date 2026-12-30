#!/usr/bin/env python3
"""bootstrap_initial_admin 安全负向与回归单元测试（纯标准库，不连真实数据库）。

运行方式：
    python3 scripts/db/test_bootstrap_initial_admin.py

覆盖：
- B-01：argparse 入参回显负向向量（--password=<pw>、--password <pw>、--passwd <pw>、前缀缩写 --pass、
  多余位置参数、非法 action 位置参数等），退出码恰为 1 且口令不出现在 stdout/stderr；--help/-h 退出码 0；
  退出码语义 0/1/2 严格区分（2 仅限库已提交后口令文件落盘失败）。
- B-02：带密 DATABASE_URL 下 --help/-h 不泄露口令/不含 %(default)s；action 显式 CLI 高于 ACTION 环境变量；
  敏感默认值在 parse 之后读取。
- B-03：query password（含空值、裸键、编码键名）fail-closed 拒绝；query user / userinfo 解码角色预检；
  子进程 psql argv 与 -f SQL 文件均不含口令材料（连接口令只在子进程 PGPASSWORD）。
- N-01：PERMISSIONS_CSV_RE 与 SQL 正则均为 ^[a-z0-9._,]+$，对全部允许权限码逐码 CSV 测试。
- N-02：initial_status 默认 disabled，SQL 审计/摘要无硬编码 password_reset_required、只记 password_rotated。

所有断言失败信息均做脱敏处理（即使未来回归也不会把测试口令打进测试日志）。
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent
PY_SCRIPT = HERE / "bootstrap_initial_admin.py"
SH_SCRIPT = HERE / "bootstrap_initial_admin.sh"
SQL_FILE = HERE / "bootstrap_initial_admin.sql"

sys.path.insert(0, str(HERE))
import bootstrap_initial_admin as mod  # noqa: E402


FAKE_PSQL_PY = r'''#!{python_exe}
import json, os, sys

log_dir = os.environ.get("FAKE_PSQL_LOG_DIR")
argv = sys.argv[1:]
f_contents = {{}}
for i, a in enumerate(argv[:-1]):
    if a == "-f" and os.path.isfile(argv[i + 1]):
        with open(argv[i + 1], "r", encoding="utf-8") as fh:
            f_contents[argv[i + 1]] = fh.read()

rec = {{
    "argv": argv,
    "pgpassword": os.environ.get("PGPASSWORD"),
    "f_contents": f_contents,
}}
if log_dir:
    with open(os.path.join(log_dir, "calls.jsonl"), "a", encoding="utf-8") as out:
        out.write(json.dumps(rec, ensure_ascii=False) + "\n")

mode = os.environ.get("FAKE_PSQL_MODE", "ok")
if "-c" in argv:
    # 预检 SELECT password_hash
    print(os.environ.get("FAKE_PSQL_PRECHECK_HASH", ""))
    sys.exit(0)
if mode == "fail":
    sys.stderr.write("simulated DB transaction failure (sanitized)\n")
    sys.exit(3)

print(os.environ.get("FAKE_PSQL_STDOUT", json.dumps({{
    "outcome": "created",
    "action": "create",
    "identity_id": 424242,
    "login_name": "admin",
    "status": "disabled",
    "auth_version": 1,
    "changed": True,
    "password_rotated": False,
}}, ensure_ascii=False)))
'''


def _sql_executable_text() -> str:
    lines = []
    for line in SQL_FILE.read_text(encoding="utf-8").splitlines():
        stripped = line.lstrip()
        if stripped.startswith("--"):
            continue
        lines.append(line)
    return "\n".join(lines)


def _load_permission_codes() -> list[str]:
    text = SQL_FILE.read_text(encoding="utf-8")
    marker = "c_permission_codes constant text[] := ARRAY["
    start = text.index(marker) + len(marker)
    end = text.index("]::text[];", start)
    body = text[start:end]
    codes = []
    for tok in body.split(","):
        tok = tok.strip()
        if tok:
            codes.append(tok.strip("'"))
    return codes


class FakePsqlEnv:
    """临时 PATH（含记录型假 psql）+ 干净环境变量隔离上下文。"""

    def __init__(self, extra_env: dict[str, str] | None = None) -> None:
        self.extra_env = dict(extra_env or {})
        self.tmp = tempfile.TemporaryDirectory(prefix="b2b-test-fakepsql-")
        self.root = Path(self.tmp.name)
        os.chmod(self.root, 0o700)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir(mode=0o700)
        self.log_dir = self.root / "logs"
        self.log_dir.mkdir(mode=0o700)
        self.secret_dir = self.root / "sec"
        self.secret_dir.mkdir(mode=0o700)
        psql_bin = self.bin_dir / "psql"
        psql_bin.write_text(
            FAKE_PSQL_PY.format(python_exe=sys.executable), encoding="utf-8"
        )
        os.chmod(psql_bin, 0o755)
        self.path_value = os.pathsep.join(
            [
                str(self.bin_dir),
                os.path.dirname(sys.executable),
                "/usr/bin",
                "/bin",
            ]
        )
        self.base_env: dict[str, str] = {
            "PATH": self.path_value,
            "LANG": "C.UTF-8",
            "LC_ALL": "C.UTF-8",
            "PYTHONIOENCODING": "utf-8",
            "FAKE_PSQL_LOG_DIR": str(self.log_dir),
        }
        self.base_env.update(self.extra_env)

    def __enter__(self) -> "FakePsqlEnv":
        return self

    def __exit__(self, *exc) -> None:
        self.tmp.cleanup()

    def env_with(self, **overrides: str) -> dict[str, str]:
        env = dict(self.base_env)
        env.update(overrides)
        return env

    def write_pw_file(self, name: str, content: str, mode: int = 0o600) -> str:
        p = self.secret_dir / name
        p.write_text(content + "\n", encoding="utf-8")
        os.chmod(p, mode)
        return str(p)

    def read_calls(self) -> list[dict]:
        f = self.log_dir / "calls.jsonl"
        if not f.exists():
            return []
        return [json.loads(line) for line in f.read_text(encoding="utf-8").splitlines() if line]

    def run_sh(self, args: list[str], env: dict[str, str], stdin_data: str | None = None) -> subprocess.CompletedProcess:
        kwargs: dict = {}
        if stdin_data is not None:
            kwargs["input"] = stdin_data
        else:
            kwargs["stdin"] = subprocess.DEVNULL
        return subprocess.run(
            ["bash", str(SH_SCRIPT), *args],
            cwd=str(REPO_ROOT),
            env=env,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
            **kwargs,
        )

    def run_py(self, args: list[str], env: dict[str, str]) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(PY_SCRIPT), *args],
            cwd=str(REPO_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
        )


def _assert_no_secret_and_rc1(tc: unittest.TestCase, proc: subprocess.CompletedProcess, secret: str, label: str) -> None:
    # 注意：断言消息中绝不输出 secret 或原始 stdout/stderr（即使失败也不泄密）
    tc.assertEqual(
        proc.returncode,
        1,
        f"[{label}] 退出码必须恰为 1，实际 {proc.returncode}（stdout 长度 {len(proc.stdout)}，stderr 长度 {len(proc.stderr)}）",
    )
    tc.assertNotIn(secret, proc.stdout, f"[{label}] stdout 泄露了测试口令（内容已省略）")
    tc.assertNotIn(secret, proc.stderr, f"[{label}] stderr 泄露了测试口令（内容已省略）")
    tc.assertNotIn("Traceback", proc.stderr, f"[{label}] 不应输出 Python 堆栈")


def _fake_backend_factory() -> type:
    """测试用的快速假摘要器（避免 46 次真实 Argon2 哈希拖慢逐码 CSV 循环；真实 Argon2 由独立用例验证）。"""

    class _FakeBackend:
        def hash_password(self, password: bytes) -> str:
            return "$argon2id$v=19$m=19456,t=2,p=1$ZmFrZXNhbHQ$ZmFrZWhhc2hmb3J0ZXN0aW5n"

        def verify_password(self, stored_hash: str, password: bytes) -> bool:
            return False

    return _FakeBackend


class ArgparseAndExitCodeTests(unittest.TestCase):
    def test_b01_argparse_password_leak_vectors_exit_exactly_1(self) -> None:
        with FakePsqlEnv() as env:
            base_url = "postgres://postgres@127.0.0.1:5432/b2b_bootstrap_test"
            raw_cases: list[tuple[str, list[str]]] = []
            for i, builder in enumerate(
                [
                    lambda s: ["create", "--login-name", "admin", f"--password={s}"],
                    lambda s: ["create", "--login-name", "admin", "--password", s],
                    lambda s: ["create", "--login-name", "admin", "--passwd", s],
                    lambda s: ["create", "--login-name", "admin", f"--passwd={s}"],
                    lambda s: ["create", "--login-name", "admin", "--pass", s],
                    lambda s: ["create", "--login-name", "admin", s],
                    lambda s: ["create", "extra-positional", s],
                    lambda s: [s],
                    lambda s: ["create", "--action", s, "--login-name", "admin"],
                    lambda s: ["--unknown-option", s],
                    lambda s: ["create", "--login-name", "admin", "--login", s],
                ]
            ):
                secret = f"LeakProbe{i}Plaintext#2026Z"
                args = builder(secret)
                raw_cases.append((secret, args))

            # 1) .sh 包装入口（同时验证 bash exec 透传退出码）
            for idx, (secret, args) in enumerate(raw_cases):
                with self.subTest(entry="sh", case=idx):
                    proc = env.run_sh(args, env.env_with(DATABASE_URL=base_url))
                    _assert_no_secret_and_rc1(self, proc, secret, f"sh#{idx}")
                    self.assertIn("FAIL ", proc.stderr)
                    self.assertNotIn("SystemExit", proc.stderr)
            # 2) .py 直接入口
            for idx, (secret, args) in enumerate(raw_cases):
                with self.subTest(entry="py", case=idx):
                    proc = env.run_py(args, env.env_with(DATABASE_URL=base_url))
                    _assert_no_secret_and_rc1(self, proc, secret, f"py#{idx}")

            # 3) 直接函数级：任何 argparse 错误都必须抛 BootstrapError，绝不抛 SystemExit(2)
            for idx, (secret, args) in enumerate(raw_cases):
                with self.subTest(entry="parse_args", case=idx):
                    clean_env = {"PATH": env.path_value, "DATABASE_URL": base_url}
                    with mock.patch.dict(os.environ, clean_env, clear=True):
                        try:
                            mod.parse_args(args, env=clean_env)
                        except mod.BootstrapError as exc:
                            self.assertNotIn(secret, str(exc))
                        else:
                            self.fail(f"parse_args case {idx} 未拒绝非法参数")

            # 未给值的选项也应是退出码 1（而非 argparse 默认的 2）
            proc = env.run_py(["create", "--login-name"], env.env_with(DATABASE_URL=base_url))
            self.assertEqual(proc.returncode, 1)
            self.assertIn(mod.ARG_PARSE_ERROR_MSG, proc.stderr)
            # 全程不得触达 psql
            self.assertEqual(env.read_calls(), [])

    def test_b01_help_and_exit_codes_0_1_2_semantics(self) -> None:
        with FakePsqlEnv() as env:
            for flag in ("--help", "-h"):
                proc = env.run_py([flag], env.env_with())
                self.assertEqual(proc.returncode, 0, f"{flag} 应退出 0")
                self.assertIn("usage:", proc.stdout)
                self.assertEqual(proc.stderr, "")

            base_url = "postgres://postgres:DbConnPw987!@127.0.0.1:5432/b2b_bootstrap_test"
            # 前置参数/文件权限拒绝 -> 1
            wide_pw = env.write_pw_file("wide.pw", "ValidPass#123456", mode=0o644)
            proc = env.run_py(
                ["create", "--login-name", "admin", "--password-file", wide_pw],
                env.env_with(DATABASE_URL=base_url),
            )
            self.assertEqual(proc.returncode, 1)
            self.assertNotIn("ValidPass#123456", proc.stdout + proc.stderr)

            # 口令文件内容本身强度不足（非交互 stdin 也未给） -> 1
            proc = env.run_py(
                ["create", "--login-name", "admin"],
                env.env_with(DATABASE_URL=base_url),
            )
            self.assertEqual(proc.returncode, 1)

            # 数据库事务失败回滚 + generate-password-to：退出码 1 且不生成口令文件
            gen_out = str(Path(env.secret_dir) / "gen_db_fail.pw")
            proc = env.run_py(
                ["create", "--login-name", "admin", "--generate-password-to", gen_out],
                env.env_with(DATABASE_URL=base_url, FAKE_PSQL_MODE="fail"),
            )
            self.assertEqual(proc.returncode, 1, "事务失败必须是退出码 1 而非 2")
            self.assertFalse(Path(gen_out).exists(), "事务失败回滚时不得落盘口令文件")

            # 目标口令文件已存在（提交前预检拒绝）-> 1 且 psql 零调用
            existing_pw = env.write_pw_file("already.pw", "ExistingPw#12345")
            before_calls = len(env.read_calls())
            proc = env.run_py(
                ["create", "--login-name", "admin", "--generate-password-to", existing_pw],
                env.env_with(DATABASE_URL=base_url),
            )
            self.assertEqual(proc.returncode, 1)
            self.assertEqual(len(env.read_calls()), before_calls, "提交前预检失败不得调用 psql")

            # 提交后写口令文件失败 -> 恰为 2（用 monkeypatch 精确模拟落盘故障）
            clean_env = env.env_with(DATABASE_URL=base_url)
            stdout_buf, stderr_buf = io.StringIO(), io.StringIO()
            gen_ok = str(Path(env.secret_dir) / "gen_post_commit_fail.pw")
            with mock.patch.dict(os.environ, clean_env, clear=True), mock.patch.object(
                mod, "write_new_password_file", side_effect=mod.BootstrapError("模拟磁盘写满")
            ), contextlib.redirect_stdout(stdout_buf), contextlib.redirect_stderr(stderr_buf):
                rc = mod.main(
                    ["create", "--login-name", "admin", "--generate-password-to", gen_ok]
                )
            self.assertEqual(rc, 2, "库已提交但口令文件落盘失败必须退出码 2")
            self.assertIn("已提交", stderr_buf.getvalue())
            self.assertNotIn("$argon2id$", stderr_buf.getvalue())

            # psql 超时（未确认提交） -> 1，绝不返回 2
            stdout_buf, stderr_buf = io.StringIO(), io.StringIO()
            with mock.patch.dict(os.environ, clean_env, clear=True), mock.patch.object(
                mod.subprocess,
                "run",
                side_effect=subprocess.TimeoutExpired(cmd=["psql", "secret-arg"], timeout=90),
            ), contextlib.redirect_stdout(stdout_buf), contextlib.redirect_stderr(stderr_buf):
                rc = mod.main(
                    ["create", "--login-name", "admin", "--generate-password-to", str(Path(env.secret_dir) / "gen_to.pw")]
                )
            self.assertEqual(rc, 1, "超时未确认提交必须退出码 1")
            self.assertNotIn("secret-arg", stderr_buf.getvalue())


class HelpAndPrecedenceTests(unittest.TestCase):
    def test_b02_help_never_leaks_database_url_password(self) -> None:
        db_secret = "HelpDbSecret#98765"
        with FakePsqlEnv() as env:
            env_vars = env.env_with(
                DATABASE_URL=f"postgres://appuser:{db_secret}@10.0.0.5:5432/b2b_prod?sslmode=require",
                PASSWORD_FILE="/tmp/sensitive_path_file.pw",
                GROUP_NAME="机密组名XYZ",
                ACTION="disable",
                LOGIN_NAME="secretloginname",
            )
            for flag in ("--help", "-h"):
                proc = env.run_py([flag], env_vars)
                self.assertEqual(proc.returncode, 0)
                combined = proc.stdout + proc.stderr
                self.assertNotIn(db_secret, combined, "--help 泄露了 DATABASE_URL 口令")
                self.assertNotIn("postgres://appuser", combined)
                self.assertNotIn("appuser", proc.stdout)
                self.assertNotIn("机密组名XYZ", proc.stdout)
                self.assertNotIn("secretloginname", proc.stdout)
                self.assertNotIn("%(default)s", proc.stdout)
                self.assertIn("--database-url", proc.stdout)

    def test_b02_action_priority_cli_beats_action_env(self) -> None:
        # 1) 位置参数 create 优先于 ACTION=disable
        args = mod.parse_args(["create", "--login-name", "admin"], env={"ACTION": "disable"})
        self.assertEqual(args.action, "create")
        # 2) 显式 --action 优先于 ACTION 环境变量
        args = mod.parse_args(["--action", "rotate-password"], env={"ACTION": "disable"})
        self.assertEqual(args.action, "rotate-password")
        # 3) 无显式 CLI 时回退 ACTION 环境变量
        args = mod.parse_args([], env={"ACTION": "disable"})
        self.assertEqual(args.action, "disable")
        # 4) 位置参数与 --action 一致时允许
        args = mod.parse_args(["create", "--action", "create"], env={"ACTION": "disable"})
        self.assertEqual(args.action, "create")
        # 5) 位置参数与 --action 冲突 -> BootstrapError
        with self.assertRaises(mod.BootstrapError):
            mod.parse_args(["create", "--action", "disable"], env={})
        # 6) 缺失/非法 action 不回显原始值
        with self.assertRaises(mod.BootstrapError):
            mod.parse_args([], env={})
        with self.assertRaises(mod.BootstrapError) as ctx:
            mod.parse_args([], env={"ACTION": "SecretActionValue123"})
        self.assertNotIn("SecretActionValue123", str(ctx.exception))

        # 7) e2e 子进程：ACTION=disable 不覆盖位置参数 create（假 psql 收到 action=create）
        with FakePsqlEnv({"ACTION": "disable"}) as env:
            pw_file = env.write_pw_file("create.pw", "CreatePass#2026Valid")
            proc = env.run_sh(
                ["create", "--login-name", "admin", "--password-file", pw_file],
                env.env_with(DATABASE_URL="postgres://postgres@127.0.0.1:5432/db", ACTION="disable"),
            )
            self.assertEqual(proc.returncode, 0, "ACTION=disable 下位置参数 create 应执行 create")
            summary = json.loads(proc.stdout.strip().splitlines()[-1])
            self.assertEqual(summary["action"], "create")
            calls = env.read_calls()
            self.assertEqual(len(calls), 1)
            flat = " ".join(calls[0]["argv"])
            self.assertIn("action=create", flat)
            self.assertNotIn("action=disable", flat)
            self.assertIn("initial_status=disabled", flat)

    def test_b02_sensitive_defaults_resolved_after_parse(self) -> None:
        env_map = {
            "DATABASE_URL": "postgres://ops:pw@127.0.0.1:5432/db",
            "INITIAL_STATUS": "disabled",
            "PERMISSIONS": "admin.identity,admin.permission",
            "LOGIN_NAME": "env_admin",
        }
        args = mod.parse_args(["create"], env=env_map)
        self.assertEqual(args.database_url, "postgres://ops:pw@127.0.0.1:5432/db")
        self.assertEqual(args.initial_status, "disabled")
        self.assertEqual(args.permissions, "admin.identity,admin.permission")
        self.assertEqual(args.login_name, "env_admin")
        # 显式 CLI 覆盖环境变量
        args2 = mod.parse_args(
            ["create", "--database-url", "postgres://cli@127.0.0.1/db", "--initial-status", "active"],
            env=env_map,
        )
        self.assertEqual(args2.database_url, "postgres://cli@127.0.0.1/db")
        self.assertEqual(args2.initial_status, "active")


class PsqlUrlAndArgLeakTests(unittest.TestCase):
    def test_b03_query_password_and_user_precheck(self) -> None:
        q_secret = "QueryPwSecret#777"
        bad_password_urls = [
            f"postgres://postgres@127.0.0.1:5432/db?password={q_secret}",
            f"postgresql://postgres@127.0.0.1:5432/db?sslmode=require&password={q_secret}",
            f"postgres://postgres@127.0.0.1:5432/db?password={q_secret}&sslmode=require",
            "postgres://postgres@127.0.0.1:5432/db?password=",
            "postgres://postgres@127.0.0.1:5432/db?password",
            f"postgres://postgres@127.0.0.1:5432/db?pass%77ord={q_secret}",
            f"postgres://postgres@127.0.0.1:5432/db?PASSWORD={q_secret}",
        ]
        for u in bad_password_urls:
            with self.subTest(url_kind="password-query"):
                with self.assertRaises(mod.BootstrapError) as ctx:
                    mod.psql_url_and_env(u)
                msg = str(ctx.exception)
                self.assertNotIn(q_secret, msg)
                self.assertIn("PGPASSWORD", msg)
                self.assertIn("PGPASSFILE", msg)

        bad_user_urls = [
            "postgres://127.0.0.1:5432/db?user=b2b_login",
            "postgres://127.0.0.1:5432/db?user=b2b_ro",
            "postgres://127.0.0.1:5432/db?user=b2b%5Flogin",
            "postgres://127.0.0.1:5432/db?user=b2b%5Fro",
            "postgres://postgres@127.0.0.1:5432/db?user=b2b%255Flogin",
            "postgres://127.0.0.1:5432/db?user=ops_admin&user=b2b_login",
            "postgres://b2b%5Flogin:pw@127.0.0.1:5432/db",
            "postgres://b2b_ro:pw@127.0.0.1:5432/db",
        ]
        for u in bad_user_urls:
            with self.subTest(url=u[:32]):
                with self.assertRaises(mod.BootstrapError) as ctx:
                    mod.psql_url_and_env(u)
                self.assertIn("b2b_login", str(ctx.exception))

    def test_b03_clean_url_reconstruction_and_env_password(self) -> None:
        raw_pw = "DbPw@Complex#123"
        url = "postgres://ops_admin:DbPw%40Complex%23123@127.0.0.1:5432/mydb?sslmode=require&application_name=b2b#dropme"
        clean, env_p = mod.psql_url_and_env(url)
        self.assertEqual(clean, "postgres://ops_admin@127.0.0.1:5432/mydb?sslmode=require&application_name=b2b")
        self.assertEqual(env_p["PGPASSWORD"], raw_pw)
        self.assertNotIn("DbPw", clean)
        self.assertNotIn("password", clean.lower())

        # 无 userinfo 口令时保留外部 PGPASSWORD / PGPASSFILE
        with mock.patch.dict(os.environ, {"PGPASSWORD": "ExternalEnvPw#1", "PGPASSFILE": "/tmp/pgpass_test"}, clear=False):
            clean2, env2 = mod.psql_url_and_env("postgres://ops_admin@127.0.0.1:5432/mydb?user=ops_admin")
        self.assertEqual(clean2, "postgres://ops_admin@127.0.0.1:5432/mydb?user=ops_admin")
        self.assertEqual(env2["PGPASSWORD"], "ExternalEnvPw#1")
        self.assertEqual(env2["PGPASSFILE"], "/tmp/pgpass_test")

    def test_b04_ipv6_brackets_preserved_on_url_rebuild(self) -> None:
        # (输入, 期望重组结果, 期望 PGPASSWORD, 期望 hostname, 期望 port)
        cases = [
            (
                "postgres://u:p@[::1]:5432/db",
                "postgres://u@[::1]:5432/db",
                "p",
                "::1",
                5432,
            ),
            (
                "postgres://[::1]/db",
                "postgres://[::1]/db",
                None,
                "::1",
                None,
            ),
            (
                "postgresql://u:p%21@[2001:db8::1]:6543/mydb?sslmode=require",
                "postgresql://u@[2001:db8::1]:6543/mydb?sslmode=require",
                "p!",
                "2001:db8::1",
                6543,
            ),
            (
                # RFC 6874 zone-id：%25 编码保留，不得丢失方括号/zone-id
                "postgres://u:p@[fe80::1%25eth0]:5432/db",
                "postgres://u@[fe80::1%25eth0]:5432/db",
                "p",
                "fe80::1%25eth0",
                5432,
            ),
            (
                "postgres://[fe80::1%25eth0]/db",
                "postgres://[fe80::1%25eth0]/db",
                None,
                "fe80::1%25eth0",
                None,
            ),
            (
                # zone-id 接口名大小写按原文保留（不做小写改写）
                "postgres://u:p@[fe80::1%25Eth0]:5432/db",
                "postgres://u@[fe80::1%25Eth0]:5432/db",
                "p",
                "fe80::1%25Eth0",
                5432,
            ),
        ]
        for raw_url, want_url, want_pw, want_host, want_port in cases:
            with self.subTest(raw=raw_url), mock.patch.dict(os.environ, {}, clear=True):
                # 隔离父进程环境（如 CI 步骤 export PGPASSWORD），使无口令 URL 的断言确定性成立；
                # URL 无口令时保留外部 PGPASSWORD/PGPASSFILE 的行为由 test_b03 显式覆盖。
                clean, env = mod.psql_url_and_env(raw_url)
                self.assertEqual(clean, want_url)
                if want_pw is None:
                    self.assertTrue(env.get("PGPASSWORD") is None, "无口令 URL 且父环境干净时不应凭空产生 PGPASSWORD")
                else:
                    self.assertTrue(env.get("PGPASSWORD") == want_pw, "PGPASSWORD 与预期不符（值已省略）")
                self.assertNotIn(":p@", clean)
                self.assertIn("[", clean)
                self.assertIn("]", clean)
                # 重组后必须仍可被 urlsplit 解析，且 host/port 不拆分错位
                reparsed = mod.urlsplit(clean)
                self.assertEqual(reparsed.netloc, clean.split("//", 1)[1].split("/", 1)[0])
                self.assertEqual(reparsed.hostname, want_host)
                self.assertEqual(reparsed.port, want_port)
                # 无口令场景原样透传除 fragment 外不改动
                if want_pw is None:
                    self.assertEqual(clean, raw_url)

        # 带密 IPv6 URL + ?password= 仍须在重建前 fail-closed
        q_secret = "IPv6QuerySecret#555"
        with self.assertRaises(mod.BootstrapError) as ctx:
            mod.psql_url_and_env(
                f"postgres://u:p@[::1]:5432/db?password={q_secret}"
            )
        self.assertNotIn(q_secret, str(ctx.exception))

    def test_b04_ipv6_url_passed_to_psql_with_brackets_and_pgpassword(self) -> None:
        db_pw = "DbIPv6Pw!Secret2026"
        encoded = "DbIPv6Pw%21Secret2026"
        with FakePsqlEnv() as env:
            url = f"postgres://ops_admin:{encoded}@[fe80::1%25eth0]:5432/b2b?sslmode=disable"
            proc = env.run_sh(
                ["disable", "--login-name", "ops_user"],
                env.env_with(DATABASE_URL=url),
            )
            self.assertEqual(
                proc.returncode,
                0,
                f"IPv6 URL 下 disable 应成功（stderr 长度 {len(proc.stderr)}）",
            )
            calls = env.read_calls()
            self.assertEqual(len(calls), 1)
            argv = calls[0]["argv"]
            url_args = [a for a in argv if a.startswith("postgres://")]
            self.assertEqual(
                url_args,
                ["postgres://ops_admin@[fe80::1%25eth0]:5432/b2b?sslmode=disable"],
                "传给 psql 的 IPv6 URL 必须保留方括号与 zone-id",
            )
            self.assertEqual(calls[0]["pgpassword"], db_pw)
            joined = "\n".join(argv)
            self.assertNotIn(db_pw, joined)
            self.assertNotIn(encoded, joined)
            reparsed = mod.urlsplit(url_args[0])
            self.assertEqual(reparsed.hostname, "fe80::1%25eth0")
            self.assertEqual(reparsed.port, 5432)

    def test_b03_query_password_subprocess_fail_closed_no_psql_spawn(self) -> None:
        with FakePsqlEnv() as env:
            secret = "QueryLeakE2E#Secure987"
            url = f"postgres://postgres@127.0.0.1:5432/b2b?password={secret}"
            for entry_runner in (env.run_sh, env.run_py):
                proc = entry_runner(["disable", "--login-name", "someuser"], env.env_with(DATABASE_URL=url))
                _assert_no_secret_and_rc1(self, proc, secret, "?password=")
                self.assertIn("PGPASSWORD", proc.stderr)
                self.assertIn("PGPASSFILE", proc.stderr)
            self.assertEqual(env.read_calls(), [], "?password= 拒绝必须在调用 psql 之前完成")

    def test_b03_subprocess_argv_and_sql_files_never_contain_password(self) -> None:
        db_pw = "DbArgvSecret!@#9876"
        db_pw_encoded = "DbArgvSecret%21%40%239876"
        biz_pw = "BusinessLoginPw#2026Alpha"

        # 1) 经 .sh 入口 + userinfo 口令：argv 无口令，PGPASSWORD 传给子进程
        with FakePsqlEnv() as env:
            url = f"postgres://ops_admin:{db_pw_encoded}@127.0.0.1:5432/b2b?sslmode=require"
            proc = env.run_sh(["disable", "--login-name", "ops_user"], env.env_with(DATABASE_URL=url))
            self.assertEqual(proc.returncode, 0, "假 psql 下 disable 应成功（不输出 stderr 明文）")
            calls = env.read_calls()
            self.assertEqual(len(calls), 1)
            call = calls[0]
            argv_joined = "\n".join(call["argv"])
            for material in (db_pw, db_pw_encoded):
                self.assertFalse(material in argv_joined, "psql argv 含数据库口令材料（已省略详情）")
            self.assertEqual(call["pgpassword"], db_pw, "子进程 PGPASSWORD 应为解码后的正确口令")
            urls_in_argv = [a for a in call["argv"] if a.startswith("postgres://")]
            self.assertEqual(urls_in_argv, ["postgres://ops_admin@127.0.0.1:5432/b2b?sslmode=require"])

        # 2) rotate-password + --password-stdin：业务明文口令不进 argv、不进 -f SQL 文件、不进 stdout/stderr
        with FakePsqlEnv() as env:
            clean_env = env.env_with(
                DATABASE_URL=f"postgres://ops_admin:{db_pw_encoded}@127.0.0.1:5432/b2b",
            )
            old_hash = mod.Argon2idBackend().hash_password(b"OldBusinessPw#2025")
            fake_env = dict(clean_env)
            fake_env["FAKE_PSQL_PRECHECK_HASH"] = old_hash
            fake_env["FAKE_PSQL_STDOUT"] = json.dumps(
                {
                    "outcome": "password_rotated",
                    "action": "rotate-password",
                    "identity_id": 777,
                    "login_name": "ops_user",
                    "status": "active",
                    "auth_version": 4,
                    "changed": True,
                    "password_rotated": True,
                }
            )
            # 用 Popen 写入 stdin（假 psql 子进程不读 stdin）
            p = subprocess.Popen(
                [sys.executable, str(PY_SCRIPT), "rotate-password", "--login-name", "ops_user", "--password-stdin"],
                cwd=str(REPO_ROOT),
                env=fake_env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            out_b, err_b = p.communicate(input=(biz_pw + "\n").encode("utf-8"), timeout=60)
            out_s = out_b.decode("utf-8", errors="replace")
            err_s = err_b.decode("utf-8", errors="replace")
            self.assertEqual(p.returncode, 0, f"rotate-password 假 psql 测试应成功 rc={p.returncode}（stderr 长度 {len(err_s)}）")
            self.assertNotIn(biz_pw, out_s)
            self.assertNotIn(biz_pw, err_s)
            self.assertNotIn(db_pw, out_s + err_s)
            calls = env.read_calls()
            self.assertEqual(len(calls), 2, "rotate-password 应有 1 次预检 + 1 次主事务调用")
            for c in calls:
                all_argv = "\n".join(c["argv"])
                all_files = "\n".join(c["f_contents"].values())
                for material in (biz_pw, db_pw, db_pw_encoded):
                    self.assertFalse(material in all_argv, "psql argv 含口令明文/编码口令")
                    self.assertFalse(material in all_files, "传给 psql -f 的文件含口令明文")
            self.assertEqual(calls[-1]["pgpassword"], db_pw)

    def test_argon2id_real_backend_matches_phc_and_verify(self) -> None:
        backend = mod.Argon2idBackend()
        pw = b"RealBackendPw#2026"
        h = backend.hash_password(pw)
        self.assertTrue(h.startswith("$argon2id$v=19$m=19456,t=2,p=1$"))
        self.assertTrue(backend.verify_password(h, pw))
        self.assertFalse(backend.verify_password(h, b"WrongPassword#999"))


class PermissionsAndAuditFieldsTests(unittest.TestCase):
    def test_n01_permissions_csv_regex_and_per_code_csv(self) -> None:
        self.assertEqual(mod.PERMISSIONS_CSV_RE.pattern, r"^[a-z0-9._,]+$")
        self.assertIn("'^[a-z0-9._,]+$'", _sql_executable_text())

        codes = _load_permission_codes()
        self.assertEqual(len(codes), 47, "PERMISSION_CODES 闭集应为 47 个码")
        underscore_codes = {c for c in codes if "_" in c}
        self.assertEqual(
            underscore_codes,
            {"delivery_fee.settle", "after_sale.view", "after_sale.manage", "after_sale.receive"},
            "含下划线的 4 个合法权限码必须被识别并纳入测试",
        )

        allowed_codes = [c for c in codes if c != "settings.credentials.manage"]
        self.assertEqual(len(allowed_codes), 46)

        with FakePsqlEnv() as env:
            pw_file = env.write_pw_file("pw.pw", "CsvCodeTest#2026Pass")
            clean_env = env.env_with(DATABASE_URL="postgres://postgres@127.0.0.1:5432/db")
            # 逐码 CSV 测试：46 个允许码逐一作为 --permissions 传入，必须全部通过预检并传给 psql
            with mock.patch.dict(os.environ, clean_env, clear=True), mock.patch.object(
                mod, "Argon2idBackend", _fake_backend_factory()
            ), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                for code in allowed_codes:
                    parts = list(dict.fromkeys(["admin.identity", "admin.permission", code]))
                    csv = ",".join(parts)
                    self.assertIsNotNone(mod.PERMISSIONS_CSV_RE.fullmatch(csv), f"{code} 未通过 CSV 正则")
                    before = len(env.read_calls())
                    rc = mod.main(
                        ["create", "--login-name", "admin", "--password-file", pw_file, "--permissions", csv]
                    )
                    self.assertEqual(rc, 0, f"权限码 {code} 的显式 CSV 应被放行")
                    calls = env.read_calls()
                    self.assertEqual(len(calls), before + 1)
                    argv = calls[-1]["argv"]
                    expected_v = f"permissions_csv={csv}"
                    self.assertIn(expected_v, argv, f"传给 psql 的 -v 权限列表不含 {code}")

            # 非法 CSV 预检拒绝（含换行尾绕过尝试），且 psql 零调用
            bad_csvs = [
                "admin.identity,admin.permission,bad code",
                "admin.identity,admin.permission,UPPER.CASE",
                "admin.identity,admin.permission,a;drop",
                "admin.identity,admin.permission,a\n",
            ]
            calls_before = len(env.read_calls())
            for bad_csv in bad_csvs:
                self.assertIsNone(mod.PERMISSIONS_CSV_RE.fullmatch(bad_csv))
                with mock.patch.dict(os.environ, clean_env, clear=True), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    rc = mod.main(
                        ["create", "--login-name", "admin", "--password-file", pw_file, "--permissions", bad_csv]
                    )
                self.assertEqual(rc, 1)
            self.assertEqual(len(env.read_calls()), calls_before, "CSV 正则预检失败不得调用 psql")

    def test_n02_default_disabled_and_password_rotated_only(self) -> None:
        args = mod.parse_args(["create"], env={})
        self.assertEqual(args.initial_status, "disabled")
        args_env = mod.parse_args(["create"], env={"INITIAL_STATUS": "disabled"})
        self.assertEqual(args_env.initial_status, "disabled")
        with self.assertRaises(mod.BootstrapError):
            mod.parse_args(["create"], env={"INITIAL_STATUS": "bogus_status"})

        sql_exec = _sql_executable_text()
        self.assertIn("\\set initial_status 'disabled'", SQL_FILE.read_text(encoding="utf-8"))
        self.assertNotIn("password_reset_required", sql_exec, "SQL 可执行语句不得再含旧 password_reset_required 字段")
        self.assertIn("'password_rotated', true", sql_exec)
        self.assertIn("'password_rotated', false", sql_exec)
        self.assertIn("password_rotated", sql_exec.split("CREATE TEMP TABLE _boot_outcome")[1].split(")")[0])


if __name__ == "__main__":
    unittest.main(verbosity=2)
