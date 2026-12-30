#!/usr/bin/env python3
"""一次性初始管理员 / 权限组引导 + 首登改密（口令轮换）/ 改密后启用 / 停用受控脚本（安全评审稿）。

仅用 Python 标准库 + 系统 libargon2（`libargon2-1`，Debian/Ubuntu 基础镜像常见自带）或已安装的
`argon2-cffi` 计算与校验 Argon2id（与 crates/core/src/auth.rs 的 Argon2::default() 参数完全一致：
m=19456 KiB, t=2, p=1，16 字节随机盐，32 字节摘要，PHC `$argon2id$v=19$m=19456,t=2,p=1$...`）。

设计要点（评审关注项）：
- 不硬编码任何口令；口令来源仅允许：--password-file（0600 普通文件，拒绝符号链接与宽权限）、
  --password-stdin、--generate-password-to（CSPRNG 生成并写入新建的 0600 文件，拒绝覆盖已有文件）、
  交互式 TTY 隐藏输入两次确认；非交互环境未显式指定口令来源一律失败关闭。
- 口令从不进入 argv、环境变量、SQL 文本、psql -v 参数或审计日志；`psql` 连接口令从 URL 拆出后放入
  子进程 PGPASSWORD（不进 argv），Argon2id 摘要经 0700 临时目录下的 0600 文件 `\\set` 传给 psql 并立即清理。
- rotate-password / activate 先用 Argon2id 校验确保新口令不等于当前口令（verify(old_hash, new) == False），
  SQL 事务内再核摘要不同、bump auth_version、撤销全部未失效 sessions 并写审计。
- activate 仅用于 disabled 身份（默认 `create --initial-status disabled` 产出的初始账号必须改密后才启用）。
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.util
import getpass
import json
import os
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import unicodedata
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit, urlunsplit

TIME_COST = 2
MEMORY_COST_KIB = 19456
PARALLELISM = 1
SALT_BYTES = 16
HASH_BYTES = 32
ARGON2_OK = 0

LOGIN_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
TICKET_RE = re.compile(r"^[A-Za-z0-9._-]{1,64}$")
PERMISSIONS_CSV_RE = re.compile(r"^[a-z0-9.,]+$")
FORBIDDEN_URL_USER_RE = re.compile(r"(://|[?&]user=)(b2b_ro|b2b_login)([:@/?&]|$)")

WEAK_PASSWORDS = {
    "password1234",
    "admin1234567",
    "admin12345678",
    "123456789012",
    "change-me-now",
    "changeit1234",
    "initial-admin",
    "qwertyuiop12",
}

ACTIONS = ("create", "rotate-password", "activate", "disable")


class BootstrapError(Exception):
    """可控业务/安全拒绝（信息中绝不包含口令或摘要）。"""


class Argon2idBackend:
    """优先 ctypes 调系统 libargon2（C 实现、常数时间比较），缺失时回退 argon2-cffi。"""

    def __init__(self) -> None:
        self._lib = None
        self._cffi = None
        candidates = []
        found = ctypes.util.find_library("argon2")
        if found:
            candidates.append(found)
        candidates.extend(["libargon2.so.1", "libargon2.so", "libargon2.dylib"])
        for name in candidates:
            try:
                lib = ctypes.CDLL(name)
            except OSError:
                continue
            if hasattr(lib, "argon2id_hash_encoded") and hasattr(lib, "argon2id_verify"):
                lib.argon2id_hash_encoded.argtypes = [
                    ctypes.c_uint32,  # t_cost
                    ctypes.c_uint32,  # m_cost (KiB)
                    ctypes.c_uint32,  # parallelism
                    ctypes.c_void_p,  # pwd
                    ctypes.c_size_t,  # pwdlen
                    ctypes.c_void_p,  # salt
                    ctypes.c_size_t,  # saltlen
                    ctypes.c_size_t,  # hashlen
                    ctypes.c_char_p,  # encoded out
                    ctypes.c_size_t,  # encodedlen
                ]
                lib.argon2id_hash_encoded.restype = ctypes.c_int
                lib.argon2id_verify.argtypes = [
                    ctypes.c_char_p,  # encoded
                    ctypes.c_void_p,  # pwd
                    ctypes.c_size_t,  # pwdlen
                ]
                lib.argon2id_verify.restype = ctypes.c_int
                self._lib = lib
                self.mode = "libargon2"
                return
        try:
            from argon2.low_level import Type, hash_secret, verify_secret  # type: ignore

            self._cffi = (hash_secret, verify_secret, Type)
            self.mode = "argon2-cffi"
        except ImportError as exc:
            raise BootstrapError(
                "缺少 Argon2id 运行库：请安装系统包 libargon2-1（或 Python 包 argon2-cffi）；"
                "脚本不使用纯 Python 慢哈希降级，拒绝弱实现"
            ) from exc

    def hash_password(self, password: bytes) -> str:
        salt = secrets.token_bytes(SALT_BYTES)
        if self._lib is not None:
            buf = ctypes.create_string_buffer(256)
            rc = self._lib.argon2id_hash_encoded(
                TIME_COST,
                MEMORY_COST_KIB,
                PARALLELISM,
                password,
                len(password),
                salt,
                len(salt),
                HASH_BYTES,
                buf,
                len(buf),
            )
            if rc != ARGON2_OK:
                raise BootstrapError("Argon2id 摘要计算失败（内部错误码非 0）")
            encoded = buf.value.decode("ascii")
        else:
            hash_secret, _, type_id = self._cffi
            encoded = hash_secret(
                password,
                salt,
                time_cost=TIME_COST,
                memory_cost=MEMORY_COST_KIB,
                parallelism=PARALLELISM,
                hash_len=HASH_BYTES,
                type=type_id.ID,
            ).decode("ascii")
        if not encoded.startswith("$argon2id$v=19$m=19456,t=2,p=1$"):
            raise BootstrapError("内部错误：生成的摘要不是预期的 Argon2id PHC 格式")
        return encoded

    def verify_password(self, stored_hash: str, password: bytes) -> bool:
        if not stored_hash.startswith("$argon2id$"):
            return False
        if self._lib is not None:
            buf = password
            rc = self._lib.argon2id_verify(stored_hash.encode("ascii"), buf, len(buf))
            return rc == ARGON2_OK
        _, verify_secret, type_id = self._cffi
        try:
            return bool(verify_secret(stored_hash.encode("ascii"), password, type_id.ID))
        except Exception:
            return False


def psql_url_and_env(database_url: str) -> tuple[str, dict[str, str]]:
    """拆出 URL 中的口令到子进程 PGPASSWORD，避免数据库口令出现在 psql argv（/proc/cmdline）。"""
    env = os.environ.copy()
    if FORBIDDEN_URL_USER_RE.search(database_url):
        raise BootstrapError("拒绝使用 b2b_login / b2b_ro 应用角色连接串执行引导脚本")
    try:
        parts = urlsplit(database_url)
    except ValueError as exc:
        raise BootstrapError("DATABASE_URL 不是合法的 URL") from exc
    if parts.scheme not in ("postgres", "postgresql"):
        raise BootstrapError("DATABASE_URL scheme 必须为 postgres 或 postgresql")
    if parts.username in ("b2b_login", "b2b_ro"):
        raise BootstrapError("拒绝使用 b2b_login / b2b_ro 应用角色执行引导脚本")
    if parts.password is not None:
        env["PGPASSWORD"] = unquote(parts.password)
        userinfo = quote(unquote(parts.username), safe="") if parts.username else ""
        if userinfo:
            userinfo += "@"
        netloc = f"{userinfo}{parts.hostname or ''}"
        if parts.port:
            netloc += f":{parts.port}"
        database_url = urlunsplit((parts.scheme, netloc, parts.path, parts.query, parts.fragment))
    return database_url, env


def run_psql_capture(psql_url: str, env: dict[str, str], sql_text: str) -> str:
    proc = subprocess.run(
        ["psql", "-X", "-q", "-At", "-v", "ON_ERROR_STOP=1", psql_url, "-c", sql_text],
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    if proc.returncode != 0:
        # psql stderr 不含口令（SQL 文本里只有已校验字符集的 login_name）
        raise BootstrapError(f"psql 预检失败（exit={proc.returncode}）：{proc.stderr.strip()[:400]}")
    return proc.stdout.strip()


def read_password_file(path_str: str) -> bytes:
    path = Path(path_str)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    try:
        fd = os.open(path, flags)
    except OSError as exc:
        raise BootstrapError(f"无法安全打开口令文件 {path_str}：{exc.strerror}") from exc
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise BootstrapError("口令文件必须是普通文件")
        if st.st_mode & 0o077:
            raise BootstrapError(f"口令文件权限过宽（{oct(st.st_mode & 0o777)}），须为 0600/0400 等仅属主可读")
        raw = b""
        while True:
            chunk = os.read(fd, 4096)
            if not chunk:
                break
            raw += chunk
            if len(raw) > 1024:
                raise BootstrapError("口令文件内容异常过长")
    finally:
        os.close(fd)
    return strip_line_ending(raw)


def strip_line_ending(raw: bytes) -> bytes:
    """只去掉行尾一个换行符，绝不 trim 口令本身的前后空格（与登录口径一致）。"""
    if raw.endswith(b"\n"):
        raw = raw[:-1]
        if raw.endswith(b"\r"):
            raw = raw[:-1]
    return raw


def write_new_password_file(path_str: str, password: bytes) -> None:
    path = Path(path_str)
    parent = path.parent
    if not parent.exists():
        parent.mkdir(parents=True, mode=0o700, exist_ok=True)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError as exc:
        raise BootstrapError(f"口令输出文件已存在，拒绝覆盖（请更换新路径）：{path_str}") from exc
    try:
        os.write(fd, password + b"\n")
        os.fsync(fd)
    finally:
        os.close(fd)


def validate_password(password: bytes) -> str:
    try:
        text = password.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise BootstrapError("口令必须是合法 UTF-8 文本") from exc
    byte_len = len(password)
    char_len = len(text)
    if char_len < 12 or byte_len > 128 or char_len > 128:
        raise BootstrapError("口令长度须为 12..128 个字符且 UTF-8 编码不超过 128 字节（login.rs 上限 128 字节）")
    if any(unicodedata.category(ch).startswith("C") for ch in text):
        raise BootstrapError("口令不得包含控制字符或不可见格式字符")
    if text.strip() != text or not text.strip():
        raise BootstrapError("口令不得以空白字符开头或结尾（避免交互输入歧义）")
    classes = sum(
        [
            any(c.islower() for c in text),
            any(c.isupper() for c in text),
            any(c.isdigit() for c in text),
            any(not c.isalnum() for c in text),
        ]
    )
    if classes < 2:
        raise BootstrapError("口令至少包含小写/大写/数字/符号中的两类字符")
    if text.lower() in WEAK_PASSWORDS:
        raise BootstrapError("口令命中常见弱口令黑名单，请更换")
    return text


def obtain_password(args: argparse.Namespace, action: str) -> tuple[bytes, str | None]:
    """返回 (password_bytes, generated_file_path_or_None)。"""
    sources = sum(
        [
            bool(args.password_file),
            bool(args.password_stdin),
            bool(args.generate_password_to),
        ]
    )
    if sources > 1:
        raise BootstrapError("--password-file / --password-stdin / --generate-password-to 只能三选一")

    generated_path: str | None = None
    if args.password_file:
        raw = read_password_file(args.password_file)
    elif args.password_stdin:
        raw = strip_line_ending(sys.stdin.buffer.readline())
    elif args.generate_password_to:
        # 固定前后缀保证覆盖大小写/数字/符号多类字符，主体 24 随机字节（32 位 url-safe，192 bit 熵）
        raw = ("B2b!" + secrets.token_urlsafe(24) + "9z").encode("ascii")
        generated_path = args.generate_password_to
    elif sys.stdin.isatty() and sys.stderr.isatty():
        pw1 = getpass.getpass(f"[{action}] 请输入口令（隐藏输入）: ").encode("utf-8")
        pw2 = getpass.getpass(f"[{action}] 请再次输入确认: ").encode("utf-8")
        if pw1 != pw2:
            raise BootstrapError("两次输入的口令不一致")
        raw = pw1
    else:
        raise BootstrapError(
            "非交互环境必须显式指定口令来源：--password-file / --password-stdin / --generate-password-to；"
            "拒绝使用任何默认口令"
        )

    validate_password(raw)
    return raw, generated_path


def sql_escape(value: str) -> str:
    return "'" + value.replace("'", "''") + "'"


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    env = os.environ
    parser = argparse.ArgumentParser(
        description="一次性初始管理员/权限组引导与口令轮换/启用/停用（安全评审稿，不硬编码口令）",
        formatter_class=argparse.ArgumentDefaultsHelpFormatter,
    )
    parser.add_argument("action_pos", nargs="?", choices=ACTIONS, help="动作（等价于 --action）")
    parser.add_argument("--action", default=env.get("ACTION", ""), help=f"动作：{' / '.join(ACTIONS)}")
    parser.add_argument("--database-url", default=env.get("DATABASE_URL", ""), help="管理/库属主连接串（拒绝 b2b_login/b2b_ro）")
    parser.add_argument("--login-name", default=env.get("LOGIN_NAME", ""), help="员工登录名（1..64 位 [A-Za-z0-9._-]）")
    parser.add_argument("--group-name", default=env.get("GROUP_NAME", "初始管理员"), help="create 创建的权限组名称")
    parser.add_argument(
        "--initial-status",
        default=env.get("INITIAL_STATUS", "active"),
        choices=["active", "disabled"],
        help="create 后初始身份状态；disabled 时须先经 activate 改密启用",
    )
    parser.add_argument(
        "--permissions",
        default=env.get("PERMISSIONS", ""),
        help="create 权限码逗号分隔列表（默认 PERMISSION_CODES 除 settings.credentials.manage 外全部）",
    )
    parser.add_argument("--password-file", default=env.get("PASSWORD_FILE", ""), help="0600 口令文件路径")
    parser.add_argument(
        "--password-stdin",
        action="store_true",
        default=env.get("PASSWORD_STDIN", "") in ("1", "true"),
        help="从标准输入读取一行口令",
    )
    parser.add_argument(
        "--generate-password-to",
        default=env.get("GENERATED_PASSWORD_FILE", ""),
        help="生成 192 位随机口令并写入新建的 0600 文件（已存在则拒绝）",
    )
    parser.add_argument("--change-ticket", default=env.get("CHANGE_TICKET", ""), help="变更单号/工单号（审计追溯）")
    parser.add_argument("--approved-by", default=env.get("APPROVED_BY", ""), help="批准人/执行人标识（写入审计）")
    parser.add_argument("--actor-user-id", default=env.get("ACTOR_USER_ID", ""), help="可选：既有 users.id 作为审计 actor_user_id")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    script_dir = Path(__file__).resolve().parent
    sql_file = script_dir / "bootstrap_initial_admin.sql"

    tmp_dir: str | None = None
    raw_password: bytes | None = None
    try:
        action = args.action or args.action_pos
        if action not in ACTIONS:
            raise BootstrapError(f"必须指定合法 action（{' / '.join(ACTIONS)}），实际为 '{action}'")
        if not args.database_url:
            raise BootstrapError("必须显式提供 DATABASE_URL（或 --database-url，禁止 b2b_login / b2b_ro）")
        if not sql_file.is_file():
            raise BootstrapError(f"找不到 SQL 文件：{sql_file}")

        login_name = args.login_name
        if not LOGIN_NAME_RE.match(login_name):
            raise BootstrapError("login_name 非法：须为 1..64 位 [A-Za-z0-9._-] 且以字母或数字开头")
        if args.actor_user_id and not re.fullmatch(r"[1-9][0-9]*", args.actor_user_id):
            raise BootstrapError("actor_user_id 若提供必须为正整数")

        psql_url, psql_env = psql_url_and_env(args.database_url)
        change_ticket = args.change_ticket or f"BOOTSTRAP-{secrets.token_hex(4).upper()}"
        if not TICKET_RE.match(change_ticket):
            raise BootstrapError("change_ticket 须为 1..64 位 [A-Za-z0-9._-]")
        approved_by = args.approved_by or f"cli:{getpass.getuser()}"
        if not approved_by.strip() or len(approved_by) > 128 or any(
            unicodedata.category(c).startswith("C") for c in approved_by
        ):
            raise BootstrapError("approved_by 非法（须为 1..128 字符且不含控制字符）")
        if args.permissions and not PERMISSIONS_CSV_RE.match(args.permissions):
            raise BootstrapError("permissions 仅允许小写字母/数字/点/逗号分隔的权限码")
        group_name = args.group_name
        if (
            not group_name.strip()
            or group_name != group_name.strip()
            or len(group_name) > 64
            or any(unicodedata.category(c).startswith("C") for c in group_name)
        ):
            raise BootstrapError("group_name 非法（须为 1..64 字符且不含首尾空格或控制字符）")

        generated_path = args.generate_password_to if action != "disable" else ""
        if generated_path and Path(generated_path).exists():
            raise BootstrapError(f"口令输出文件已存在，提交前预检拒绝（请更换新路径）：{generated_path}")

        old_hash = ""
        if action in ("rotate-password", "activate"):
            # 预取旧摘要用于常数时间 verify 比对新旧口令不同（事务内 SQL 仍做并发兜底校验）
            old_hash = run_psql_capture(
                psql_url,
                psql_env,
                "SELECT sc.password_hash FROM staff_credentials sc "
                "JOIN identities i ON i.id = sc.identity_id "
                f"WHERE sc.login_name = {sql_escape(login_name)} AND i.kind = 'staff'",
            )
            if not old_hash:
                raise BootstrapError(f"login_name={login_name} 的员工凭据不存在")

        password_hash = ""
        if action != "disable":
            backend = Argon2idBackend()
            raw_password, _ = obtain_password(args, action)
            if old_hash and backend.verify_password(old_hash, raw_password):
                raise BootstrapError("安全拒绝：新口令与当前口令相同（首登改密/启用必须更换新口令）")
            password_hash = backend.hash_password(raw_password)

        tmp_dir = tempfile.mkdtemp(prefix="b2b-bootstrap-")
        os.chmod(tmp_dir, 0o700)
        hash_var_file = Path(tmp_dir) / "hash_param.sql"
        fd = os.open(hash_var_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            os.write(fd, f"\\set password_hash {sql_escape(password_hash)}\n".encode("utf-8"))
        finally:
            os.close(fd)

        cmd = [
            "psql",
            "-X",
            "-q",
            "-At",
            "-v",
            "ON_ERROR_STOP=1",
            psql_url,
            "-v",
            f"action={action}",
            "-v",
            f"login_name={login_name}",
            "-v",
            f"group_name={args.group_name}",
            "-v",
            f"initial_status={args.initial_status}",
            "-v",
            f"permissions_csv={args.permissions}",
            "-v",
            f"change_ticket={change_ticket}",
            "-v",
            f"approved_by={approved_by}",
            "-v",
            f"actor_user_id={args.actor_user_id}",
            "-f",
            str(hash_var_file),
            "-f",
            str(sql_file),
        ]
        proc = subprocess.run(
            cmd,
            env=psql_env,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
        )
        if proc.returncode != 0:
            raise BootstrapError(
                f"数据库事务执行失败已回滚（exit={proc.returncode}）：{proc.stderr.strip()[:1200]}"
            )

        lines = [line for line in proc.stdout.splitlines() if line.strip()]
        if not lines:
            raise BootstrapError("数据库未返回结果摘要（异常状态）")
        summary = json.loads(lines[-1])

        print(json.dumps(summary, ensure_ascii=False, sort_keys=True))
        if generated_path and raw_password is not None:
            # SQL 事务已提交后再写口令文件（预检已拒绝重名路径；此处仍 O_EXCL 原子创建）。
            try:
                write_new_password_file(generated_path, raw_password)
            except BootstrapError as exc:
                print(
                    f"严重告警：数据库事务已提交（identity_id={summary.get('identity_id')}），但口令文件写入失败：{exc}。"
                    "为避免口令不可知账号残留，请立即用 rotate-password 重设或 disable 停用该账号！",
                    file=sys.stderr,
                )
                return 2
            os.chmod(generated_path, 0o600)
            print(
                f"随机初始口令已写入新建的 0600 文件（不在终端/日志回显口令）：{generated_path}",
                file=sys.stderr,
            )
        raw_password = None
        return 0
    except BootstrapError as exc:
        print(f"FAIL {exc}", file=sys.stderr)
        return 1
    except json.JSONDecodeError as exc:
        print(f"FAIL 解析数据库返回摘要失败：{exc}", file=sys.stderr)
        return 1
    finally:
        raw_password = None
        if tmp_dir:
            shutil.rmtree(tmp_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
