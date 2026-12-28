//! 应用凭据的 AEAD 加解密基元（纯计算，无 IO）。
//!
//! 算法复用仓库既有依赖 `ring` 的 `AES_256_GCM`（与微信支付回调解密同一实现），
//! 不自造加密算法：
//! - 每条密文带随机 12 字节 nonce 与 16 字节认证标签；
//! - AAD 绑定凭据名称，防止把一行密文挪到另一凭据名下解密；
//! - 密文行记录 `key_version`，主密钥来自部署侧环境变量注入的密钥环，
//!   轮换时旧版本密钥可继续解密既有行，新写入使用当前 active 版本；
//! - 主密钥只在内存中，`Debug` 不输出密钥字节，错误信息不携带密钥/明文。

use std::collections::BTreeMap;

use ring::aead;

use crate::AppError;

/// 主密钥字节长度（AES-256）。
pub const SECRET_KEY_BYTES: usize = 32;
/// nonce 字节长度（AES-GCM 标准 96-bit nonce）。
pub const SECRET_NONCE_BYTES: usize = 12;
/// 密钥版本号最小值（与库层 `key_version > 0` 对齐）。
pub const SECRET_KEY_VERSION_MIN: i16 = 1;

/// 一次加密产出的密文行（对应 `app_secrets` 的密文字段）。
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptedSecret {
    pub cipher_text: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
}

impl std::fmt::Debug for EncryptedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedSecret")
            .field("cipher_text_len", &self.cipher_text.len())
            .field("nonce_len", &self.nonce.len())
            .field("key_version", &self.key_version)
            .finish()
    }
}

/// 主密钥环（按版本号索引）与当前 active 版本。
#[derive(Clone)]
pub struct SecretCipher {
    active_version: i16,
    keys: BTreeMap<i16, [u8; SECRET_KEY_BYTES]>,
}

