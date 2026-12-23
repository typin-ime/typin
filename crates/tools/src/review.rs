//! 黃金集人工校對工具：本機 HTTP 服務與 TSV 持久化。
//!
//! 透過 `ime-tools review-gold` 啟動本機網頁介面，載入自動標註集與既有黃金集，
//! 利用 [`G2p`] 提供每個字的候選讀音清單，並標出容易標錯的字（[`marks`]）；抽樣時優先抽
//! 含標記的句子（ADR 0008 再補充）。每次確認或修改即時原子寫入
//! `gold/verified.tsv`（嚴格符合 `ime_core::gold::parse` 格式）。

use crate::g2p::{G2p, is_han};
use crate::marks::{Mark, marks};
use ime_core::Syllable;
use ime_core::gold::{self, Sentence, Status};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const INDEX_HTML: &str = include_str!("review.html");

/// 單一句子的校對狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Pending,
    Verified,
    Rejected,
}

impl ReviewStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Verified => "verified",
            Self::Rejected => "rejected",
        }
    }
}

/// 校對清單中的一句。
#[derive(Debug, Clone)]
pub struct ReviewItem {
    pub id: String,
    pub status: ReviewStatus,
    pub text: String,
    pub syllables: Vec<Syllable>,
    pub source: String,
    pub note: String,
    /// 周邊文字，只供校對時參考；上下文評測集才有。
    pub surrounding: String,
    /// 每個字在詞典中的所有候選讀音（不含空清單時至少包含目前讀音）。
    pub options: Vec<Vec<String>>,
    /// 每個字需要人工留意的原因；沒有標記的字隨整句一次確認。
    pub marks: Vec<Option<Mark>>,
}

impl ReviewItem {
    fn from_sentence(s: Sentence, status: ReviewStatus, g2p: &G2p) -> Self {
        let (options, marks) = annotate(&s.text, &s.syllables, g2p);
        Self {
            id: s.id,
            status,
            text: s.text,
            syllables: s.syllables,
            source: s.source,
            note: s.note,
            surrounding: s.surrounding,
            options,
            marks,
        }
    }

    fn to_verified_sentence(&self) -> Sentence {
        // 避免與自動標註集 `data/gold/auto-commonvoice.tsv` 的 `cv-`、上下文評測集的 `cx-` 編號衝突。
        let id = self
            .id
            .strip_prefix("cv-")
            .map(|rest| format!("g-{rest}"))
            .or_else(|| self.id.strip_prefix("cx-").map(|rest| format!("gx-{rest}")))
            .unwrap_or_else(|| self.id.clone());
        Sentence {
            id,
            status: Status::Verified,
            text: self.text.clone(),
            syllables: self.syllables.clone(),
            source: self.source.clone(),
            note: self.note.clone(),
            surrounding: self.surrounding.clone(),
        }
    }
}

/// 每個字的候選讀音與標記；兩者都隨句子文字改變，一起重算。
fn annotate(text: &str, current: &[Syllable], g2p: &G2p) -> (Vec<Vec<String>>, Vec<Option<Mark>>) {
    let mut options = Vec::with_capacity(current.len());
    for (c, &cur) in text.chars().zip(current) {
        let mut opts: Vec<String> = g2p
            .char_readings(c)
            .iter()
            .map(ToString::to_string)
            .collect();
        let cur_s = cur.to_string();
        if !opts.contains(&cur_s) {
            opts.insert(0, cur_s);
        }
        options.push(opts);
    }
    (options, marks(g2p, text))
}

/// 從自動標註集依來源分層抽樣（決定性順序），保留小語料（口語／公文／教學）的多樣性；
/// 同一來源內先抽 `is_marked` 的句子，抽完才輪到其他句子。
pub fn sample_stratified(
    pool: Vec<Sentence>,
    limit: usize,
    is_marked: impl Fn(&Sentence) -> bool,
) -> Vec<Sentence> {
    let mut by_source: BTreeMap<String, Vec<Sentence>> = BTreeMap::new();
    for s in pool {
        by_source.entry(s.source.clone()).or_default().push(s);
    }
    for list in by_source.values_mut() {
        list.sort_by_cached_key(|s| (!is_marked(s), fnv1a(&s.id)));
    }

    // Round-robin 從各來源輪流抽取，確保小來源先完整納入，大來源均勻補足。
    let mut iters: Vec<std::vec::IntoIter<Sentence>> = by_source
        .into_values()
        .map(IntoIterator::into_iter)
        .collect();
    let mut out = Vec::with_capacity(limit);
    while out.len() < limit {
        let mut progressed = false;
        for it in &mut iters {
            if let Some(s) = it.next() {
                out.push(s);
                progressed = true;
                if out.len() >= limit {
                    break;
                }
            }
        }
        if !progressed {
            break;
        }
    }
    out
}

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// 管理校對狀態與磁碟持久化。
pub struct ReviewStore {
    pub g2p: G2p,
    pub out_path: PathBuf,
    pub rejected_path: PathBuf,
    pub target: usize,
    pub items: Vec<ReviewItem>,
    index: HashMap<String, usize>,
    /// 略過清單中這次沒抽到的句子；存檔時要保留，否則以後抽到會再問一次。
    unsampled_rejected: Vec<String>,
}

