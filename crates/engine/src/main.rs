//! 常駐引擎程序（ADR 0003）：每個使用者工作階段一個，經 named pipe 服務所有 TSF 薄殼。
//!
//! 用法：`ime-engine [--dict PATH] [--symbols PATH] [--user-dict PATH] [--packs-dir PATH] [--reranker PATH] [--pipe NAME] [--options-key KEY] [--trace]`。
//! 預設詞庫是執行檔旁的 `base.dict`；使用者詞庫、學習紀錄與主題詞庫的位置見 [`ime_learn::UserFiles`]，
//! 使用者選的資料夾、表情與快速片語的開關從 `--options-key`（預設 [`ime_options::KEY`]）的選項讀取；
//! 表情資料是詞庫旁的 `emoji.txt` 與 `emoji-picks.txt`；
//! 重排模型預設是詞庫旁的 `reranker.bin`，沒有時只用 n-gram 選字；
//! 預設 pipe 是 [`ime_protocol::client::pipe_name`]。同一個 pipe 已經有引擎在跑時直接結束。
//! `--trace` 把每個請求與回應寫到 stderr，只給宿主冒煙測試（Seam C）除錯用：裡面有打的字，
//! 薄殼啟動引擎時不會帶這個旗標。周邊文字只記字數。

mod rerank;
mod session;
mod special_input;

#[cfg(windows)]
mod pipe;

use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(windows)]
use ime_learn::UserFiles;

#[cfg(windows)]
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ime-engine: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("ime-engine: only Windows is supported for now");
    ExitCode::FAILURE
}

#[cfg(windows)]
struct Args {
    dict: PathBuf,
    symbols: PathBuf,
    user_dict: PathBuf,
    packs_dir: PathBuf,
    taskbar_icon: PathBuf,
    options: ime_options::Options,
    /// 沒有模型檔時是 `None`。
    reranker: Option<PathBuf>,
    pipe: String,
    trace: bool,
}

