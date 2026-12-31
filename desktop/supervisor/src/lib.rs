//! AINoto Desk 의 서버 감독. 자식 프로세스 실행·상태 확인·재시작·정상 종료와 로그 보관을 맡는다.

pub mod backup;
mod env_file;
mod health;
pub mod logs;
pub mod net;
mod policy;
mod power;
mod process;
pub mod settings;
mod supervisor;

pub use process::send_ctrl_c;
pub use supervisor::{Config, Program, State, Status, Supervisor, Timing};
