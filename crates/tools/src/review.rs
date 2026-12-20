//! 黃金集人工校對工具：本機 HTTP 服務與 TSV 持久化。
//!
//! 透過 `ime-tools review-gold` 啟動本機網頁介面，載入自動標註集與既有黃金集，
//! 利用 [`G2p`] 提供每個字的候選讀音清單並標出破音字，每次確認或修改即時原子寫入
//! `gold/verified.tsv`（嚴格符合 `ime_core::gold::parse` 格式）。

use crate::g2p::{G2p, is_han};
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
    /// 每個字在詞典中的所有候選讀音（不含空清單時至少包含目前讀音）。
    pub options: Vec<Vec<String>>,
    /// 句子內有多少個字有多於一個候選讀音。
    pub polyphone_count: usize,
}

impl ReviewItem {
    fn from_sentence(s: Sentence, status: ReviewStatus, g2p: &G2p) -> Self {
        let (options, polyphone_count) = build_options(&s.text, &s.syllables, g2p);
        Self {
            id: s.id,
            status,
            text: s.text,
            syllables: s.syllables,
            source: s.source,
            note: s.note,
            options,
            polyphone_count,
        }
    }

    fn to_verified_sentence(&self) -> Sentence {
        // 避免與自動標註集 `data/gold/auto-commonvoice.tsv` 的 `cv-` 編號衝突。
        let id = self
            .id
            .strip_prefix("cv-")
            .map_or_else(|| self.id.clone(), |rest| format!("g-{rest}"));
        Sentence {
            id,
            status: Status::Verified,
            text: self.text.clone(),
            syllables: self.syllables.clone(),
            source: self.source.clone(),
            note: self.note.clone(),
        }
    }
}

fn build_options(text: &str, current: &[Syllable], g2p: &G2p) -> (Vec<Vec<String>>, usize) {
    let mut options = Vec::with_capacity(current.len());
    let mut polyphone_count = 0;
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
        if opts.len() > 1 {
            polyphone_count += 1;
        }
        options.push(opts);
    }
    (options, polyphone_count)
}

/// 從自動標註集依來源分層抽樣（決定性順序），保留小語料（口語／公文／教學）的多樣性。
pub fn sample_stratified(pool: Vec<Sentence>, limit: usize) -> Vec<Sentence> {
    if pool.len() <= limit {
        return pool;
    }
    let mut by_source: BTreeMap<String, Vec<Sentence>> = BTreeMap::new();
    for s in pool {
        by_source.entry(s.source.clone()).or_default().push(s);
    }
    for list in by_source.values_mut() {
        list.sort_by_key(|s| fnv1a(&s.id));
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
        let sampled = sample_stratified(remaining_candidates, buffer.max(target));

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
        let (options, polyphone_count) = build_options(&clean_text, &syllables, &self.g2p);

        let item = &mut self.items[idx];
        item.status = ReviewStatus::Verified;
        item.text = clean_text;
        item.syllables = syllables;
        item.source = clean_source;
        item.note = clean_note;
        item.options = options;
        item.polyphone_count = polyphone_count;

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

        let (options, polyphone_count) = build_options(&clean_text, &syllables, &self.g2p);
        let item = ReviewItem {
            id: id.clone(),
            status: ReviewStatus::Verified,
            text: clean_text,
            syllables,
            source: clean_source,
            note: clean_note,
            options,
            polyphone_count,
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
            *by_source.entry(it.source.as_str()).or_default() += 1;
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
        let _ = writeln!(out, "# 欄位：id\tstatus\ttext\tzhuyin\tsource\tnote");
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
                    *by_source.entry(it.source.as_str()).or_default() += 1;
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
    out.push_str("]}");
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
    let _ = write!(
        out,
        ",\"polyphone_count\":{},\"syllables\":[",
        it.polyphone_count
    );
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
        }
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
        let sampled = sample_stratified(pool, 5);
        assert_eq!(sampled.len(), 5);
        let small_count = sampled.iter().filter(|s| s.source == "small").count();
        assert_eq!(small_count, 2, "small source should be fully included");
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

        assert_eq!(store.items[0].polyphone_count, 1, "「行」有多個讀音");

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

        // POST /api/g2p
        let resp = http_req(addr, "POST", "/api/g2p", r#"{"text":"銀行"}"#);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("ㄏㄤˊ"));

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
