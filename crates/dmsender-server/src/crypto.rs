use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use dmsender_core::{AppError, AppResult, Credentials};
use rand::RngCore;
use sha2::{Digest, Sha256};

const ENC_PREFIX: &str = "v1:";
const NONCE_LEN: usize = 12;

/// 服务端密码哈希与 B 站凭据 AES-256-GCM 静态加密工具
#[derive(Clone)]
pub struct CryptoService {
    cipher: Aes256Gcm,
}

impl CryptoService {
    pub fn new(master_key: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"dmsender-credentials-v1:");
        hasher.update(master_key.as_bytes());
        let key_bytes = hasher.finalize();
        let cipher = Aes256Gcm::new_from_slice(&key_bytes).expect("SHA-256 output is 32 bytes");
        Self { cipher }
    }

    /// 加密 B 站凭据为 `v1:<base64(nonce || ciphertext)>`
    pub fn encrypt_credentials(&self, creds: &Credentials) -> AppResult<String> {
        let plaintext = serde_json::to_vec(creds)?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = self
            .cipher
            .encrypt(nonce, plaintext.as_ref())
            .map_err(|_| AppError::Io(std::io::Error::other("凭据加密失败")))?;

        let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ciphertext);
        Ok(format!("{ENC_PREFIX}{}", BASE64.encode(combined)))
    }

    /// 解密数据库中保存的 B 站凭据
    pub fn decrypt_credentials(&self, encoded: &str) -> AppResult<Credentials> {
        let payload = encoded
            .strip_prefix(ENC_PREFIX)
            .ok_or_else(|| AppError::Io(std::io::Error::other("未知的凭据密文格式")))?;
        let combined = BASE64
            .decode(payload)
            .map_err(|_| AppError::Io(std::io::Error::other("凭据密文 Base64 解码失败")))?;

        if combined.len() <= NONCE_LEN {
            return Err(AppError::Io(std::io::Error::other("凭据密文长度无效")));
        }

        let (nonce_bytes, ciphertext) = combined.split_at(NONCE_LEN);
        let nonce = Nonce::from_slice(nonce_bytes);

        let plaintext = self.cipher.decrypt(nonce, ciphertext).map_err(|_| {
            AppError::Unauthorized("凭据解密失败（可能是 DMSENDER_MASTER_KEY 已变更）".to_string())
        })?;

        let creds: Credentials = serde_json::from_slice(&plaintext)?;
        Ok(creds)
    }

    /// 生成脱敏展示字符串（前端仅展示首尾少量字符，绝不回传明文）
    pub fn mask_sessdata(raw: &str) -> String {
        let chars: Vec<char> = raw.trim().chars().collect();
        if chars.len() <= 8 {
            return "****".to_string();
        }
        let head: String = chars.iter().take(4).collect();
        let tail: String = chars
            .iter()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{head}****{tail}")
    }

    /// 使用 Argon2id 哈希用户登录密码
    pub fn hash_password(password: &str) -> AppResult<String> {
        let salt = SaltString::generate(&mut rand::rngs::OsRng);
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| AppError::Io(std::io::Error::other(format!("密码哈希失败: {e}"))))?;
        Ok(hash.to_string())
    }

    /// 校验用户登录密码
    pub fn verify_password(password: &str, stored_hash: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(stored_hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip_and_wrong_key() {
        let crypto = CryptoService::new("test-master-key-1");
        let creds = Credentials::new("my_secret_sessdata_123456", "my_csrf_token");
        let enc = crypto.encrypt_credentials(&creds).unwrap();
        assert!(enc.starts_with("v1:"));
        assert!(!enc.contains("my_secret_sessdata"));

        let dec = crypto.decrypt_credentials(&enc).unwrap();
        assert_eq!(dec, creds);

        let wrong = CryptoService::new("other-key");
        assert!(wrong.decrypt_credentials(&enc).is_err());
    }

    #[test]
    fn test_password_hash_and_mask() {
        let hash = CryptoService::hash_password("S3cur3P@ss!").unwrap();
        assert!(CryptoService::verify_password("S3cur3P@ss!", &hash));
        assert!(!CryptoService::verify_password("wrong", &hash));
        assert_eq!(
            CryptoService::mask_sessdata("abcdefgh12345678"),
            "abcd****5678"
        );
        assert_eq!(CryptoService::mask_sessdata("short"), "****");
    }
}
