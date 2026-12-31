//! 절전 방지. 화면은 꺼질 수 있고, 덮개를 닫거나 직접 절전하는 것은 막지 않는다.

/// 부른 스레드에 묶인다. 그 스레드가 끝나면 윈도우가 스스로 푼다.
#[cfg(windows)]
pub fn keep_awake(on: bool) {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };
    let state = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: 플래그만 넘긴다
    unsafe { SetThreadExecutionState(state) };
}

#[cfg(not(windows))]
pub fn keep_awake(_on: bool) {}
