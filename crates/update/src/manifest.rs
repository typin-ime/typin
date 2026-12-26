//! 一次發布的檔案清單。
//!
//! ```text
//! signature <十六進位簽章>
//! format 1
//! serial 2026122601
//! file base.dict 23210349 <SHA-256>
//! pack anime-games anime-games-zelda.txt 5210 <SHA-256>
//! ```
//!
//! 簽章涵蓋第一行之後的每個位元組。`signature` 與 `format` 這兩行以後也不變，
//! 舊程式才看得懂「這份清單需要新版程式」。

/// 清單的檔名。
pub const MANIFEST: &str = "manifest.txt";
/// 清單最多這麼大；還沒驗章的東西不多收。
pub const MAX_MANIFEST: usize = 1 << 20;
/// 一個資料檔最多這麼大。
pub const MAX_FILE: usize = 200 << 20;

#[cfg(windows)]
const SIGNATURE: &str = "signature ";
/// 這個程式看得懂的清單與資料檔。資料檔的格式改到舊程式讀不懂時加一。
const FORMAT: u32 = 1;

/// 一個檔案。名稱同時是下載網址的最後一段與本機的檔名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub size: usize,
    pub sha256: [u8; 32],
}

#[cfg(windows)]
impl Entry {
    pub fn new(name: &str, bytes: &[u8]) -> Self {
        Self {
            name: name.into(),
            size: bytes.len(),
            sha256: crate::crypto::sha256(bytes),
        }
    }

    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() == self.size && crate::crypto::sha256(bytes) == self.sha256
    }
}

/// 主題詞庫的一個檔案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFile {
    /// 同一個群組的檔案一起安裝；這是群組的資料夾名稱。
    pub group: String,
    pub file: Entry,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// 越新的發布越大：年月日加兩位數的當天第幾次，例如 2026122601。
    pub serial: u64,
    /// 詞庫、模型等資料檔，以及它們的授權說明。
    pub files: Vec<Entry>,
    pub packs: Vec<PackFile>,
}

/// 清單不能用的原因。
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    /// 沒有簽章，或不是我們簽的。
    Signature,
    /// 簽章是對的，但要更新的程式才看得懂。
    NewerFormat,
    /// 簽章是對的，內容卻不合格式。
    Malformed,
}

impl Manifest {
    fn body(&self) -> String {
        let hex = crate::to_hex;
        let mut out = format!("format {FORMAT}\nserial {}\n", self.serial);
        for Entry { name, size, sha256 } in &self.files {
            out += &format!("file {name} {size} {}\n", hex(sha256));
        }
        for PackFile { group, file } in &self.packs {
            let Entry { name, size, sha256 } = file;
            out += &format!("pack {group} {name} {size} {}\n", hex(sha256));
        }
        out
    }

    fn parse(body: &str) -> Option<Self> {
        let mut lines = body.lines().skip(1);
        let mut manifest = Self {
            serial: lines.next()?.strip_prefix("serial ")?.parse().ok()?,
            ..Self::default()
        };
        for line in lines {
            let fields: Vec<&str> = line.split(' ').collect();
            match fields[..] {
                ["file", name, size, sha256] => manifest.files.push(entry(name, size, sha256)?),
                ["pack", group, name, size, sha256] => manifest.packs.push(PackFile {
                    group: safe_name(group)?,
                    file: entry(name, size, sha256)?,
                }),
                _ => return None,
            }
        }
        Some(manifest)
    }
}

#[cfg(windows)]
impl Manifest {
    /// 簽好、可以發布的清單。檔名不能用時失敗，不會發布出沒人能裝的清單。
    pub fn sign(&self, key: &crate::crypto::PrivateKey) -> std::io::Result<String> {
        let body = self.body();
        if Self::parse(&body).as_ref() != Some(self) {
            return Err(std::io::Error::other("清單裡有不能用的檔名或太大的檔案"));
        }
        Ok(format!("{SIGNATURE}{}\n{body}", key.sign(body.as_bytes())?))
    }

    /// 驗章之後才讀內容；`keys` 裡任何一把簽的都算數。
    pub fn open(bytes: &[u8], keys: &[crate::crypto::PublicKey]) -> Result<Self, Rejected> {
        let signed = |bytes| {
            let text = std::str::from_utf8(bytes).ok()?;
            let (first, body) = text.split_once('\n')?;
            let signature = first.strip_prefix(SIGNATURE)?.parse().ok()?;
            let ours = keys.iter().any(|k| k.verifies(body.as_bytes(), &signature));
            ours.then_some(body)
        };
        let body = signed(bytes).ok_or(Rejected::Signature)?;
        let format = body.lines().next().and_then(|l| l.strip_prefix("format "));
        match format.and_then(|f| f.parse::<u32>().ok()) {
            Some(FORMAT) => Self::parse(body).ok_or(Rejected::Malformed),
            Some(newer) if newer > FORMAT => Err(Rejected::NewerFormat),
            _ => Err(Rejected::Malformed),
        }
    }
}