impl ReviewStore {
    /// 載入既有黃金集（`out_path`）、略過清單（`rejected_path`）與候選池（`candidates`）。
    /// `target` 為目標校對句數（預設 2,000）；候選池會多備 500 句供略過替補。
    pub fn load(
        g2p: G2p,
        candidates: Vec<Sentence>,
        out_path: PathBuf,
        rejected_path: PathBuf,
        target: usize,
    ) -> Result<Self, String> {
        let existing_verified = if out_path.exists() {
            let content = std::fs::read_to_string(&out_path)
                .map_err(|e| format!("讀取 {} 失敗：{e}", out_path.display()))?;
            gold::parse(&content).map_err(|e| format!("解析 {} 失敗：{e}", out_path.display()))?
        } else {
            Vec::new()
        };

        let rejected_ids: HashSet<String> = if rejected_path.exists() {
            std::fs::read_to_string(&rejected_path)
                .map_err(|e| format!("讀取 {} 失敗：{e}", rejected_path.display()))?
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(ToOwned::to_owned)
                .collect()
        } else {
            HashSet::new()
        };

        let mut items = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut seen_texts = HashSet::new();

        for s in existing_verified {
            if seen_ids.insert(s.id.clone()) {
                seen_texts.insert(s.text.clone());
                items.push(ReviewItem::from_sentence(s, ReviewStatus::Verified, &g2p));
            }
        }

        let remaining_candidates: Vec<Sentence> = candidates
            .into_iter()
            .filter(|s| !seen_ids.contains(&s.id) && !seen_texts.contains(&s.text))
            .collect();
        let buffer = target.saturating_add(500).saturating_sub(items.len());
        let sampled = sample_stratified(remaining_candidates, buffer.max(target), |s| {
            marks(&g2p, &s.text).iter().any(Option::is_some)
        });

        for s in sampled {
            if seen_ids.insert(s.id.clone()) && seen_texts.insert(s.text.clone()) {
                let st = if rejected_ids.contains(&s.id) {
                    ReviewStatus::Rejected
                } else {
                    ReviewStatus::Pending
                };
                items.push(ReviewItem::from_sentence(s, st, &g2p));
            }
        }

        let mut unsampled_rejected: Vec<String> = rejected_ids
            .into_iter()
            .filter(|id| !seen_ids.contains(id))
            .collect();
        unsampled_rejected.sort_unstable();

        let index = items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.id.clone(), i))
            .collect();

        Ok(Self {
            g2p,
            out_path,
            rejected_path,
            target,
            items,
            index,
            unsampled_rejected,
        })
    }

    pub fn verify(
        &mut self,
        id: &str,
        text: &str,
        syllables_raw: &[String],
        source: &str,
        note: &str,
    ) -> Result<usize, String> {
        let idx = *self
            .index
            .get(id)
            .ok_or_else(|| format!("找不到句子 id: {id}"))?;
        let (clean_text, syllables) = validate_sentence(text, syllables_raw)?;
        let clean_source = sanitize_tsv_field(source);
        if clean_source.is_empty() {
            return Err("source 欄位不可為空".into());
        }
        let clean_note = sanitize_tsv_field(note);
        let (options, marks) = annotate(&clean_text, &syllables, &self.g2p);

        let item = &mut self.items[idx];
        item.status = ReviewStatus::Verified;
        item.text = clean_text;
        item.syllables = syllables;
        item.source = clean_source;
        item.note = clean_note;
        item.options = options;
        item.marks = marks;

        self.persist()?;
        Ok(idx)
    }

    pub fn reject(&mut self, id: &str) -> Result<usize, String> {
        let idx = *self
            .index
            .get(id)
            .ok_or_else(|| format!("找不到句子 id: {id}"))?;
        self.items[idx].status = ReviewStatus::Rejected;
        self.persist()?;
        Ok(idx)
    }

    pub fn reset(&mut self, id: &str) -> Result<usize, String> {
        let idx = *self
            .index
            .get(id)
            .ok_or_else(|| format!("找不到句子 id: {id}"))?;
        self.items[idx].status = ReviewStatus::Pending;
        self.persist()?;
        Ok(idx)
    }

    pub fn add_custom(
        &mut self,
        text: &str,
        syllables_raw: &[String],
        source: &str,
        note: &str,
    ) -> Result<usize, String> {
        let (clean_text, syllables) = validate_sentence(text, syllables_raw)?;
        let clean_source = sanitize_tsv_field(source);
        if clean_source.is_empty() {
            return Err("source 欄位不可為空".into());
        }
        let clean_note = sanitize_tsv_field(note);

        let base_id = format!("g-{:012x}", fnv1a(&clean_text) >> 16);
        let mut id = base_id.clone();
        let mut suffix = 2u32;
        while self.index.contains_key(&id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let (options, marks) = annotate(&clean_text, &syllables, &self.g2p);
        let item = ReviewItem {
            id: id.clone(),
            status: ReviewStatus::Verified,
            text: clean_text,
            syllables,
            source: clean_source,
            note: clean_note,
            surrounding: String::new(),
            options,
            marks,
        };
        let idx = self.items.len();
        self.items.push(item);
        self.index.insert(id, idx);
        self.persist()?;
        Ok(idx)
    }

    /// 產生目前的黃金集 TSV 內容（僅含 `verified` 句子）。
    pub fn render_verified_tsv(&self) -> String {
        let verified: Vec<&ReviewItem> = self
            .items
            .iter()
            .filter(|it| it.status == ReviewStatus::Verified)
            .collect();
        let mut by_source: BTreeMap<&str, usize> = BTreeMap::new();
        for it in &verified {
            *by_source.entry(source_group(&it.source)).or_default() += 1;
        }

        let mut out = String::new();
        let _ = writeln!(out, "# 黃金集：人工校對注音");
        let _ = writeln!(out, "# 總句數：{}", verified.len());
        if !by_source.is_empty() {
            let summary: Vec<String> = by_source
                .iter()
                .map(|(src, n)| format!("{src}={n}"))
                .collect();
            let _ = writeln!(out, "# 來源分布：{}", summary.join(", "));
        }
        let context = verified.iter().any(|it| !it.surrounding.is_empty());
        let _ = writeln!(
            out,
            "# 欄位：id\tstatus\ttext\tzhuyin\tsource\tnote{}",
            if context { "\tsurrounding" } else { "" }
        );
        for it in verified {
            let _ = writeln!(out, "{}", it.to_verified_sentence());
        }
        out
    }

    fn persist(&self) -> Result<(), String> {
        let tsv = self.render_verified_tsv();
        write_atomic(&self.out_path, tsv.as_bytes())?;

        let mut rejected = String::from("# 已略過的候選句 ID（本機暫存，不進黃金集）\n");
        for it in &self.items {
            if it.status == ReviewStatus::Rejected {
                let _ = writeln!(rejected, "{}", it.id);
            }
        }
        for id in &self.unsampled_rejected {
            let _ = writeln!(rejected, "{id}");
        }
        write_atomic(&self.rejected_path, rejected.as_bytes())?;
        Ok(())
    }

    fn state_json(&self) -> String {
        let mut out = String::with_capacity(self.items.len() * 256);
        out.push('{');
        push_kv_str(&mut out, "out_path", &self.out_path.to_string_lossy());
        out.push(',');
        let _ = write!(out, "\"target\":{},", self.target);
        out.push_str("\"counts\":");
        self.push_counts_json(&mut out);
        out.push_str(",\"items\":[");
        for (i, it) in self.items.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_item_json(&mut out, it);
        }
        out.push_str("]}");
        out
    }

    fn push_counts_json(&self, out: &mut String) {
        let mut pending = 0usize;
        let mut verified = 0usize;
        let mut rejected = 0usize;
        let mut by_source: BTreeMap<&str, usize> = BTreeMap::new();
        for it in &self.items {
            match it.status {
                ReviewStatus::Pending => pending += 1,
                ReviewStatus::Verified => {
                    verified += 1;
                    *by_source.entry(source_group(&it.source)).or_default() += 1;
                }
                ReviewStatus::Rejected => rejected += 1,
            }
        }
        let _ = write!(
            out,
            "{{\"pending\":{pending},\"verified\":{verified},\"rejected\":{rejected},\"total\":{},\"sources\":{{",
            self.items.len()
        );
        for (i, (src, n)) in by_source.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_json_str(out, src);
            let _ = write!(out, ":{n}");
        }
        out.push_str("}}");
    }
}

