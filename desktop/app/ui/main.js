'use strict';

const { core, event } = window.__TAURI__;
const $ = (id) => document.getElementById(id);

const VIEWS = {
  not_installed: ['설치 전', '이 PC 에 게시판이 아직 설치되지 않았습니다.'],
  off: ['꺼짐', '켜기를 누르면 게시판을 쓸 수 있습니다.'],
  starting: ['시작 중', '준비가 끝날 때까지 잠시 기다려 주세요.'],
  on: ['켜짐', ''],
  stopping: ['끄는 중', '처리 중인 작업을 마치고 있습니다.'],
  error: ['오류', ''],
};

let logTimer = null;

function show(status) {
  const [label, detail] = VIEWS[status.state];
  document.body.dataset.state = status.state;
  $('label').textContent = label;
  $('detail').textContent =
    status.message || (status.state === 'on' ? `http://127.0.0.1:${status.port}` : detail);
  $('start').hidden = status.active || status.state === 'not_installed';
  $('stop').hidden = !status.active || status.state === 'stopping';
  $('open').hidden = status.state !== 'on';
}

async function call(command) {
  $('error').textContent = '';
  try {
    return await core.invoke(command);
  } catch (e) {
    $('error').textContent = String(e);
  }
}

async function refreshLog() {
  const text = await call('read_log');
  if (text === undefined) return;
  const log = $('log');
  const next = text || '아직 로그가 없습니다.';
  if (log.textContent === next) return;
  // 위로 올려 읽는 중이면 자리를 지킨다
  const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 24;
  log.textContent = next;
  if (atEnd) log.scrollTop = log.scrollHeight;
}

$('start').addEventListener('click', () => call('start'));
$('stop').addEventListener('click', () => call('stop'));
$('open').addEventListener('click', () => call('open_board'));
$('toggle-log').addEventListener('click', () => {
  const open = $('log').hidden;
  $('log').hidden = !open;
  $('toggle-log').setAttribute('aria-expanded', String(open));
  $('toggle-log').textContent = open ? '로그 닫기' : '로그 보기';
  clearInterval(logTimer);
  if (open) {
    refreshLog();
    logTimer = setInterval(refreshLog, 2000);
  }
});

// 먼저 듣기 시작하고 현재 상태를 읽어, 그 사이의 변화를 놓치지 않는다
event.listen('status', (e) => show(e.payload)).then(async () => {
  const status = await call('status');
  if (status) show(status);
});