impl std::fmt::Debug for SecretCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretCipher")
            .field("active_version", &self.active_version)
            .field("key_versions", &self.keys.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl SecretCipher {
    /// 构造密钥环；`keys` 至少包含 `active_version`，版本号必须为正且不重复。
    pub fn new(
        active_version: i16,
        keys: impl IntoIterator<Item = (i16, [u8; SECRET_KEY_BYTES])>,
    ) -> Result<Self, AppError> {
        if active_version < SECRET_KEY_VERSION_MIN {
            return Err(AppError::Internal("凭据主密钥版本必须为正整数".to_owned()));
        }
        let mut map = BTreeMap::new();
        for (version, key) in keys {
            if version < SECRET_KEY_VERSION_MIN {
                return Err(AppError::Internal("凭据主密钥版本必须为正整数".to_owned()));
            }
            if map.insert(version, key).is_some() {
                return Err(AppError::Internal(format!("凭据主密钥版本重复：{version}")));
            }
        }
        if !map.contains_key(&active_version) {
            return Err(AppError::Internal(format!(
                "凭据主密钥环缺少当前版本 {active_version}"
            )));
        }
        Ok(Self {
            active_version,
            keys: map,
        })
    }

    /// 单密钥便捷构造（本地/测试与默认单版本部署）。
    pub fn from_single_key(version: i16, key: [u8; SECRET_KEY_BYTES]) -> Result<Self, AppError> {
        Self::new(version, [(version, key)])
    }

    #[must_use]
    pub fn active_version(&self) -> i16 {
        self.active_version
    }

    /// 密钥环内全部版本（升序），供启动日志/自检使用（不含密钥内容）。
    #[must_use]
    pub fn key_versions(&self) -> Vec<i16> {
        self.keys.keys().copied().collect()
    }

    /// 使用当前 active 版本加密。`name` 作为 AAD 绑定凭据名称。
    pub fn encrypt(&self, name: &str, plaintext: &str) -> Result<EncryptedSecret, AppError> {
        if plaintext.is_empty() {
            return Err(AppError::Validation(vec![crate::FieldError::new(
                name,
                "凭据内容不能为空",
            )]));
        }
        let key = self
            .keys
            .get(&self.active_version)
            .ok_or_else(|| AppError::Internal("凭据主密钥环不完整".to_owned()))?;
        let mut nonce = [0u8; SECRET_NONCE_BYTES];
        getrandom::getrandom(&mut nonce)
            .map_err(|_| AppError::Internal("凭据加密随机源不可用".to_owned()))?;

        let unbound = aead::UnboundKey::new(&aead::AES_256_GCM, key)
            .map_err(|_| AppError::Internal("凭据加密密钥初始化失败".to_owned()))?;
        let sealing = aead::LessSafeKey::new(unbound);
        let nonce_ref = aead::Nonce::assume_unique_for_key(nonce);
        let mut in_out = plaintext.as_bytes().to_vec();
        sealing
            .seal_in_place_append_tag(nonce_ref, aead::Aad::from(name.as_bytes()), &mut in_out)
            .map_err(|_| AppError::Internal("凭据加密失败".to_owned()))?;

        Ok(EncryptedSecret {
            cipher_text: in_out,
            nonce: nonce.to_vec(),
            key_version: self.active_version,
        })
    }

    /// 按密文行的 `key_version` 解密；版本不存在、密钥不符、AAD 不符或密文被改动均失败。
    pub fn decrypt(
        &self,
        name: &str,
        cipher_text: &[u8],
        nonce: &[u8],
        key_version: i16,
    ) -> Result<String, AppError> {
        let key = self
            .keys
            .get(&key_version)
            .ok_or_else(|| AppError::Internal("凭据解密失败".to_owned()))?;
        let nonce: [u8; SECRET_NONCE_BYTES] = nonce
            .try_into()
            .map_err(|_| AppError::Internal("凭据解密失败".to_owned()))?;
        let unbound = aead::UnboundKey::new(&aead::AES_256_GCM, key)
            .map_err(|_| AppError::Internal("凭据解密失败".to_owned()))?;
        let opening = aead::LessSafeKey::new(unbound);
        let nonce_ref = aead::Nonce::assume_unique_for_key(nonce);
        let mut in_out = cipher_text.to_vec();
        let plain = opening
            .open_in_place(nonce_ref, aead::Aad::from(name.as_bytes()), &mut in_out)
            .map_err(|_| AppError::Internal("凭据解密失败".to_owned()))?;
        String::from_utf8(plain.to_vec()).map_err(|_| AppError::Internal("凭据解密失败".to_owned()))
    }
}

/// 掩码：只保留末 4 个字符，其余替换为 `****`；长度不超过 4 时全部隐藏。
///
/// 口径示例：`abcd1234` → `****1234`（S7 后台只回显掩码，永不回显明文）。
#[must_use]
pub fn mask_secret(plain: &str) -> String {
    let chars: Vec<char> = plain.chars().collect();
    if chars.len() <= 4 {
        return "****".to_owned();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("****{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cipher(version: i16, seed: u8) -> SecretCipher {
        SecretCipher::from_single_key(version, [seed; SECRET_KEY_BYTES]).expect("构造密钥环")
    }

    #[test]
    fn encrypt_then_decrypt_roundtrip_keeps_key_version_and_hides_plaintext() {
        let cipher = cipher(3, 7);
        let plaintext = "sk-live-secret-value-0001";
        let encrypted = cipher
            .encrypt("miniprogram_app_secret", plaintext)
            .expect("加密");

        assert_eq!(encrypted.key_version, 3);
        assert_eq!(encrypted.nonce.len(), SECRET_NONCE_BYTES);
        assert!(encrypted.cipher_text.len() > plaintext.len());
        assert!(
            !encrypted
                .cipher_text
                .windows(plaintext.len())
                .any(|window| window == plaintext.as_bytes()),
            "密文中不得出现明文"
        );
        assert!(!format!("{encrypted:?}").contains(plaintext));
        assert!(!format!("{cipher:?}").contains("7, 7"));

        let decrypted = cipher
            .decrypt(
                "miniprogram_app_secret",
                &encrypted.cipher_text,
                &encrypted.nonce,
                encrypted.key_version,
            )
            .expect("解密");
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn wrong_key_and_tampering_and_wrong_name_fail() {
        let active = cipher(1, 1);
        let encrypted = active
            .encrypt("amap_key", "amap-secret-1234")
            .expect("加密");

        let wrong_key = cipher(1, 2);
        assert!(
            wrong_key
                .decrypt(
                    "amap_key",
                    &encrypted.cipher_text,
                    &encrypted.nonce,
                    encrypted.key_version
                )
                .is_err(),
            "错误主密钥必须解密失败"
        );
        assert!(
            active
                .decrypt(
                    "amap_security_code",
                    &encrypted.cipher_text,
                    &encrypted.nonce,
                    encrypted.key_version
                )
                .is_err(),
            "AAD 绑定名称，换凭据名必须解密失败"
        );
        let mut tampered = encrypted.cipher_text.clone();
        tampered[0] ^= 0x01;
        assert!(
            active
                .decrypt(
                    "amap_key",
                    &tampered,
                    &encrypted.nonce,
                    encrypted.key_version
                )
                .is_err(),
            "密文被篡改必须解密失败"
        );
        assert!(
            active
                .decrypt("amap_key", &encrypted.cipher_text, &encrypted.nonce, 9)
                .is_err(),
            "未知密钥版本必须解密失败"
        );
    }

    #[test]
    fn rotation_keeps_old_versions_decryptable_and_uses_active_for_new_writes() {
        let old = SecretCipher::from_single_key(1, [9; SECRET_KEY_BYTES]).expect("旧密钥");
        let old_row = old.encrypt("amap_key", "old-secret-9999").expect("旧密文");

        let rotated =
            SecretCipher::new(2, [(1, [9; SECRET_KEY_BYTES]), (2, [5; SECRET_KEY_BYTES])])
                .expect("轮换密钥环");
        assert_eq!(rotated.active_version(), 2);
        assert_eq!(rotated.key_versions(), vec![1, 2]);
        assert_eq!(
            rotated
                .decrypt(
                    "amap_key",
                    &old_row.cipher_text,
                    &old_row.nonce,
                    old_row.key_version
                )
                .expect("旧版本仍可解密"),
            "old-secret-9999"
        );
        let new_row = rotated
            .encrypt("amap_key", "new-secret-8888")
            .expect("新密文");
        assert_eq!(new_row.key_version, 2);
        assert_ne!(new_row.nonce, old_row.nonce);
    }

    #[test]
    fn nonces_are_random_and_mask_never_reveals_short_secrets() {
        let cipher = cipher(1, 3);
        let first = cipher.encrypt("amap_key", "same-secret").expect("加密");
        let second = cipher.encrypt("amap_key", "same-secret").expect("加密");
        assert_ne!(first.nonce, second.nonce, "每次加密必须使用新随机 nonce");
        assert_ne!(first.cipher_text, second.cipher_text);

        assert_eq!(mask_secret("abcd1234"), "****1234");
        assert_eq!(mask_secret("abc"), "****");
        assert_eq!(mask_secret("abcd"), "****");
        assert!(!mask_secret("abcd1234").contains("abcd1"));
    }

    #[test]
    fn empty_plaintext_and_invalid_keyring_are_rejected() {
        let cipher = cipher(1, 1);
        assert!(cipher.encrypt("amap_key", "").is_err());
        assert!(SecretCipher::from_single_key(0, [1; SECRET_KEY_BYTES]).is_err());
        assert!(
            SecretCipher::new(2, [(1, [1; SECRET_KEY_BYTES])]).is_err(),
            "active 版本必须存在于密钥环"
        );
        assert!(
            SecretCipher::new(1, [(1, [1; SECRET_KEY_BYTES]), (1, [2; SECRET_KEY_BYTES])]).is_err(),
            "版本号不得重复"
        );
    }
}