/// 來源分布的分組：逐條目標示出處的來源（`zhwiki/條目@版本`）合併成一項，否則會有幾百項。
fn source_group(source: &str) -> &str {
    match source.split_once('/') {
        Some((site, article)) if article.contains('@') => site,
        _ => source,
    }
}

fn validate_sentence(
    text: &str,
    syllables_raw: &[String],
) -> Result<(String, Vec<Syllable>), String> {
    let clean_text: String = text.trim().chars().collect();
    if clean_text.is_empty() {
        return Err("句子不可為空".into());
    }
    if let Some(bad) = clean_text.chars().find(|&c| !is_han(c)) {
        return Err(format!("句子只能含漢字，發現非漢字字元：{bad:?}"));
    }
    let char_count = clean_text.chars().count();
    if char_count != syllables_raw.len() {
        return Err(format!(
            "字數（{char_count}）與注音數（{}）不相符",
            syllables_raw.len()
        ));
    }
    let mut syllables = Vec::with_capacity(char_count);
    for (i, raw) in syllables_raw.iter().enumerate() {
        let s = raw
            .trim()
            .parse::<Syllable>()
            .map_err(|e| format!("第 {} 個注音 {:?} 無效：{e}", i + 1, raw))?;
        syllables.push(s);
    }
    Ok((clean_text, syllables))
}

