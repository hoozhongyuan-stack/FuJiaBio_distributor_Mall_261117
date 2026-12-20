//! 口令与令牌基元（纯计算，无 IO）。
//!
//! 口径（PRD §14.2、ADR-003）：
//! - 口令只保存 Argon2id 摘要，明文不落库、不写日志；
//! - 会话令牌是 256 位随机不透明串，库里只存 sha256 摘要，明文只在登录响应里出现一次。

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use sha2::{Digest, Sha256};

use crate::AppError;

/// 生成 Argon2id 口令摘要（含随机盐）。落库格式即 PHC 字符串。
pub fn hash_password(plain: &str) -> Result<String, AppError> {
    let mut salt_bytes = [0u8; 16];
    getrandom::getrandom(&mut salt_bytes)
        .map_err(|err| AppError::Internal(format!("随机源不可用：{err}")))?;
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|err| AppError::Internal(format!("盐编码失败：{err}")))?;
    Argon2::default()
        .hash_password(plain.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| AppError::Internal(format!("口令摘要失败：{err}")))
}

/// 校验口令。摘要格式非法按「不匹配」处理，不把解析细节回给客户端。
pub fn verify_password(plain: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(plain.as_bytes(), &parsed)
        .is_ok()
}

/// 生成会话令牌明文：32 字节随机数的十六进制串（64 字符）。
pub fn generate_session_token() -> Result<String, AppError> {
    use std::fmt::Write as _;

    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| AppError::Internal(format!("随机源不可用：{err}")))?;

    let mut token = String::with_capacity(64);
    for byte in bytes {
        // 写入 String 不会失败。
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

/// 令牌摘要：库里只存它，明文不进数据库。
#[must_use]
pub fn session_token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// 任意字节串的 sha256 十六进制摘要（文件指纹等非凭据用途）。
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        // 写入 String 不会失败。
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// 规范化参数摘要（请求级幂等）：对 `parts` 依次做长度前缀拼接后取 sha256 十六进制。
///
/// 长度前缀避免 `["ab","c"]` 与 `["a","bc"]` 摘要相同。
#[must_use]
pub fn request_digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hashes_verify_and_never_store_plaintext() {
        let hash = hash_password("S3cret!密码").expect("摘要成功");

        assert!(hash.starts_with("$argon2id$"), "必须是 Argon2id：{hash}");
        assert!(!hash.contains("S3cret"));
        assert!(verify_password("S3cret!密码", &hash));
        assert!(!verify_password("wrong", &hash));
    }

    #[test]
    fn malformed_hash_is_treated_as_mismatch() {
        assert!(!verify_password("whatever", "not-a-phc-string"));
    }

    #[test]
    fn request_digest_is_stable_and_separates_adjacent_parts() {
        assert_eq!(
            request_digest(&["XS", "2026-12-17"]),
            request_digest(&["XS", "2026-12-17"])
        );
        assert_ne!(request_digest(&["ab", "c"]), request_digest(&["a", "bc"]));
        assert_eq!(request_digest(&["XS"]).len(), 64);
    }

    #[test]
    fn tokens_are_unique_and_hash_to_stable_digests() {
        let first = generate_session_token().unwrap();
        let second = generate_session_token().unwrap();

        assert_eq!(first.len(), 64);
        assert_ne!(first, second, "令牌必须来自随机源");
        assert_eq!(session_token_hash(&first), session_token_hash(&first));
        assert_eq!(session_token_hash(&first).len(), 32);
        assert_ne!(session_token_hash(&first), session_token_hash(&second));
    }
}
