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
  restoring: ['복원 중', ''],
  error: ['오류', ''],
};

const PANELS = { backup: '백업·복원', settings: '설정', about: '정보' };

let logTimer = null;
let current = null;
let settings = null;

function show(status) {
  current = status;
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
  $('stop').hidden = !status.active || ['stopping', 'restoring'].includes(status.state);
  $('stop').textContent = status.installed ? '끄기' : '설치 취소';
  $('login').hidden = !welcome;
  $('open').hidden = !on;
  $('open').classList.toggle('primary', !welcome);
  $('use-port').hidden = !status.suggested_port;
  $('use-port').textContent = `${status.suggested_port} 포트로 ${status.installed ? '켜기' : '설치 시작'}`;
  $('start').classList.toggle('primary', !status.suggested_port);
  $('restored').hidden = !status.restored;
  $('restored').textContent = status.restored ? `백업으로 되돌렸습니다: ${status.restored}` : '';
  // 설치 전에는 백업할 것도 되돌릴 곳도 없다
  $('toggle-backup').hidden = !status.installed;
  if (!status.installed) openPanel('backup', false);
  $('open-backups').disabled = !on;
  $('restore').disabled = status.state === 'restoring';
  $('sleep').hidden = !on;
  $('sleep').textContent = status.awake
    ? '게시판이 켜진 동안 PC 가 절전에 들어가지 않게 막고 있습니다.'
    : 'PC 가 절전에 들어가면 게시판도 멈춥니다. 설정에서 절전을 막을 수 있습니다.';
  showShare();
}

function showShare() {
  const on = current?.state === 'on' && settings?.lan;
  $('share').hidden = !on || !settings.url;
  $('no-network').hidden = !on || Boolean(settings.url);
  // 포트부터 정해야 물어볼 주소도 정해진다
  $('ask').hidden = !settings?.new_base_url || Boolean(current?.suggested_port);
}

function showSettings(next) {
  const qrChanged = next.qr !== settings?.qr;
  settings = next;
  $('lan').checked = next.lan;
  $('auto-start').checked = next.auto_start;
  $('auto-serve').checked = next.auto_serve;
  $('keep-awake').checked = next.keep_awake;
  // 입력하는 중이면 덮지 않는다
  if (document.activeElement !== $('port')) $('port').value = next.port;
  $('base-url-row').hidden = !next.base_url;
  $('base-url').textContent = next.base_url || '';
  $('custom').hidden = !next.base_url_is_custom;
  $('new-base-url').textContent = next.new_base_url || '';
  $('url').textContent = next.url || '';
  $('pc').hidden = !next.pc_url;
  $('pc-url').textContent = next.pc_url || '';
  $('env-file').textContent = next.env_file;
  if (qrChanged) {
    const svg = next.qr && new DOMParser().parseFromString(next.qr, 'image/svg+xml').documentElement;
    $('qr').replaceChildren(...(svg ? [svg] : []));
  }
  $('address-row').hidden = next.addresses.length < 2;
  // 고르는 중에 목록이 닫히지 않게 한다
  if (document.activeElement !== $('address')) {
    $('address').replaceChildren(...next.addresses.map((a) => {
      const note = a.is_virtual ? ' · VPN·가상 어댑터' : '';
      return new Option(`${a.ip} (${a.name}${note})`, a.ip, false, a.ip === next.address);
    }));
  }
  showShare();
}

// 주기적으로 읽으므로 실패해도 다른 오류 안내를 지우지 않는다
async function refreshSettings() {
  try {
    showSettings(await core.invoke('settings'));
  } catch (e) {
    $('error').textContent = String(e);
  }
}

async function call(command, args) {
  $('error').textContent = '';
  try {
    return await core.invoke(command, args);
  } catch (e) {
    $('error').textContent = String(e);
  }
}

// 파일 창이 떠 있는 동안 또 누르지 못하게 한다
async function callOnce(id, command) {
  $(id).disabled = true;
  const result = await call(command);
  $(id).disabled = false;
  return result;
}

function openPanel(id, open) {
  $(id).hidden = !open;
  $(`toggle-${id}`).setAttribute('aria-expanded', String(open));
  $(`toggle-${id}`).textContent = open ? `${PANELS[id]} 닫기` : PANELS[id];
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

async function showAbout() {
  const about = await call('about');
  if (!about) return;
  $('desk-version').textContent = about.desk;
  $('server-version').textContent = about.server;
  $('notice').textContent = about.notice;
}

// 인터넷이 없어도 게시판은 쓸 수 있으므로 실패는 알리지 않는다
async function checkUpdate() {
  try {
    const response = await fetch('https://api.github.com/repos/aivance-kr/AINoto/releases?per_page=100');
    if (!response.ok) return;
    const tags = (await response.json()).map((release) => release.tag_name);
    const version = await core.invoke('newer_release', { tags });
    $('update').hidden = !version;
    $('new-version').textContent = version || '';
  } catch {
    // 다음 확인 때 다시 본다
  }
}

// 실패해도 다시 읽어 화면을 실제 값으로 되돌린다
async function save(command, args) {
  await call(command, args);
  const failed = $('error').textContent;
  await refreshSettings();
  if (failed) $('error').textContent = failed;
}

const change = (kind, value) => save('change', { change: { kind, value } });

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
$('use-port').addEventListener('click', () => save('use_port', { port: current.suggested_port }));
$('lan').addEventListener('change', (e) => change('lan', e.target.checked));
$('auto-serve').addEventListener('change', (e) => change('auto_serve', e.target.checked));
$('keep-awake').addEventListener('change', (e) => change('keep_awake', e.target.checked));
$('auto-start').addEventListener('change', (e) => save('set_auto_start', { on: e.target.checked }));
$('address').addEventListener('change', (e) => {
  e.target.blur();
  change('address', e.target.value);
});
$('port-form').addEventListener('submit', (e) => {
  e.preventDefault();
  $('port').blur();
  change('port', $('port').valueAsNumber);
});
$('base-url-yes').addEventListener('click', () => change('base_url', settings.new_base_url));
$('base-url-no').addEventListener('click', () => change('keep_base_url', settings.new_base_url));
$('open-backups').addEventListener('click', () => call('open_backups'));
$('open-backup-dir').addEventListener('click', () => call('open_backup_dir'));
$('copy-backup').addEventListener('click', async () => {
  $('copied').hidden = true;
  const to = await callOnce('copy-backup', 'copy_backup');
  $('copied').hidden = !to;
  $('copied').textContent = to ? `복사했습니다: ${to}` : '';
});
$('restore').addEventListener('click', async () => {
  await callOnce('restore', 'restore_backup');
  $('restore').disabled = current?.state === 'restoring';
});
$('open-licenses').addEventListener('click', () => call('open_licenses'));
$('open-release').addEventListener('click', () => call('open_release', { version: $('new-version').textContent }));
for (const id of Object.keys(PANELS)) {
  $(`toggle-${id}`).addEventListener('click', () => openPanel(id, $(id).hidden));
}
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
event.listen('status', (e) => {
  show(e.payload);
  refreshSettings();
}).then(async () => {
  const status = await call('status');
  if (status) show(status);
  refreshSettings();
});
// 공유기가 PC 의 주소를 바꾸는 것은 따로 알려 주지 않으므로 창이 보이는 동안 살핀다
setInterval(() => {
  if (!document.hidden) refreshSettings();
}, 10000);
showAbout();
checkUpdate();
setInterval(checkUpdate, 24 * 60 * 60 * 1000);