fn sanitize_tsv_field(s: &str) -> String {
    s.trim().replace(['\t', '\r', '\n'], " ")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("建立資料夾 {} 失敗：{e}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("寫入 {} 失敗：{e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替換 {} 失敗：{e}", path.display())
    })?;
    Ok(())
}

/// 啟動本機 HTTP 服務，回傳綁定後的 `TcpListener`（方便測試取 port）。
pub fn bind(port: u16) -> Result<TcpListener, std::io::Error> {
    TcpListener::bind(("127.0.0.1", port))
}

/// 持續處理 HTTP 連線。
pub fn serve(listener: TcpListener, store: Arc<Mutex<ReviewStore>>) {
    for stream in listener.incoming().flatten() {
        let store = Arc::clone(&store);
        std::thread::spawn(move || {
            let _ = handle_connection(stream, &store);
        });
    }
}

fn handle_connection(
    mut stream: TcpStream,
    store: &Arc<Mutex<ReviewStore>>,
) -> Result<(), std::io::Error> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = val.trim().parse().unwrap_or(0);
        }
    }

    if content_length > 4 * 1024 * 1024 {
        return write_response(
            &mut stream,
            413,
            "application/json; charset=utf-8",
            b"{\"error\":\"payload too large\"}",
        );
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    match (method, path) {
        ("GET", "/") => write_response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        ),
        ("GET", "/api/state") => {
            let json = store.lock().unwrap().state_json();
            write_response(
                &mut stream,
                200,
                "application/json; charset=utf-8",
                json.as_bytes(),
            )
        }
        ("GET", "/api/export.tsv") => {
            let tsv = store.lock().unwrap().render_verified_tsv();
            write_response_with_headers(
                &mut stream,
                200,
                "text/tab-separated-values; charset=utf-8",
                "Content-Disposition: attachment; filename=\"verified.tsv\"\r\n",
                tsv.as_bytes(),
            )
        }
        ("POST", "/api/verify") => handle_verify(&mut stream, store, &body),
        ("POST", "/api/reject") => handle_status_change(&mut stream, store, &body, true),
        ("POST", "/api/reset") => handle_status_change(&mut stream, store, &body, false),
        ("POST", "/api/add") => handle_add(&mut stream, store, &body),
        ("POST", "/api/g2p") => handle_g2p(&mut stream, store, &body),
        _ => write_response(
            &mut stream,
            404,
            "application/json; charset=utf-8",
            b"{\"error\":\"not found\"}",
        ),
    }
}

fn handle_verify(
    stream: &mut TcpStream,
    store: &Arc<Mutex<ReviewStore>>,
    body: &[u8],
) -> Result<(), std::io::Error> {
    let payload = match parse_json_object(body) {
        Ok(p) => p,
        Err(e) => return write_error(stream, 400, &e),
    };
    let id = payload.str("id").unwrap_or("");
    let text = payload.str("text").unwrap_or("");
    let source = payload.str("source").unwrap_or("");
    let note = payload.str("note").unwrap_or("");
    let syllables = payload.str_array("syllables").unwrap_or_default();

    let mut guard = store.lock().unwrap();
    match guard.verify(id, text, &syllables, source, note) {
        Ok(idx) => {
            let mut out = String::from("{\"item\":");
            push_item_json(&mut out, &guard.items[idx]);
            out.push_str(",\"counts\":");
            guard.push_counts_json(&mut out);
            out.push('}');
            write_response(
                stream,
                200,
                "application/json; charset=utf-8",
                out.as_bytes(),
            )
        }
        Err(e) => write_error(stream, 400, &e),
    }
}

fn handle_status_change(
    stream: &mut TcpStream,
    store: &Arc<Mutex<ReviewStore>>,
    body: &[u8],
    reject: bool,
) -> Result<(), std::io::Error> {
    let payload = match parse_json_object(body) {
        Ok(p) => p,
        Err(e) => return write_error(stream, 400, &e),
    };
    let id = payload.str("id").unwrap_or("");
    let mut guard = store.lock().unwrap();
    let res = if reject {
        guard.reject(id)
    } else {
        guard.reset(id)
    };
    match res {
        Ok(idx) => {
            let mut out = String::from("{\"item\":");
            push_item_json(&mut out, &guard.items[idx]);
            out.push_str(",\"counts\":");
            guard.push_counts_json(&mut out);
            out.push('}');
            write_response(
                stream,
                200,
                "application/json; charset=utf-8",
                out.as_bytes(),
            )
        }
        Err(e) => write_error(stream, 400, &e),
    }
}

