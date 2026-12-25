//! 候選窗與小膠囊的擁有者：正在輸入的視窗。
//!
//! 開始選單這類系統介面疊在一般視窗之上，連最上層視窗都蓋得住；輸入法的視窗要由正在輸入的
//! 視窗擁有，才會跟著顯示在它上面（Windows 對輸入法的要求）。擁有者關閉時，Windows 會連同它
//! 擁有的視窗一起摧毀。

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::ITfContext;
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, IsWindow};
use windows_core::Result;

/// 建立視窗時要求的擁有者，記成最上層的視窗：同一個視窗裡換欄位時不必重建。
pub(crate) struct Owner(Option<HWND>);

impl Owner {
    /// 用 `create` 建立由 `owner` 擁有的視窗；宿主的視窗不能當擁有者時，退回沒有擁有者。
    pub(crate) fn create(
        owner: Option<HWND>,
        create: impl Fn(Option<HWND>) -> Result<HWND>,
    ) -> Result<(HWND, Self)> {
        let window = match owner {
            Some(_) => create(owner).or_else(|_| create(None))?,
            None => create(None)?,
        };
        Ok((window, Self(root(owner))))
    }

    /// `window` 還在，而且是為 `owner` 建立的。
    pub(crate) fn is(&self, window: HWND, owner: Option<HWND>) -> bool {
        // SAFETY: 只查詢。
        unsafe { IsWindow(Some(window)) }.as_bool() && self.0 == root(owner)
    }
}

fn root(window: Option<HWND>) -> Option<HWND> {
    // SAFETY: 只查詢；視窗無效時回傳空值。
    window
        .map(|w| unsafe { GetAncestor(w, GA_ROOT) })
        .filter(|w| !w.is_invalid())
}

/// `context` 的文字所在的視窗；宿主不說時用有鍵盤焦點的視窗。
pub(crate) fn window_of(context: Option<&ITfContext>) -> Option<HWND> {
    // SAFETY: 介面指標有效。
    unsafe {
        context
            .and_then(|c| c.GetActiveView().ok()?.GetWnd().ok())
            .filter(|w| !w.is_invalid())
            .or_else(|| Some(GetFocus()).filter(|w| !w.is_invalid()))
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GW_OWNER, GetWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
        WS_CHILD, WS_POPUP,
    };
    use windows_core::w;

    use super::*;

    fn window(parent: Option<HWND>, style: WINDOW_STYLE) -> Result<HWND> {
        // SAFETY: 系統內建的視窗類別；沒有顯示出來。
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                style,
                0,
                0,
                10,
                10,
                parent,
                None,
                None,
                None,
            )
        }
    }

    fn popup(owner: Option<HWND>) -> (HWND, Owner) {
        Owner::create(owner, |owner| window(owner, WS_POPUP)).unwrap()
    }

    #[test]
    fn a_window_follows_the_window_being_typed_in() {
        let host = window(None, WS_POPUP).unwrap();
        let field = window(Some(host), WS_CHILD).unwrap();
        let other = window(None, WS_POPUP).unwrap();

        let (popup, owner) = popup(Some(field));
        // SAFETY: 只查詢自己的視窗。
        assert_eq!(unsafe { GetWindow(popup, GW_OWNER) }.unwrap(), host);
        assert!(owner.is(popup, Some(field)));
        assert!(owner.is(popup, Some(host)), "同一個視窗裡換欄位");
        assert!(!owner.is(popup, Some(other)));
        assert!(!owner.is(popup, None));

        // SAFETY: 都是這條執行緒自己的視窗。
        unsafe {
            DestroyWindow(host).unwrap();
            assert!(!IsWindow(Some(popup)).as_bool());
            DestroyWindow(other).unwrap();
        }
        assert!(!owner.is(popup, Some(host)), "跟著擁有者一起消失了");
    }

    #[test]
    fn a_window_that_cannot_be_an_owner_is_skipped() {
        let gone = window(None, WS_POPUP).unwrap();
        // SAFETY: 這條執行緒自己的視窗。
        unsafe { DestroyWindow(gone).unwrap() };
        let (popup, _) = popup(Some(gone));
        // SAFETY: 同上。
        unsafe {
            assert!(IsWindow(Some(popup)).as_bool());
            DestroyWindow(popup).unwrap();
        }
    }
}
