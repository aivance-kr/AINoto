'use strict';

const { core, event } = window.__TAURI__;
const $ = (id) => document.getElementById(id);

const VIEWS = {
  not_installed: ['설치 전', '이 PC 에 게시판을 설치합니다. 설치 시작을 누르면 브라우저에서 설치 화면이 열립니다. 몇 분이면 끝납니다.'],
  installing: ['설치 중', '브라우저에 열린 설치 화면을 채워 주세요.'],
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
  const on = status.state === 'on';
  // 설치 직후에는 게시판보다 운영자 로그인을 먼저 권한다
  const welcome = on && status.just_installed;
  $('detail').textContent =
    status.message ||
    (welcome ? '설치가 끝났습니다. 설치할 때 정한 이메일과 비밀번호로 로그인하세요.' : '') ||
    (on ? `http://127.0.0.1:${status.port}` : detail);
  $('setup').hidden = !status.setup_code;
  if ($('code').textContent !== (status.setup_code || '')) {
    $('code').textContent = status.setup_code || '';
    $('copy').textContent = '복사';
  }
  $('open-setup').hidden = !status.setup_code;
  $('start').hidden = status.active;
  $('start').textContent = status.installed ? '켜기' : '설치 시작';
  $('stop').hidden = !status.active || status.state === 'stopping';
  $('stop').textContent = status.installed ? '끄기' : '설치 취소';
  $('login').hidden = !welcome;
  $('open').hidden = !on;
  $('open').classList.toggle('primary', !welcome);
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
$('open-setup').addEventListener('click', () => call('open_setup'));
$('login').addEventListener('click', () => call('open_login'));
$('copy').addEventListener('click', async () => {
  try {
    await navigator.clipboard.writeText($('code').textContent);
    $('copy').textContent = '복사됨';
  } catch {
    // 클립보드를 못 쓰면 바로 Ctrl+C 를 누를 수 있게 골라 둔다
    getSelection().selectAllChildren($('code'));
    $('copy').textContent = 'Ctrl+C 를 누르세요';
  }
});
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