fn handle_add(
    stream: &mut TcpStream,
    store: &Arc<Mutex<ReviewStore>>,
    body: &[u8],
) -> Result<(), std::io::Error> {
    let payload = match parse_json_object(body) {
        Ok(p) => p,
        Err(e) => return write_error(stream, 400, &e),
    };
    let text = payload.str("text").unwrap_or("");
    let source = payload.str("source").unwrap_or("自編");
    let note = payload.str("note").unwrap_or("");
    let syllables = payload.str_array("syllables").unwrap_or_default();

    let mut guard = store.lock().unwrap();
    match guard.add_custom(text, &syllables, source, note) {
        Ok(idx) => {
            let mut out = String::from("{\"item\":");
            push_item_json(&mut out, &guard.items[idx]);
            out.push_str(",\"counts\":");
            guard.push_counts_json(&mut out);
            out.push('}');
            write_response(
                stream,
                200,
                "application/json; charset=utf-8",
                out.as_bytes(),
            )
        }
        Err(e) => write_error(stream, 400, &e),
    }
}

fn handle_g2p(
    stream: &mut TcpStream,
    store: &Arc<Mutex<ReviewStore>>,
    body: &[u8],
) -> Result<(), std::io::Error> {
    let payload = match parse_json_object(body) {
        Ok(p) => p,
        Err(e) => return write_error(stream, 400, &e),
    };
    let text = payload.str("text").unwrap_or("").trim();
    if text.is_empty() {
        return write_error(stream, 400, "句子不可為空");
    }
    if let Some(bad) = text.chars().find(|&c| !is_han(c)) {
        return write_error(stream, 400, &format!("句子只能含漢字，發現：{bad:?}"));
    }

    let guard = store.lock().unwrap();
    let labeled = guard.g2p.label(text);
    let mut syllables = Vec::new();
    let mut options = Vec::new();
    for (i, c) in text.chars().enumerate() {
        let mut opts: Vec<String> = guard
            .g2p
            .char_readings(c)
            .iter()
            .map(ToString::to_string)
            .collect();
        let chosen = labeled
            .as_ref()
            .and_then(|l| l.syllables.get(i))
            .map(ToString::to_string)
            .or_else(|| opts.first().cloned())
            .unwrap_or_default();
        if !chosen.is_empty() && !opts.contains(&chosen) {
            opts.insert(0, chosen.clone());
        }
        syllables.push(chosen);
        options.push(opts);
    }

    let mut out = String::from("{\"syllables\":[");
    for (i, s) in syllables.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s);
    }
    out.push_str("],\"options\":[");
    for (i, opts) in options.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        for (j, o) in opts.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            push_json_str(&mut out, o);
        }
        out.push(']');
    }
    out.push_str("],");
    push_marks_json(&mut out, &marks(&guard.g2p, text));
    out.push('}');
    write_response(
        stream,
        200,
        "application/json; charset=utf-8",
        out.as_bytes(),
    )
}

fn write_error(stream: &mut TcpStream, status: u16, msg: &str) -> Result<(), std::io::Error> {
    let mut out = String::from("{\"error\":");
    push_json_str(&mut out, msg);
    out.push('}');
    write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        out.as_bytes(),
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<(), std::io::Error> {
    write_response_with_headers(stream, status, content_type, "", body)
}

fn write_response_with_headers(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    extra_headers: &str,
    body: &[u8],
) -> Result<(), std::io::Error> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra_headers}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// 輕量 JSON 序列化與解析（避免為開發工具引入額外 crate）
// ---------------------------------------------------------------------------

fn push_item_json(out: &mut String, it: &ReviewItem) {
    out.push('{');
    push_kv_str(out, "id", &it.id);
    out.push(',');
    push_kv_str(out, "status", it.status.as_str());
    out.push(',');
    push_kv_str(out, "text", &it.text);
    out.push(',');
    push_kv_str(out, "source", &it.source);
    out.push(',');
    push_kv_str(out, "note", &it.note);
    out.push(',');
    push_kv_str(out, "surrounding", &it.surrounding);
    out.push(',');
    push_marks_json(out, &it.marks);
    out.push_str(",\"syllables\":[");
    for (i, s) in it.syllables.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(out, &s.to_string());
    }
    out.push_str("],\"options\":[");
    for (i, opts) in it.options.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        for (j, o) in opts.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            push_json_str(out, o);
        }
        out.push(']');
    }
    out.push_str("]}");
}

/// 與字數等長的字串陣列；沒有標記的字為空字串。
fn push_marks_json(out: &mut String, marks: &[Option<Mark>]) {
    out.push_str("\"marks\":[");
    for (i, m) in marks.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(out, m.map_or("", Mark::as_str));
    }
    out.push(']');
}

fn push_kv_str(out: &mut String, k: &str, v: &str) {
    push_json_str(out, k);
    out.push(':');
    push_json_str(out, v);
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Debug)]
enum JsonValue {
    Str(String),
    StrArray(Vec<String>),
}

#[derive(Debug, Default)]
struct JsonObject {
    fields: HashMap<String, JsonValue>,
}

