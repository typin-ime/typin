//! 讓重排的 thread 不被當成背景工作。
//!
//! 引擎是沒有前景視窗的背景程序，Windows 預設會把它的 thread 當成可以省電的工作（EcoQoS），
//! 在 P-core＋E-core 的 CPU 上多半排到 E-core。重排在 E-core 上約慢 2.3 倍（i5-13600KF 實測，
//! 超過 3 ms 的比例 5% 對 81%）。這裡只關掉省電，不鎖核心：P-core 全忙時仍可用 E-core。

/// 告訴系統呼叫端這個 thread 要跑快、不要省電。在重排的 thread 上呼叫一次即可。
/// 回傳是否成功；不支援的系統（Windows 10 1709 以前、非 Windows）回傳 false，照常運作。
pub fn prefer_speed() -> bool {
    imp::prefer_speed()
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        ThreadPowerThrottling,
    };

    pub fn prefer_speed() -> bool {
        // ControlMask 指定由我們決定執行速度，StateMask 為 0 表示關掉節流。
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        // SAFETY: GetCurrentThread 回傳的是代表目前 thread 的虛擬 handle，不必關閉；
        // state 在呼叫期間有效，大小與 ThreadPowerThrottling 要求的結構一致。
        unsafe {
            SetThreadInformation(
                GetCurrentThread(),
                ThreadPowerThrottling,
                (&raw const state).cast(),
                size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
            ) != 0
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn prefer_speed() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(windows)]
    fn prefer_speed_succeeds_on_windows() {
        assert!(super::prefer_speed());
    }
}
