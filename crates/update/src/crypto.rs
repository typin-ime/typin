//! SHA-256 與 ECDSA P-256 簽章，都交給 Windows 內建的實作（CNG），不自己寫密碼學。

use std::fmt;
use std::io;
use std::ptr;
use std::str::FromStr;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ECCPRIVATE_BLOB, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_KEY_HANDLE,
    BCRYPT_SHA256_ALG_HANDLE, BCryptDestroyKey, BCryptExportKey, BCryptFinalizeKeyPair,
    BCryptGenerateKeyPair, BCryptHash, BCryptImportKeyPair, BCryptSignHash, BCryptVerifySignature,
};
use windows_sys::core::PCWSTR;

use crate::{from_hex, to_hex};

/// P-256 的座標、純量與 SHA-256 都是 32 bytes。
const LEN: usize = 32;
/// CNG 金鑰格式的檔頭：4 bytes 的種類，接著 4 bytes 的 [`LEN`]。
const HEADER: usize = 8;
const PUBLIC_MAGIC: u32 = 0x3153_4345; // "ECS1"
const PRIVATE_MAGIC: u32 = 0x3253_4345; // "ECS2"

pub type Hash = [u8; LEN];

pub fn sha256(bytes: &[u8]) -> Hash {
    let mut out = [0; LEN];
    let len = u32::try_from(bytes.len()).expect("files are far smaller than 4 GB");
    // SAFETY: 兩個緩衝區的長度都照實傳入；SHA-256 不用密鑰。
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            ptr::null(),
            0,
            bytes.as_ptr(),
            len,
            out.as_mut_ptr(),
            LEN as u32,
        )
    };
    // 系統內建的演算法、固定的長度，失敗代表系統壞了；不能帶著錯的雜湊繼續。
    check(status).expect("SHA-256 is always available");
    out
}

/// 驗章用的公鑰。
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey([u8; LEN * 2]);

impl PublicKey {
    /// `signature` 是不是對應的私鑰替 `message` 簽的。任何錯誤都當作不是。
    pub fn verifies(&self, message: &[u8], signature: &Signature) -> bool {
        let Ok(key) = Key::import(BCRYPT_ECCPUBLIC_BLOB, PUBLIC_MAGIC, &self.0) else {
            return false;
        };
        let hash = sha256(message);
        // SAFETY: 金鑰有效；雜湊與簽章的長度照實傳入。
        let status = unsafe {
            BCryptVerifySignature(
                key.0,
                ptr::null(),
                hash.as_ptr(),
                LEN as u32,
                signature.0.as_ptr(),
                signature.0.len() as u32,
                0,
            )
        };
        status == 0
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&to_hex(&self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

impl FromStr for PublicKey {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        from_hex(text).map(Self).ok_or("不是公鑰")
    }
}

/// 簽章用的私鑰。沒有 `Debug`，不會不小心印出來。
pub struct PrivateKey([u8; LEN * 3]);

impl PrivateKey {
    /// 用系統的亂數產生一把新的。
    pub fn generate() -> io::Result<Self> {
        let mut handle: BCRYPT_KEY_HANDLE = ptr::null_mut();
        // SAFETY: `handle` 是有效的輸出位置；成功後由 `Key` 釋放。
        check(unsafe { BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut handle, 256, 0) })?;
        let key = Key(handle);
        // SAFETY: 剛產生、還沒完成的金鑰。
        check(unsafe { BCryptFinalizeKeyPair(key.0, 0) })?;
        let mut blob = [0; HEADER + LEN * 3];
        let mut written = 0;
        // SAFETY: 緩衝區長度照實傳入。
        check(unsafe {
            BCryptExportKey(
                key.0,
                ptr::null_mut(),
                BCRYPT_ECCPRIVATE_BLOB,
                blob.as_mut_ptr(),
                blob.len() as u32,
                &mut written,
                0,
            )
        })?;
        if written as usize != blob.len() {
            return Err(io::Error::other("unexpected key size"));
        }
        let mut parts = [0; LEN * 3];
        parts.copy_from_slice(&blob[HEADER..]);
        Ok(Self(parts))
    }

    pub fn public(&self) -> PublicKey {
        let mut public = [0; LEN * 2];
        public.copy_from_slice(&self.0[..LEN * 2]);
        PublicKey(public)
    }

    pub fn sign(&self, message: &[u8]) -> io::Result<Signature> {
        let key = Key::import(BCRYPT_ECCPRIVATE_BLOB, PRIVATE_MAGIC, &self.0)?;
        let hash = sha256(message);
        let mut signature = [0; LEN * 2];
        let mut written = 0;
        // SAFETY: 金鑰有效；兩個緩衝區的長度照實傳入。
        check(unsafe {
            BCryptSignHash(
                key.0,
                ptr::null(),
                hash.as_ptr(),
                LEN as u32,
                signature.as_mut_ptr(),
                signature.len() as u32,
                &mut written,
                0,
            )
        })?;
        if written as usize != signature.len() {
            return Err(io::Error::other("unexpected signature size"));
        }
        Ok(Signature(signature))
    }

    /// 存成檔案的內容。只給保存私鑰用。
    pub fn to_secret_text(&self) -> String {
        to_hex(&self.0)
    }
}

impl FromStr for PrivateKey {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        from_hex(text).map(Self).ok_or("不是私鑰")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature([u8; LEN * 2]);

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&to_hex(&self.0))
    }
}

