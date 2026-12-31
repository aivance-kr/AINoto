//! 자식 프로세스 실행과 종료. 플랫폼마다 다른 부분을 여기에 모은다.

use crate::{logs::Logs, supervisor::Program};
use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub struct Process {
    child: Child,
    // 핸들이 닫히면 윈도우가 자식을 종료한다. Desk 가 비정상 종료해도 서버가 남지 않는다
    #[cfg(windows)]
    _job: windows::Job,
}

impl Process {
    pub fn spawn(
        program: &Program,
        cwd: &Path,
        env: &[(&str, String)],
        logs: &Logs,
        on_stdout: impl FnMut(&str) + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = command(program);
        command
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in env {
            command.env(key, value);
        }
        #[cfg(windows)]
        let job = {
            windows::accept_ctrl_c()?;
            windows::Job::new()?
        };
        let mut child = command.spawn()?;
        #[cfg(windows)]
        if let Err(e) = job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        if let Some(out) = child.stdout.take() {
            logs.pump(out, on_stdout);
        }
        if let Some(err) = child.stderr.take() {
            logs.pump(err, |_| {});
        }
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// 스스로 끝날 때까지 기다린다.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }

    /// 정상 종료를 요청하고 기다린다. `limit` 을 넘겨 강제 종료했으면 `false`.
    pub fn stop(mut self, limit: Duration, helper: &Program) -> io::Result<bool> {
        let deadline = Instant::now() + limit;
        // 요청이 실패해도 아래에서 기다렸다가 강제 종료한다
        let asked = request_stop(self.id(), helper);
        while Instant::now() < deadline && asked.is_ok() {
            if self.exited()?.is_some() {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.exited()?.is_some() {
            return Ok(true);
        }
        self.child.kill()?;
        self.child.wait()?;
        Ok(false)
    }
}

fn command(program: &Program) -> Command {
    let mut command = Command::new(&program.path);
    command.args(&program.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 검은 창을 띄우지 않으면서 자식만의 콘솔을 준다. Ctrl+C 가 Desk 에는 가지 않는다
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command
}

#[cfg(unix)]
fn request_stop(pid: u32, _helper: &Program) -> io::Result<()> {
    // SAFETY: 아직 회수(wait)하지 않은 자식이라 pid 가 다른 프로세스로 바뀌지 않는다
    match unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// 콘솔을 갈아타야 해서 별도 프로세스가 대신 보낸다. Desk 의 콘솔 상태를 건드리지 않는다.
#[cfg(windows)]
fn request_stop(pid: u32, helper: &Program) -> io::Result<()> {
    let status = command(helper)
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("종료 신호 전달 실패: {status}")))
    }
}

/// 종료 신호 도우미의 본체. `pid` 의 콘솔에 붙어 Ctrl+C 를 보낸다. 윈도우 밖에서는 쓰지 않는다.
pub fn send_ctrl_c(pid: u32) -> io::Result<()> {
    #[cfg(windows)]
    return windows::send_ctrl_c(pid);
    #[cfg(not(windows))]
    {
        let _ = pid;
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use windows_sys::Win32::System::{Console::*, JobObjects::*};

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: 이름·보안 속성 없이 만들고, 받은 핸들은 OwnedHandle 이 닫는다.
            // 구조체는 0 으로 채운 값이 유효하고 크기를 함께 넘긴다
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self(OwnedHandle::from_raw_handle(handle));
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                check(SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&info).cast(),
                    std::mem::size_of_val(&info) as u32,
                ))?;
                Ok(job)
            }
        }

        pub fn assign(&self, child: &Child) -> io::Result<()> {
            // SAFETY: 두 핸들 모두 이 호출 동안 살아 있다
            check(unsafe {
                AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle())
            })
        }
    }

    /// Ctrl+C 무시 설정은 자식이 물려받는다. Desk 를 띄운 쪽이 켜 두었으면 서버가 종료 신호를 못 듣는다.
    pub fn accept_ctrl_c() -> io::Result<()> {
        // SAFETY: 값만 넘기는 호출이다
        check(unsafe { SetConsoleCtrlHandler(None, 0) })
    }

    pub fn send_ctrl_c(pid: u32) -> io::Result<()> {
        // SAFETY: 값만 넘기는 호출이다. 처리기를 끄는 것은 이 프로세스가 자기 신호에 죽지 않게 하기 위해서다
        unsafe {
            FreeConsole();
            check(AttachConsole(pid))?;
            check(SetConsoleCtrlHandler(None, 1))?;
            check(GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0))?;
        }
        // 바로 끝나면 신호가 전달되기 전에 콘솔에서 떨어질 수 있다
        std::thread::sleep(std::time::Duration::from_millis(500));
        Ok(())
    }
}