fn entry(name: &str, size: &str, sha256: &str) -> Option<Entry> {
    Some(Entry {
        name: safe_name(name)?,
        size: size.parse().ok().filter(|&size| size <= MAX_FILE)?,
        sha256: crate::from_hex(sha256)?,
    })
}

/// 只能是單純的檔名：不能有路徑，也不必在網址裡轉換。
fn safe_name(name: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let ok = name.bytes().all(plain) && !name.starts_with('.') && !name.ends_with('.');
    (ok && !name.is_empty()).then(|| name.to_owned())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::crypto::PrivateKey;

    fn sample() -> Manifest {
        Manifest {
            serial: 2026122601,
            files: vec![
                Entry::new("base.dict", b"dict"),
                Entry::new("base.dict.NOTICE.txt", b"notice"),
            ],
            packs: vec![PackFile {
                group: "anime-games".into(),
                file: Entry::new("anime-games-zelda.txt", "林克".as_bytes()),
            }],
        }
    }

    /// 替任意內容簽章，用來做「簽章對、內容不對」的清單。
    fn signed(body: &str, key: &PrivateKey) -> String {
        format!("signature {}\n{body}", key.sign(body.as_bytes()).unwrap())
    }

    #[test]
    fn a_correctly_signed_manifest_is_accepted() {
        let key = PrivateKey::generate().unwrap();
        let text = sample().sign(&key).unwrap();
        let old = PrivateKey::generate().unwrap().public();
        assert_eq!(
            Manifest::open(text.as_bytes(), &[key.public()]),
            Ok(sample())
        );
        assert_eq!(
            Manifest::open(text.as_bytes(), &[old, key.public()]),
            Ok(sample()),
            "換金鑰的期間兩把都能用"
        );
    }

    #[test]
    fn a_missing_signature_is_rejected() {
        let key = PrivateKey::generate().unwrap().public();
        let body = sample().body();
        for text in [
            body.clone(),
            format!("signature \n{body}"),
            format!("signature {}\n{body}", "0".repeat(128)),
            String::new(),
            "signature".into(),
        ] {
            assert_eq!(
                Manifest::open(text.as_bytes(), std::slice::from_ref(&key)),
                Err(Rejected::Signature)
            );
        }
        assert_eq!(
            Manifest::open(&[0xff, 0xfe, 0], &[key]),
            Err(Rejected::Signature)
        );
    }

    #[test]
    fn every_single_byte_change_is_rejected() {
        let key = PrivateKey::generate().unwrap();
        let text = sample().sign(&key).unwrap().into_bytes();
        let keys = [key.public()];
        for i in 0..text.len() {
            let mut changed = text.clone();
            changed[i] ^= 1;
            assert_eq!(
                Manifest::open(&changed, &keys),
                Err(Rejected::Signature),
                "byte {i}"
            );
        }
        let longer = [&text[..], b"file x 0 0\n"].concat();
        assert_eq!(Manifest::open(&longer, &keys), Err(Rejected::Signature));
        let shorter = &text[..text.len() - 1];
        assert_eq!(Manifest::open(shorter, &keys), Err(Rejected::Signature));
    }

    #[test]
    fn another_key_or_no_key_is_rejected() {
        let text = sample().sign(&PrivateKey::generate().unwrap()).unwrap();
        let ours = PrivateKey::generate().unwrap().public();
        assert_eq!(
            Manifest::open(text.as_bytes(), &[ours]),
            Err(Rejected::Signature)
        );
        assert_eq!(
            Manifest::open(text.as_bytes(), &[]),
            Err(Rejected::Signature)
        );
    }

    #[test]
    fn a_newer_format_asks_for_a_newer_program() {
        let key = PrivateKey::generate().unwrap();
        let open = |body: &str| Manifest::open(signed(body, &key).as_bytes(), &[key.public()]);
        assert_eq!(
            open("format 2\nanything else\n"),
            Err(Rejected::NewerFormat)
        );
        assert_eq!(open("format 0\nserial 1\n"), Err(Rejected::Malformed));
        assert_eq!(open("serial 1\n"), Err(Rejected::Malformed));
        assert!(open("format 1\nserial 1\n").is_ok());
    }

    #[test]
    fn names_cannot_leave_the_folder() {
        let key = PrivateKey::generate().unwrap();
        for name in [
            "..", ".", "../x", "a/b", r"a\b", "C:x", ".hidden", "x.", "", "詞", "a b",
        ] {
            let mut manifest = sample();
            manifest.files[0].name = name.into();
            assert!(manifest.sign(&key).is_err(), "{name}");
            let body = manifest.body();
            let opened = Manifest::open(signed(&body, &key).as_bytes(), &[key.public()]);
            assert_eq!(opened, Err(Rejected::Malformed), "{name}");
            let mut manifest = sample();
            manifest.packs[0].group = name.into();
            assert!(manifest.sign(&key).is_err(), "group {name}");
        }
    }

    #[test]
    fn a_file_must_match_its_size_and_hash() {
        let entry = Entry::new("base.dict", b"dict");
        assert!(entry.matches(b"dict"));
        assert!(!entry.matches(b"dicT"));
        assert!(!entry.matches(b"dict "));
        assert!(!entry.matches(b""));
    }
}