#[cfg(windows)]
fn parse_args() -> Result<Args, String> {
    let mut dict = None;
    let mut symbols = None;
    let mut user_dict = None;
    let mut packs_dir = None;
    let mut reranker = None;
    let mut pipe = None;
    let mut options = ime_options::Options::default();
    let mut trace = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--dict" => dict = Some(PathBuf::from(value()?)),
            "--symbols" => symbols = Some(PathBuf::from(value()?)),
            "--user-dict" => user_dict = Some(PathBuf::from(value()?)),
            "--packs-dir" => packs_dir = Some(PathBuf::from(value()?)),
            "--reranker" => reranker = Some(PathBuf::from(value()?)),
            "--pipe" => pipe = Some(value()?),
            "--options-key" => options = ime_options::Options::at(value()?),
            "--trace" => trace = true,
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let dict = match dict {
        Some(d) => d,
        None => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            exe.with_file_name("base.dict")
        }
    };
    let symbols = symbols.unwrap_or_else(|| dict.with_file_name("symbols.txt"));
    // 沒裝模型是正常情況，不算錯誤；指定了卻讀不到才會留下訊息。
    let reranker =
        reranker.or_else(|| Some(dict.with_file_name("reranker.bin")).filter(|p| p.exists()));
    let files = UserFiles::locate(user_dict, options.user_folder())
        .or_else(|| UserFiles::locate(Some(dict.with_file_name("user_dict.txt")), None))
        .expect("an explicit path is always enough");
    let packs_dir = packs_dir.unwrap_or(files.packs_dir);
    let pipe = pipe.unwrap_or_else(ime_protocol::client::pipe_name);
    Ok(Args {
        dict,
        symbols,
        user_dict: files.user_dict,
        packs_dir,
        taskbar_icon: files.taskbar_icon,
        options,
        reranker,
        pipe,
        trace,
    })
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;

    use ime_core::BaseDict;
    use ime_learn::{GlyphFile, QuickPhraseFile, glyphs_path_beside, quick_phrases_path_beside};
    use special_input::{SpecialInput, Switches};

    let args = parse_args()?;
    let Some(mut server) = pipe::PipeServer::bind(&args.pipe)? else {
        // 另一個引擎已經在服務這個工作階段。
        return Ok(());
    };
    // 剛裝好或檔案被刪掉時，工作列才有圖示可用。
    let icon = args.options.taskbar_icon();
    if let Err(e) = icon.restore_missing(&args.taskbar_icon) {
        eprintln!("ime-engine: {}: {e}", args.taskbar_icon.display());
    }
    let file =
        std::fs::File::open(&args.dict).map_err(|e| format!("{}: {e}", args.dict.display()))?;
    // SAFETY: 詞庫檔在執行期間不會被修改；若被外部改寫，最壞情況是查詢結果錯誤或 panic。
    let map = unsafe { memmap2::Mmap::map(&file)? };
    // 詞庫在整個程序存活期間共用，所以直接讓它活到程序結束。
    let map: &'static memmap2::Mmap = Box::leak(Box::new(map));
    let dict = BaseDict::from_bytes(map)?;
    let symbols = Arc::new(load_symbols(&args.symbols));
    let user_dict: Arc<dyn ime_core::UserDict> =
        Arc::new(ime_learn::UserLayer::open(&args.user_dict));
    let packs = Arc::new(session::Packs::new(ime_learn::PackStore::open(
        &args.packs_dir,
    )));
    let options = args.options;
    let special = Arc::new(SpecialInput::new(
        special_input::load_emoji(&args.dict),
        QuickPhraseFile::open(quick_phrases_path_beside(&args.user_dict)),
        GlyphFile::open(glyphs_path_beside(&args.user_dict)),
        move || Switches {
            emoji: options.emoji(),
            quick_phrases: options.quick_phrases(),
            numerals: options.numerals(),
            today: options.dates().then(special_input::today).flatten(),
        },
    ));
    let reranker: Arc<dyn ime_core::Reranker> = match args.reranker {
        Some(path) => Arc::new(rerank::BackgroundReranker::load(path)),
        None => Arc::new(ime_core::NoopReranker),
    };

    loop {
        match server.accept() {
            Ok(conn) => {
                let session = session::Session::with_resources(
                    dict,
                    Arc::clone(&symbols),
                    Arc::clone(&user_dict),
                    Arc::clone(&packs),
                    Arc::clone(&reranker),
                    Arc::clone(&special),
                );
                std::thread::spawn(move || serve(conn, session, args.trace));
            }
            Err(e) => {
                eprintln!("ime-engine: accept failed: {e}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}

#[cfg(windows)]
fn load_symbols(path: &std::path::Path) -> ime_core::SymbolTable {
    match std::fs::read_to_string(path) {
        Ok(text) => match ime_core::SymbolTable::parse(&text) {
            Ok(table) => table,
            Err(e) => {
                eprintln!("ime-engine: {}: {e}", path.display());
                ime_core::SymbolTable::default()
            }
        },
        Err(_) => ime_core::SymbolTable::default(),
    }
}

/// 紀錄用的請求內容。周邊文字是使用者文件裡的字，協定保證不寫入任何紀錄，只記字數。
#[cfg(windows)]
fn describe(req: &ime_protocol::Request) -> String {
    match req {
        ime_protocol::Request::SurroundingText { context, text } => format!(
            "SurroundingText {{ context: {context}, text: {} 字 }}",
            text.chars().count()
        ),
        ime_protocol::Request::Reconvert {
            context,
            before,
            selected,
            after,
            lookup: _,
        } => format!(
            "Reconvert {{ context: {context}, before: {} 字, selected: {} 字, after: {} 字 }}",
            before.chars().count(),
            selected.chars().count(),
            after.chars().count()
        ),
        // 逐一列出：以後新增帶有文件內容的請求時，編譯器會提醒要決定記什麼。
        ime_protocol::Request::Hello { .. }
        | ime_protocol::Request::CreateContext { .. }
        | ime_protocol::Request::DestroyContext { .. }
        | ime_protocol::Request::Reset { .. }
        | ime_protocol::Request::TestKey { .. }
        | ime_protocol::Request::Key { .. }
        | ime_protocol::Request::ModeChanged { .. }
        | ime_protocol::Request::Reload => format!("{req:?}"),
    }
}

#[cfg(windows)]
fn serve(
    mut conn: std::fs::File,
    mut session: session::Session<ime_core::BaseDict<'static>>,
    trace: bool,
) {
    use ime_protocol::{Response, recv_request, send_response};
    use session::Flow;
    use std::io::ErrorKind;

    loop {
        let (resp, flow) = match recv_request(&mut conn) {
            Ok(req) => {
                let line = trace.then(|| describe(&req));
                let (resp, flow) = session.handle(req);
                if let Some(line) = line {
                    eprintln!("{line} -> {resp:?}");
                }
                (resp, flow)
            }
            // 客戶端關閉連線（宿主程式結束、輸入法被停用）。
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return,
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                (Response::Error(e.to_string()), Flow::Close)
            }
            Err(e) => {
                eprintln!("ime-engine: read failed: {e}");
                return;
            }
        };
        if send_response(&mut conn, &resp).is_err() {
            return;
        }
        if flow == Flow::Close {
            // 等客戶端讀完最後一個回應再關閉，否則它可能讀不到。
            let _ = conn.sync_all();
            return;
        }
    }
}
