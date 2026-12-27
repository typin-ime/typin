//! 引擎斷線期間定時叫醒文字服務，讓它自己重連；否則警示會一直留到使用者下次按鍵。

use std::rc::Rc;
use std::time::Duration;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_MESSAGE,
    KillTimer, RegisterClassExW, SetTimer, SetWindowLongPtrW, UnregisterClassW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_TIMER, WNDCLASSEXW,
};
use windows_core::{PCWSTR, Result, w};

const CLASS: PCWSTR = w!("TypinRetryTimer");
const TIMER: usize = 1;

type Tick = Rc<dyn Fn()>;

pub struct RetryTimer {
    hwnd: HWND,
    instance: HINSTANCE,
    /// 視窗程序經由 GWLP_USERDATA 讀它，所以放在固定位址。
    _tick: Box<Tick>,
}

impl RetryTimer {
    /// 每隔 `every` 呼叫一次 `tick`，直到丟掉為止。
    pub fn start(every: Duration, tick: Tick) -> Result<Self> {
        let instance = crate::candidate::this_module();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: 結構有效；同一個類別已經註冊過時會失敗，沿用即可。
        unsafe { RegisterClassExW(&class) };
        // SAFETY: 類別剛註冊；只收計時訊息，不顯示。
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS,
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )?
        };
        let tick = Box::new(tick);
        // SAFETY: 位址在視窗存活期間不變（Drop 先摧毀視窗）。
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *tick as isize);
            SetTimer(Some(hwnd), TIMER, every.as_millis() as u32, None);
        }
        Ok(Self {
            hwnd,
            instance,
            _tick: tick,
        })
    }
}

impl Drop for RetryTimer {
    fn drop(&mut self) {
        // SAFETY: 先摧毀視窗，視窗程序就不會再讀回呼。還有別的視窗在用類別時取消註冊會失敗，無妨。
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER);
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wparam.0 == TIMER {
        // SAFETY: 指標來自 `start`，視窗存活期間有效；先複製一份，回呼途中丟掉計時器也不會懸空。
        let tick =
            unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Tick).as_ref() }.cloned();
        if let Some(tick) = tick {
            tick();
        }
        return LRESULT(0);
    }
    // SAFETY: 照原樣轉交。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Instant;

    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};

    use super::*;

    fn pump(until: impl Fn() -> bool, limit: Duration) {
        let start = Instant::now();
        while !until() && start.elapsed() < limit {
            let mut msg = MSG::default();
            // SAFETY: 只處理這條執行緒的訊息。
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn ticks_until_dropped_even_from_inside_a_tick() {
        let ticks = Rc::new(Cell::new(0));
        let slot: Rc<RefCell<Option<RetryTimer>>> = Rc::default();
        let (count, own) = (ticks.clone(), slot.clone());
        let timer = RetryTimer::start(
            Duration::from_millis(10),
            Rc::new(move || {
                count.set(count.get() + 1);
                if count.get() == 2 {
                    own.borrow_mut().take();
                }
            }),
        )
        .unwrap();
        *slot.borrow_mut() = Some(timer);
        pump(|| ticks.get() == 2, Duration::from_secs(5));
        assert_eq!(ticks.get(), 2);
        pump(|| false, Duration::from_millis(60));
        assert_eq!(ticks.get(), 2, "a dropped timer never ticks again");
    }
}
