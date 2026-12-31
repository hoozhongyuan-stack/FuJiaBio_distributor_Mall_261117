#!/usr/bin/env python3
"""一次性初始管理员 / 权限组引导 + 首登改密（口令轮换）/ 改密后启用 / 停用受控脚本（安全评审稿）。

仅用 Python 标准库 + 系统 libargon2（`libargon2-1`，Debian/Ubuntu 基础镜像常见自带）或已安装的
`argon2-cffi` 计算与校验 Argon2id（与 crates/core/src/auth.rs 的 Argon2::default() 参数完全一致：
m=19456 KiB, t=2, p=1，16 字节随机盐，32 字节摘要，PHC `$argon2id$v=19$m=19456,t=2,p=1$...`）。

设计要点（评审关注项）：
- 不硬编码任何口令；口令来源仅允许：--password-file（0600 普通文件，拒绝符号链接与宽权限）、
  --password-stdin、--generate-password-to（CSPRNG 生成并写入新建的 0600 文件，拒绝覆盖已有文件）、
  交互式 TTY 隐藏输入两次确认；非交互环境未显式指定口令来源一律失败关闭。
- 口令从不进入 argv、环境变量、SQL 文本、psql -v 参数或审计日志。psql 连接口令处理：
  * userinfo 中的口令拆出到子进程 PGPASSWORD（不进 psql argv），重组 URL 只保留 userinfo 用户名；
  * URL query 中任何 `password` 参数（含无 `=` 的裸键、百分号编码键名）一律 fail-closed 拒绝，
    提示改用 userinfo 或 PGPASSWORD / PGPASSFILE；用户也应避免在 URL query 放口令。
  * userinfo 与 query 中的 `user`（URL 解码后）均预检拒绝 b2b_login / b2b_ro，SQL 内再核 session_user/current_user。
  * Argon2id 摘要经 0700 临时目录下的 0600 文件 `\\set` 传给 psql 并立即清理。
- 参数解析安全：自定义 ArgumentParser.error() 抛 BootstrapError（固定文案，绝不回显入参），
  allow_abbrev=False（杜绝 --pass 等前缀缩写）；参数/前置/事务错误退出码统一为 1；
  退出码 2 严格保留给「数据库事务已提交但自动生成的口令文件落盘失败」；`--help` 正常退出 0。
- help 脱敏：不使用 ArgumentDefaultsHelpFormatter，help 文本不含 `%(default)s`；
  所有环境变量默认值在 parse 完成后才从 env 读取（`--help` 永不回显 DATABASE_URL 口令）。
- action 优先级：显式位置参数（与显式 --action 若冲突则拒绝）> 显式 --action > 环境变量 ACTION。
- rotate-password / activate 先用 Argon2id 校验确保新口令不等于当前口令（verify(old_hash, new) == False），
  SQL 事务内再核摘要不同、bump auth_version、撤销全部未失效 sessions 并写审计。
- create 默认 `--initial-status disabled`（需显式改密后经 activate 启用）；审计只记事实字段 `password_rotated`。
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
from typing import Mapping, NoReturn
from urllib.parse import parse_qsl, quote, unquote, urlsplit, urlunsplit

TIME_COST = 2
MEMORY_COST_KIB = 19456
PARALLELISM = 1
SALT_BYTES = 16
HASH_BYTES = 32
ARGON2_OK = 0

LOGIN_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
TICKET_RE = re.compile(r"^[A-Za-z0-9._-]{1,64}$")
PERMISSIONS_CSV_RE = re.compile(r"^[a-z0-9._,]+$")
FORBIDDEN_DB_USERS = ("b2b_login", "b2b_ro")

ARG_PARSE_ERROR_MSG = (
    "参数解析失败：存在未知/多余参数或非法参数值"
    "（为防止明文口令泄露不回显具体入参，请运行 --help 查看用法）"
)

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


class BootstrapArgumentParser(argparse.ArgumentParser):
    """覆写 error() 使一切参数错误走 BootstrapError（由 main 统一转退出码 1），绝不走 SystemExit(2)。"""

    def error(self, message: str) -> NoReturn:
        # 注意：绝不使用/打印 argparse 传入的 message（其中可能带 `--password=<明文>` 等原始入参）
        raise BootstrapError(ARG_PARSE_ERROR_MSG)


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
    """生成传给 psql 的干净 URL 与子进程环境：

    - userinfo 中的 password 拆到子进程 PGPASSWORD（不进 argv），userinfo 只保留解码后重编码的用户名；
    - IPv6 字面量主机保留方括号（含 zone-id，如 `[::1]`、`[fe80::1%25eth0]`），保证重组后仍可重解析；
    - query 中出现 password 键（含空值、无 `=`、编码键名）一律 fail-closed 抛 BootstrapError；
    - userinfo 与 query 中的 user 解码后均拒绝 b2b_login / b2b_ro；
    - fragment 一律丢弃；不打印原始 URL（避免错误信息携带口令材料）。
    """
    if not database_url or not database_url.strip():
        raise BootstrapError("DATABASE_URL 不能为空")
    if any(ch.isspace() for ch in database_url):
        raise BootstrapError("DATABASE_URL 不得包含空白或控制分隔字符")

    env = os.environ.copy()
    try:
        parts = urlsplit(database_url)
        port = parts.port
    except ValueError as exc:
        raise BootstrapError("DATABASE_URL 不是合法的 postgres/postgresql URL（请检查格式与端口）") from exc

    if parts.scheme not in ("postgres", "postgresql"):
        raise BootstrapError("DATABASE_URL scheme 必须为 postgres 或 postgresql")

    userinfo_user = unquote(parts.username) if parts.username is not None else ""
    if userinfo_user in FORBIDDEN_DB_USERS:
        raise BootstrapError("拒绝使用 b2b_login / b2b_ro 应用角色执行引导脚本")

    try:
        query_pairs = parse_qsl(parts.query, keep_blank_values=True, max_num_fields=200)
    except ValueError as exc:
        raise BootstrapError("DATABASE_URL query 参数格式非法") from exc

    for key, value in query_pairs:
        if key.lower() == "password":
            raise BootstrapError(
                "安全拒绝：DATABASE_URL 的 query 参数禁止携带 password；"
                "请改用 userinfo（postgres://user:password@host/db）或 PGPASSWORD / PGPASSFILE 传入数据库口令"
            )
        if key.lower() == "user":
            decoded_q_user = unquote(value)
            if value in FORBIDDEN_DB_USERS or decoded_q_user in FORBIDDEN_DB_USERS:
                raise BootstrapError(
                    "拒绝使用 b2b_login / b2b_ro 应用角色执行引导脚本（含 query user 参数）"
                )

    if parts.password is not None:
        env["PGPASSWORD"] = unquote(parts.password)

    # 重组 netloc：userinfo 只含 percent-encoded 用户名（quote(..., safe="") 不会产生裸 ':' 或 '@'）与 '@'，绝不含口令
    encoded_user = quote(unquote(parts.username), safe="") if parts.username else ""
    userinfo = f"{encoded_user}@" if encoded_user else ""

    # 主机段从 authority（去掉 userinfo 后）原样提取，避免 parts.hostname 丢失 IPv6 方括号、改写 zone-id 大小写
    authority = parts.netloc.rsplit("@", 1)[-1] if parts.netloc else ""
    if authority.startswith("["):
        bracket_end = authority.find("]")
        if bracket_end == -1:
            raise BootstrapError("DATABASE_URL 的 IPv6 主机缺少闭合方括号")
        rest = authority[bracket_end + 1 :]
        if rest and not rest.startswith(":"):
            raise BootstrapError("DATABASE_URL 的主机:端口格式非法")
        host_for_url = authority[: bracket_end + 1]
    else:
        host_for_url = parts.hostname or ""
        if ":" in host_for_url:
            # 防御性兜底：理论上 urlsplit/port 对未加方括号的 IPv6 已抛 ValueError
            host_for_url = f"[{host_for_url}]"
    netloc = f"{userinfo}{host_for_url}"
    if port is not None:
        netloc += f":{port}"

    # query 已确认不含 password 键，保留原样（如 sslmode 等 libpq 参数）；fragment 强制丢弃
    clean_url = urlunsplit((parts.scheme, netloc, parts.path, parts.query, ""))
    return clean_url, env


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
        # psql stderr 不含口令（SQL 文本里只有已校验字符集的 login_name；连接口令在 PGPASSWORD）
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
    try:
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
        os.chmod(path, 0o600)
    except BootstrapError:
        raise
    except OSError as exc:
        raise BootstrapError(f"口令输出文件写入失败：{exc.strerror}") from exc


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


def parse_args(
    argv: list[str] | None = None, env: Mapping[str, str] | None = None
) -> argparse.Namespace:
    """解析 CLI 参数（help 不含环境默认值），parse 完成后统一从 env_map 补齐未显式给出的参数。"""
    env_map = os.environ if env is None else env
    parser = BootstrapArgumentParser(
        description="一次性初始管理员/权限组引导与口令轮换/启用/停用（安全评审稿，不硬编码口令）",
        formatter_class=argparse.HelpFormatter,
        allow_abbrev=False,
    )
    parser.add_argument("action_pos", nargs="?", default=None, choices=ACTIONS, help="动作（显式 CLI 优先于环境变量 ACTION）")
    parser.add_argument("--action", default=None, help=f"动作：{' / '.join(ACTIONS)}（显式 CLI 优先于环境变量 ACTION）")
    parser.add_argument(
        "--database-url",
        default=None,
        help="管理/库属主连接串（未指定时读环境变量 DATABASE_URL；拒绝 b2b_login/b2b_ro，query 禁带 password）",
    )
    parser.add_argument(
        "--login-name",
        default=None,
        help="员工登录名 1..64 位 [A-Za-z0-9._-]（未指定时读环境变量 LOGIN_NAME）",
    )
    parser.add_argument(
        "--group-name",
        default=None,
        help="create 创建的权限组名称（未指定时读环境变量 GROUP_NAME，缺省「初始管理员」）",
    )
    parser.add_argument(
        "--initial-status",
        default=None,
        choices=["active", "disabled"],
        help="create 后初始身份状态（缺省 disabled，须 activate 改密后启用；或读 INITIAL_STATUS）",
    )
    parser.add_argument(
        "--permissions",
        default=None,
        help="create 权限码逗号分隔列表（未指定时读环境变量 PERMISSIONS；缺省为除 settings.credentials.manage 外全部）",
    )
    parser.add_argument(
        "--password-file",
        default=None,
        help="0600 口令文件路径（未指定时读环境变量 PASSWORD_FILE）",
    )
    parser.add_argument(
        "--password-stdin",
        action="store_true",
        default=None,
        help="从标准输入读取一行口令（或环境变量 PASSWORD_STDIN=1）",
    )
    parser.add_argument(
        "--generate-password-to",
        default=None,
        help="生成 192 位随机口令并写入新建的 0600 文件，已存在则拒绝（或读 GENERATED_PASSWORD_FILE）",
    )
    parser.add_argument(
        "--change-ticket",
        default=None,
        help="变更单号/工单号（审计追溯；或读环境变量 CHANGE_TICKET）",
    )
    parser.add_argument(
        "--approved-by",
        default=None,
        help="批准人/执行人标识（写入审计；或读环境变量 APPROVED_BY）",
    )
    parser.add_argument(
        "--actor-user-id",
        default=None,
        help="可选：既有 users.id 作为审计 actor_user_id（或读环境变量 ACTOR_USER_ID）",
    )
    try:
        args = parser.parse_args(argv)
    except argparse.ArgumentError as exc:
        raise BootstrapError(ARG_PARSE_ERROR_MSG) from exc
    return resolve_env_defaults(args, env_map)


def resolve_env_defaults(args: argparse.Namespace, env_map: Mapping[str, str]) -> argparse.Namespace:
    pos_action = args.action_pos or ""
    opt_action = args.action or ""
    if opt_action and opt_action not in ACTIONS:
        raise BootstrapError(f"非法的 --action 值（可选：{' / '.join(ACTIONS)}）")
    if pos_action and opt_action and pos_action != opt_action:
        raise BootstrapError("位置参数动作与 --action 指定的动作不一致，请只指定一种显式动作来源")

    cli_action = pos_action or opt_action
    resolved_action = cli_action or env_map.get("ACTION", "")
    if resolved_action not in ACTIONS:
        raise BootstrapError(
            f"必须指定合法 action（可选：{' / '.join(ACTIONS)}，通过位置参数、--action 或 ACTION 环境变量给出）"
        )
    args.action = resolved_action

    initial_status = args.initial_status if args.initial_status is not None else env_map.get("INITIAL_STATUS", "disabled")
    if initial_status not in ("active", "disabled"):
        raise BootstrapError("initial_status（--initial-status / INITIAL_STATUS）仅接受 active 或 disabled")
    args.initial_status = initial_status

    env_backed_str_fields = (
        ("database_url", "DATABASE_URL", ""),
        ("login_name", "LOGIN_NAME", ""),
        ("group_name", "GROUP_NAME", "初始管理员"),
        ("permissions", "PERMISSIONS", ""),
        ("password_file", "PASSWORD_FILE", ""),
        ("generate_password_to", "GENERATED_PASSWORD_FILE", ""),
        ("change_ticket", "CHANGE_TICKET", ""),
        ("approved_by", "APPROVED_BY", ""),
        ("actor_user_id", "ACTOR_USER_ID", ""),
    )
    for field, env_key, fallback in env_backed_str_fields:
        if getattr(args, field) is None:
            setattr(args, field, env_map.get(env_key, fallback))

    if args.password_stdin is None:
        args.password_stdin = env_map.get("PASSWORD_STDIN", "").lower() in ("1", "true", "yes")
    else:
        args.password_stdin = bool(args.password_stdin)
    return args


def run_bootstrap_main(argv: list[str]) -> int:
    script_dir = Path(__file__).resolve().parent
    sql_file = script_dir / "bootstrap_initial_admin.sql"

    tmp_dir: str | None = None
    raw_password: bytes | None = None
    try:
        args = parse_args(argv)
        action = args.action
        if not args.database_url:
            raise BootstrapError("必须显式提供 DATABASE_URL（或 --database-url，禁止 b2b_login / b2b_ro）")
        if not sql_file.is_file():
            raise BootstrapError(f"找不到 SQL 文件：{sql_file}")

        login_name = args.login_name
        if not LOGIN_NAME_RE.fullmatch(login_name):
            raise BootstrapError("login_name 非法：须为 1..64 位 [A-Za-z0-9._-] 且以字母或数字开头")
        if args.actor_user_id and not re.fullmatch(r"[1-9][0-9]*", args.actor_user_id):
            raise BootstrapError("actor_user_id 若提供必须为正整数")

        # 在任何口令处理/外部子进程调用之前先校验连接串（含 query password fail-closed 拒绝）
        psql_url, psql_env = psql_url_and_env(args.database_url)
        change_ticket = args.change_ticket or f"BOOTSTRAP-{secrets.token_hex(4).upper()}"
        if not TICKET_RE.fullmatch(change_ticket):
            raise BootstrapError("change_ticket 须为 1..64 位 [A-Za-z0-9._-]")
        approved_by = args.approved_by or f"cli:{getpass.getuser()}"
        if not approved_by.strip() or len(approved_by) > 128 or any(
            unicodedata.category(c).startswith("C") for c in approved_by
        ):
            raise BootstrapError("approved_by 非法（须为 1..128 字符且不含控制字符）")
        if args.permissions and not PERMISSIONS_CSV_RE.fullmatch(args.permissions):
            raise BootstrapError("permissions 仅允许小写字母/数字/点/下划线/逗号分隔的权限码")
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
            f"group_name={group_name}",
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
        try:
            proc = subprocess.run(
                cmd,
                env=psql_env,
                capture_output=True,
                text=True,
                timeout=90,
                check=False,
            )
        except subprocess.TimeoutExpired as exc:
            # 客户端进程已被 subprocess.run 终止，未确认服务端提交；退出码 1（绝不误报为 2）
            raise BootstrapError("数据库客户端执行超时已终止（未确认提交，请核查数据库后重试）") from exc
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
            # SQL 事务已提交后再写口令文件；只有「库已提交但口令文件落盘失败」才允许退出码 2。
            try:
                write_new_password_file(generated_path, raw_password)
            except BootstrapError as exc:
                print(
                    f"严重告警：数据库事务已提交（identity_id={summary.get('identity_id')}），但口令文件写入失败：{exc}。"
                    "为避免口令不可知账号残留，请立即用 rotate-password 重设或 disable 停用该账号！",
                    file=sys.stderr,
                )
                return 2
            print(
                f"随机初始口令已写入新建的 0600 文件（不在终端/日志回显口令）：{generated_path}",
                file=sys.stderr,
            )
        raw_password = None
        return 0
    except BootstrapError as exc:
        print(f"FAIL {exc}", file=sys.stderr)
        return 1
    except json.JSONDecodeError:
        print("FAIL 解析数据库返回摘要失败（非预期 JSON）", file=sys.stderr)
        return 1
    except subprocess.TimeoutExpired:
        print("FAIL 数据库客户端执行超时已终止（未确认提交，请核查数据库后重试）", file=sys.stderr)
        return 1
    except OSError as exc:
        print(f"FAIL 本地系统调用失败：{exc.strerror or 'OS 错误'}", file=sys.stderr)
        return 1
    except Exception:
        # 兜底 fail-closed：任何未预期异常都返回 1 且不回显异常详情/堆栈（防止异常文本夹带敏感参数）。
        # SystemExit 继承 BaseException（不属于 Exception），故 --help/-h 的 SystemExit(0) 仍正常退出 0。
        print("FAIL 执行遇到未预期错误，已安全终止（退出码 1，不回显内部异常详情）", file=sys.stderr)
        return 1
    finally:
        raw_password = None
        if tmp_dir:
            shutil.rmtree(tmp_dir, ignore_errors=True)


def main(argv: list[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:]) if argv is None else list(argv)
    return run_bootstrap_main(raw_argv)


if __name__ == "__main__":
    sys.exit(main())
