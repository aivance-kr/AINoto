//! 비정상 종료 뒤 재시작 간격. 시각을 인자로 받아 실제로 기다리지 않고 테스트한다.

use std::time::Duration;

const FIRST_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(30);
/// 연속 실패가 이 횟수에 이르면 다시 시작하지 않는다.
const MAX_FAILURES: u32 = 5;
/// 이만큼 버텼으면 이전 실패와 이어진 것으로 보지 않는다.
const STABLE_AFTER: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct RestartPolicy {
    failures: u32,
}

impl RestartPolicy {
    /// 자식이 `uptime` 만에 죽었다. 다음 시작까지 기다릴 시간, 포기해야 하면 `None`.
    pub fn next_delay(&mut self, uptime: Duration) -> Option<Duration> {
        if uptime >= STABLE_AFTER {
            self.failures = 0;
        }
        self.failures += 1;
        (self.failures < MAX_FAILURES)
            .then(|| (FIRST_DELAY * 2u32.pow(self.failures - 1)).min(MAX_DELAY))
    }

    /// 운영자가 직접 켜면 처음부터 센다.
    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_secs(1);

    #[test]
    fn delays_grow_then_give_up() {
        let mut p = RestartPolicy::default();
        let delays: Vec<_> = (0..5)
            .map(|_| p.next_delay(SOON).map(|d| d.as_secs()))
            .collect();
        assert_eq!(delays, [Some(1), Some(2), Some(4), Some(8), None]);
    }

    #[test]
    fn stable_run_and_manual_start_forget_earlier_failures() {
        let mut p = RestartPolicy::default();
        for _ in 0..3 {
            p.next_delay(SOON);
        }
        assert_eq!(p.next_delay(STABLE_AFTER), Some(FIRST_DELAY));
        p.next_delay(SOON);
        p.reset();
        assert_eq!(p.next_delay(SOON), Some(FIRST_DELAY));
    }
}