impl JsonObject {
    fn str(&self, key: &str) -> Option<&str> {
        match self.fields.get(key) {
            Some(JsonValue::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    fn str_array(&self, key: &str) -> Option<Vec<String>> {
        match self.fields.get(key) {
            Some(JsonValue::StrArray(a)) => Some(a.clone()),
            _ => None,
        }
    }
}

fn parse_json_object(bytes: &[u8]) -> Result<JsonObject, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "請求 body 不是有效的 UTF-8".to_owned())?;
    let mut p = JsonParser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    p.skip_ws();
    p.expect(b'{')?;
    let mut obj = JsonObject::default();
    p.skip_ws();
    if p.peek() == Some(b'}') {
        return Ok(obj);
    }
    loop {
        p.skip_ws();
        let key = p.parse_string()?;
        p.skip_ws();
        p.expect(b':')?;
        p.skip_ws();
        match p.peek() {
            Some(b'"') => {
                let val = p.parse_string()?;
                obj.fields.insert(key, JsonValue::Str(val));
            }
            Some(b'[') => {
                let arr = p.parse_string_array()?;
                obj.fields.insert(key, JsonValue::StrArray(arr));
            }
            _ => p.skip_value()?,
        }
        p.skip_ws();
        match p.peek() {
            Some(b',') => p.pos += 1,
            Some(b'}') => break,
            _ => return Err("JSON 格式錯誤：預期 ',' 或 '}'".into()),
        }
    }
    Ok(obj)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, b: u8) -> Result<(), String> {
        if self.peek() == Some(b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("JSON 格式錯誤：預期 '{}'", b as char))
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "JSON 字串未結束".to_owned())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("無效的 UTF-16 代理對".into());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            let cp = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "無效的 Unicode 字碼".to_owned())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(u32::from(code))
                                .ok_or_else(|| "無效的 Unicode 字碼".to_owned())?;
                            out.push(ch);
                        }
                    }
                    _ => return Err("未知的 JSON 跳脫字元".into()),
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "JSON UTF-8 錯誤".to_owned())?;
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("JSON 字串未結束".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "無效的 \\uXXXX 跳脫".to_owned())?;
        self.pos += 4;
        let s = std::str::from_utf8(slice).map_err(|_| "無效的 \\uXXXX".to_owned())?;
        u16::from_str_radix(s, 16).map_err(|_| "無效的十六進位字碼".to_owned())
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, String> {
        self.expect(b'[')?;
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(arr);
        }
        loop {
            self.skip_ws();
            arr.push(self.parse_string()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err("JSON 陣列格式錯誤".into()),
            }
        }
        Ok(arr)
    }

    fn skip_value(&mut self) -> Result<(), String> {
        while let Some(b) = self.peek() {
            if matches!(b, b',' | b'}' | b']') {
                return Ok(());
            }
            self.pos += 1;
        }
        Err("JSON 值未結束".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libchewing::RawEntry;
    use ime_core::Variant;

    fn sample_g2p() -> G2p {
        let entries = vec![
            RawEntry {
                text: "行".into(),
                syllables: vec!["ㄒㄧㄥˊ".parse().unwrap()],
                variant: Variant::Primary,
            },
            RawEntry {
                text: "行".into(),
                syllables: vec!["ㄏㄤˊ".parse().unwrap()],
                variant: Variant::Primary,
            },
            RawEntry {
                text: "銀".into(),
                syllables: vec!["ㄧㄣˊ".parse().unwrap()],
                variant: Variant::Primary,
            },
            RawEntry {
                text: "銀行".into(),
                syllables: vec!["ㄧㄣˊ".parse().unwrap(), "ㄏㄤˊ".parse().unwrap()],
                variant: Variant::Primary,
            },
            RawEntry {
                text: "版".into(),
                syllables: vec!["ㄅㄢˇ".parse().unwrap()],
                variant: Variant::Primary,
            },
            RawEntry {
                text: "本".into(),
                syllables: vec!["ㄅㄣˇ".parse().unwrap()],
                variant: Variant::Primary,
            },
        ];
        let unigrams: HashMap<String, f32> = [
            ("行".into(), -2.0),
            ("銀".into(), -3.0),
            ("銀行".into(), -2.5),
            ("版".into(), -3.0),
            ("本".into(), -2.5),
        ]
        .into_iter()
        .collect();
        G2p::new(&entries, &unigrams, -5.0)
    }

    fn sentence(id: &str, text: &str, zhuyin: &str, source: &str) -> Sentence {
        Sentence {
            id: id.into(),
            status: Status::Auto,
            text: text.into(),
            syllables: zhuyin
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect(),
            source: source.into(),
            note: String::new(),
            surrounding: String::new(),
        }
    }

    #[test]
    fn surrounding_text_survives_review_and_is_shown() {
        let dir = std::env::temp_dir().join(format!("review-context-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = sentence("cx-1", "銀行", "ㄧㄣˊ ㄏㄤˊ", "zhwiki/臺灣銀行@123");
        s.surrounding = "他走進「大門」。".into();
        let out = dir.join("verified.tsv");
        let mut store = ReviewStore::load(
            sample_g2p(),
            vec![s],
            out.clone(),
            dir.join("rejected.txt"),
            10,
        )
        .unwrap();
        assert!(
            store
                .state_json()
                .contains("\"surrounding\":\"他走進「大門」。\"")
        );
        let zhuyin = ["ㄧㄣˊ".to_owned(), "ㄏㄤˊ".to_owned()];
        store
            .verify("cx-1", "銀行", &zhuyin, "zhwiki/臺灣銀行@123", "")
            .unwrap();
        let tsv = std::fs::read_to_string(&out).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(tsv.contains("# 來源分布：zhwiki=1"), "{tsv}");
        assert!(tsv.contains("\tnote\tsurrounding\n"), "{tsv}");
        let saved = gold::parse(&tsv).unwrap();
        assert_eq!(saved[0].id, "gx-1");
        assert_eq!(saved[0].surrounding, "他走進「大門」。");
    }

    #[test]
    fn stratified_sampling_balances_sources() {
        let mut pool = Vec::new();
        for i in 0..10 {
            pool.push(sentence(&format!("a-{i}"), "銀行", "ㄧㄣˊ ㄏㄤˊ", "big"));
        }
        for i in 0..2 {
            pool.push(sentence(&format!("b-{i}"), "銀行", "ㄧㄣˊ ㄏㄤˊ", "small"));
        }
        let sampled = sample_stratified(pool, 5, |_| false);
        assert_eq!(sampled.len(), 5);
        let small_count = sampled.iter().filter(|s| s.source == "small").count();
        assert_eq!(small_count, 2, "small source should be fully included");
    }

    #[test]
    fn sampling_takes_marked_sentences_first_within_each_source() {
        let mut pool = Vec::new();
        for source in ["a", "b"] {
            for i in 0..10 {
                pool.push(sentence(&format!("{source}-m{i}"), "銀", "ㄧㄣˊ", source));
            }
            for i in 0..2 {
                pool.push(sentence(&format!("{source}-{i}"), "行", "ㄏㄤˊ", source));
            }
        }
        let sampled = sample_stratified(pool, 6, |s| s.text == "行");
        for source in ["a", "b"] {
            let texts: Vec<&str> = sampled
                .iter()
                .filter(|s| s.source == source)
                .map(|s| s.text.as_str())
                .collect();
            assert_eq!(texts, ["行", "行", "銀"], "{source}");
        }
    }

    #[test]
    fn store_samples_sentences_with_marks_before_the_rest() {
        let dir = std::env::temp_dir().join(format!("typin-marks-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // 目標 0 句：候選池只留 500 句備用，標記句必須排在最前面。
        let mut pool: Vec<Sentence> = (0..600)
            .map(|i| {
                let text: String = format!("{i:010b}")
                    .chars()
                    .map(|b| if b == '0' { '版' } else { '本' })
                    .collect();
                let zhuyin = text.replace('版', "ㄅㄢˇ ").replace('本', "ㄅㄣˇ ");
                sentence(&format!("cv-{i}"), &text, &zhuyin, "a")
            })
            .collect();
        for (i, text) in [(100, "銀版行"), (300, "版銀行版行"), (500, "版行")] {
            let labeled = sample_g2p().label(text).unwrap();
            pool[i].text = text.into();
            pool[i].syllables = labeled.syllables;
        }
        let store = ReviewStore::load(
            sample_g2p(),
            pool,
            dir.join("verified.tsv"),
            dir.join("rejected.txt"),
            0,
        )
        .unwrap();
        assert_eq!(store.items.len(), 500);
        let mut first: Vec<&str> = store.items[..3].iter().map(|i| i.id.as_str()).collect();
        first.sort_unstable();
        assert_eq!(first, ["cv-100", "cv-300", "cv-500"]);
    }

    #[test]
    fn store_verifies_rejects_adds_and_persists_valid_gold_tsv() {
        let dir = std::env::temp_dir().join(format!("typin-review-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out_path = dir.join("verified.tsv");
        let rejected_path = dir.join("rejected.txt");

        let candidates = vec![
            sentence("cv-1", "銀行", "ㄧㄣˊ ㄒㄧㄥˊ", "commonvoice/a.txt"),
            sentence("cv-2", "版本", "ㄅㄢˇ ㄅㄣˇ", "commonvoice/b.txt"),
        ];
        let mut store = ReviewStore::load(
            sample_g2p(),
            candidates,
            out_path.clone(),
            rejected_path.clone(),
            10,
        )
        .unwrap();

        assert_eq!(
            store.items[0].marks,
            [None, None],
            "「銀行」只有一種讀音，「行」不需要標記"
        );

        // 修正「行」的讀音並確認。
        store
            .verify(
                "cv-1",
                "銀行",
                &["ㄧㄣˊ".into(), "ㄏㄤˊ".into()],
                "commonvoice/a.txt",
                "教育部辭典查證",
            )
            .unwrap();

        // 略過 cv-2。
        store.reject("cv-2").unwrap();

        // 新增自訂句。
        store
            .add_custom(
                "版銀",
                &["ㄅㄢˇ".into(), "ㄧㄣˊ".into()],
                "自編",
                "已知錯例",
            )
            .unwrap();

        // 驗證寫出的檔案可被 ime_core::gold::parse 正常解析。
        let saved = std::fs::read_to_string(&out_path).unwrap();
        let parsed = gold::parse(&saved).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed.iter().all(|s| s.status == Status::Verified));
        assert_eq!(parsed[0].syllables[1].to_string(), "ㄏㄤˊ");
        assert_eq!(parsed[1].source, "自編");

        // 無效注音或字數不符應拒絕。
        assert!(
            store
                .verify("cv-1", "銀行", &["ㄧㄣˊ".into()], "src", "")
                .is_err()
        );
        assert!(
            store
                .verify("cv-1", "銀行", &["ㄧㄣˊ".into(), "bad".into()], "src", "")
                .is_err()
        );

        // 重新載入應保留 verified 與 rejected 狀態。
        let reloaded = ReviewStore::load(
            sample_g2p(),
            vec![sentence("cv-2", "版本", "ㄅㄢˇ ㄅㄣˇ", "commonvoice/b.txt")],
            out_path,
            rejected_path,
            10,
        )
        .unwrap();
        assert_eq!(
            reloaded
                .items
                .iter()
                .filter(|i| i.status == ReviewStatus::Verified)
                .count(),
            2
        );
        assert_eq!(
            reloaded
                .items
                .iter()
                .filter(|i| i.status == ReviewStatus::Rejected)
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skipped_sentences_outside_the_sample_stay_skipped() {
        let dir = std::env::temp_dir().join(format!("typin-skip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rejected_path = dir.join("rejected.txt");
        std::fs::write(&rejected_path, "cv-old\n").unwrap();
        let mut store = ReviewStore::load(
            sample_g2p(),
            vec![sentence("cv-1", "銀行", "ㄧㄣˊ ㄏㄤˊ", "a")],
            dir.join("verified.tsv"),
            rejected_path.clone(),
            10,
        )
        .unwrap();
        store.reject("cv-1").unwrap();
        let saved = std::fs::read_to_string(&rejected_path).unwrap();
        assert!(saved.lines().any(|l| l == "cv-1"), "{saved}");
        assert!(saved.lines().any(|l| l == "cv-old"), "{saved}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_parser_handles_escapes_and_arrays() {
        let raw = r#"{"id":"cv-1","text":"\u9280\u884c","syllables":["ㄧㄣˊ","ㄏㄤˊ"],"note":"line1\n\"quote\""}"#.as_bytes();
        let obj = parse_json_object(raw).unwrap();
        assert_eq!(obj.str("id"), Some("cv-1"));
        assert_eq!(obj.str("text"), Some("銀行"));
        assert_eq!(
            obj.str_array("syllables"),
            Some(vec!["ㄧㄣˊ".into(), "ㄏㄤˊ".into()])
        );
        assert_eq!(obj.str("note"), Some("line1\n\"quote\""));
    }

    #[test]
    fn http_endpoints_round_trip() {
        let dir = std::env::temp_dir().join(format!("typin-http-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Mutex::new(
            ReviewStore::load(
                sample_g2p(),
                vec![sentence("cv-1", "銀行", "ㄧㄣˊ ㄏㄤˊ", "commonvoice/a.txt")],
                dir.join("verified.tsv"),
                dir.join("rejected.txt"),
                10,
            )
            .unwrap(),
        ));
        let listener = bind(0).unwrap();
        let addr = listener.local_addr().unwrap();
        let server_store = Arc::clone(&store);
        std::thread::spawn(move || serve(listener, server_store));

        // GET /api/state
        let resp = http_req(addr, "GET", "/api/state", "");
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("\"id\":\"cv-1\""));
        assert!(resp.contains("\"marks\":[\"\",\"\"]"), "{resp}");

        // POST /api/g2p
        let resp = http_req(addr, "POST", "/api/g2p", r#"{"text":"銀行"}"#);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("ㄏㄤˊ"));
        let resp = http_req(addr, "POST", "/api/g2p", r#"{"text":"版行"}"#);
        assert!(resp.contains("\"marks\":[\"\",\"polyphone\"]"), "{resp}");

        // POST /api/verify
        let resp = http_req(
            addr,
            "POST",
            "/api/verify",
            r#"{"id":"cv-1","text":"銀行","syllables":["ㄧㄣˊ","ㄏㄤˊ"],"source":"commonvoice/a.txt","note":""}"#,
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("\"verified\":1"));

        // GET /api/export.tsv
        let resp = http_req(addr, "GET", "/api/export.tsv", "");
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("g-1\tverified\t銀行\tㄧㄣˊ ㄏㄤˊ\tcommonvoice/a.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn http_req(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }
}