impl FromStr for Signature {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        from_hex(text).map(Self).ok_or("不是簽章")
    }
}

/// CNG 的金鑰，用完釋放。
struct Key(BCRYPT_KEY_HANDLE);

impl Key {
    fn import(kind: PCWSTR, magic: u32, parts: &[u8]) -> io::Result<Self> {
        let mut blob = Vec::with_capacity(HEADER + parts.len());
        blob.extend(magic.to_le_bytes());
        blob.extend((LEN as u32).to_le_bytes());
        blob.extend(parts);
        let mut handle: BCRYPT_KEY_HANDLE = ptr::null_mut();
        // SAFETY: `kind` 是以 0 結尾的常數；`blob` 的長度照實傳入；成功後由 `Key` 釋放。
        check(unsafe {
            BCryptImportKeyPair(
                BCRYPT_ECDSA_P256_ALG_HANDLE,
                ptr::null_mut(),
                kind,
                &mut handle,
                blob.as_ptr(),
                blob.len() as u32,
                0,
            )
        })?;
        Ok(Self(handle))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: 由 CNG 建立、只在這裡釋放一次。
        unsafe { BCryptDestroyKey(self.0) };
    }
}

fn check(status: i32) -> io::Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("CNG 錯誤 {status:#010x}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_standard_example() {
        assert_eq!(
            to_hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            to_hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// RFC 6979 附錄 A.2.5 的公鑰與簽章：和別的實作相容，不只是自己驗自己。
    #[test]
    fn a_signature_from_the_standard_is_accepted() {
        let key: PublicKey = concat!(
            "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6",
            "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"
        )
        .parse()
        .unwrap();
        let signature: Signature = concat!(
            "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716",
            "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8"
        )
        .parse()
        .unwrap();
        assert!(key.verifies(b"sample", &signature));
        assert!(!key.verifies(b"Sample", &signature));
    }

    #[test]
    fn only_the_matching_key_and_message_verify() {
        let key = PrivateKey::generate().unwrap();
        let signature = key.sign("清單".as_bytes()).unwrap();
        assert!(key.public().verifies("清單".as_bytes(), &signature));
        assert!(!key.public().verifies("清单".as_bytes(), &signature));
        let other = PrivateKey::generate().unwrap();
        assert!(!other.public().verifies("清單".as_bytes(), &signature));
        for i in 0..signature.0.len() {
            let mut changed = signature.clone();
            changed.0[i] ^= 1;
            assert!(!key.public().verifies("清單".as_bytes(), &changed), "{i}");
        }
        assert!(
            !key.public()
                .verifies("清單".as_bytes(), &Signature([0; 64]))
        );
    }

    #[test]
    fn a_saved_key_still_signs() {
        let key = PrivateKey::generate().unwrap();
        let saved: PrivateKey = key.to_secret_text().parse().unwrap();
        let signature = saved.sign(b"x").unwrap();
        assert!(key.public().verifies(b"x", &signature));
        let public: PublicKey = key.public().to_string().parse().unwrap();
        assert_eq!(public, key.public());
        assert!("abc".parse::<PrivateKey>().is_err());
        assert!("zz".repeat(64).parse::<PublicKey>().is_err());
    }

    #[test]
    fn a_point_that_is_not_on_the_curve_is_not_a_key() {
        let key = PublicKey([1; 64]);
        let signature = PrivateKey::generate().unwrap().sign(b"x").unwrap();
        assert!(!key.verifies(b"x", &signature));
    }
}
