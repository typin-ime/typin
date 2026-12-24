//! IPC 協定（Seam B）：任意位元組當成請求、回應與一串框來讀。

use ime_protocol::{
    CandidateList, Effect, Preedit, Response, decode_request, decode_response, encode_request,
    encode_response, recv_request, recv_response,
};

/// 讀得懂的訊息重新編碼後必須讀回同樣的內容，薄殼拿到之後做的計算也不得 panic。
pub fn protocol(data: &[u8]) {
    if let Ok(req) = decode_request(data) {
        assert_eq!(decode_request(&encode_request(&req)).unwrap(), req);
    }
    if let Ok(resp) = decode_response(data) {
        assert_eq!(decode_response(&encode_response(&resp)).unwrap(), resp);
        show(&resp);
    }
    // 同樣的位元組當成一串框：長度欄位也由 fuzzer 決定。
    let mut stream = data;
    while recv_request(&mut stream).is_ok() {}
    let mut stream = data;
    while let Ok(resp) = recv_response(&mut stream) {
        show(&resp);
    }
}

/// 薄殼顯示一個回應時會呼叫的計算。
fn show(resp: &Response) {
    let Response::Effects(effects) = resp else {
        return;
    };
    for effect in effects {
        match effect {
            Effect::Preedit(p) => preedit(p),
            Effect::Candidates(list) => candidates(list),
            Effect::HideCandidates
            | Effect::Notice(_)
            | Effect::Commit(_)
            | Effect::Reclaim(_)
            | Effect::PassThrough => {}
        }
    }
}

fn preedit(p: &Preedit) {
    let (text, caret) = p.layout();
    let len = text.encode_utf16().count();
    assert!(caret <= len, "插入點 {caret} 超出 {len}");
    let mut end = 0;
    for span in p.spans() {
        assert_eq!(span.range.start, end, "各塊必須相連");
        end = span.range.end;
    }
    assert_eq!(end, len, "各塊合起來就是整段文字");
}

fn candidates(list: &CandidateList) {
    assert!(!list.page_items().is_empty());
    assert!(list.page() < list.page_count());
    assert_eq!(list.has_previous_page(), list.page() > 0);
    assert_eq!(list.has_next_page(), list.page() + 1 < list.page_count());
}
