// 글쓰기 자동 저장(이슈 #138): 제목과 본문을 이 브라우저에만 저장한다. 키는 회원·게시판·글 단위다.
// 등록 성공·로그아웃·만료 때 지우는 일은 모든 화면에 실리는 confirm.js 가 맡는다.
(function () {
  var form = document.querySelector('form[data-draft-key]');
  var notice = document.getElementById('draft-notice');
  if (!form || !notice || !form.dataset.draftKey) return;

  var KEY = 'ainoto.draft.' + form.dataset.draftKey;
  var MAX_AGE = 3 * 86400000; // confirm.js 의 만료 시간과 같아야 한다
  var INTERVAL = 3000;
  var title = form.elements.title;
  var content = form.elements.content;
  var secret = form.elements.is_secret;

  var baseline = null;     // 서버가 준 내용. 이것과 다르면 저장하지 않은 변경이 있다
  var lastSaved = null;    // 마지막으로 브라우저에 저장한 내용
  var pending = null;      // 복원할지 삭제할지 아직 고르지 않은 저장본
  var otherChanged = false; // 제목·본문이 아닌 칸(태그 등)의 변경
  var submitting = false;
  var stopped = false;

  function logoutMark() {
    try { return localStorage.getItem('ainoto.logout'); } catch (e) { return null; }
  }
  var loadedMark = logoutMark();

  function read() {
    try {
      var d = JSON.parse(localStorage.getItem(KEY));
      return d && Date.now() - d.t < MAX_AGE ? d : null;
    } catch (e) { return null; }
  }
  function remove() {
    lastSaved = null;
    try { localStorage.removeItem(KEY); } catch (e) { /* 저장소를 못 쓰는 브라우저 */ }
  }

  function editor() { return window.tinymce ? window.tinymce.get('content') : null; }
  function editorReady() {
    var ed = editor();
    return !window.tinymce || !!(ed && ed.initialized);
  }
  function current() {
    var ed = editor();
    var html = ed && ed.initialized ? ed.getContent() : content.value;
    return { title: title.value, content: html.replace(/\r\n/g, '\n') };
  }
  function same(a, b) { return !!a && !!b && a.title === b.title && a.content === b.content; }

  // 비밀글은 브라우저에 남기지 않는다
  function save() {
    if (!baseline || pending || stopped) return;
    if (secret.checked) {
      remove();
      return;
    }
    var now = current();
    if (same(now, lastSaved)) return;
    if (same(now, baseline)) {
      if (lastSaved) remove();
      return;
    }
    try {
      localStorage.setItem(KEY, JSON.stringify({ t: Date.now(), title: now.title, content: now.content }));
      lastSaved = now;
    } catch (e) { /* 용량 초과 등: 이탈 경고는 그대로 동작한다 */ }
  }

  function closeNotice() {
    pending = null;
    notice.hidden = true;
    title.focus();
  }
  notice.addEventListener('click', function (event) {
    if (!pending) return;
    if (event.target.closest('[data-draft-restore]')) {
      var ed = editor();
      title.value = pending.title;
      if (ed) ed.setContent(pending.content);
      content.value = pending.content;
      closeNotice();
      save();
    } else if (event.target.closest('[data-draft-discard]')) {
      remove();
      closeNotice();
    }
  });

  function start() {
    var now = current();
    baseline = { title: title.defaultValue, content: now.content };
    // 검증 오류로 돌아온 화면의 내용은 아직 서버에 저장되지 않았다
    if (form.dataset.draftUnsaved === '1') otherChanged = true;
    if (secret.checked) {
      remove();
      return;
    }
    var draft = read();
    if (!draft) return;
    if (same(draft, now)) {
      lastSaved = now;
      return;
    }
    pending = draft;
    notice.querySelector('[data-draft-time]').textContent = new Date(draft.t).toLocaleString('ko-KR', { timeZone: 'Asia/Seoul' });
    notice.hidden = false;
  }

  // 편집기는 비동기로 뜬다. 준비된 뒤의 본문을 기준으로 삼아야 정규화 차이를 변경으로 보지 않는다
  var waiting = setInterval(function () {
    if (!editorReady()) return;
    clearInterval(waiting);
    start();
    setInterval(save, INTERVAL);
  }, 100);

  form.addEventListener('input', function (event) {
    if (event.target !== title) otherChanged = true;
  });
  secret.addEventListener('change', function () {
    if (secret.checked) save();
  });
  form.addEventListener('submit', function (event) {
    if (event.defaultPrevented) return;
    save();
    submitting = true;
  });
  document.addEventListener('visibilitychange', function () {
    if (document.visibilityState === 'hidden') save();
  });
  window.addEventListener('pageshow', function (event) {
    if (!event.persisted) return;
    submitting = false;
    // 로그아웃한 뒤 뒤로 가기로 되살아난 화면은 저장하지 않고 서버에서 다시 받는다
    if (logoutMark() !== loadedMark) {
      stopped = submitting = true;
      location.reload();
    }
  });
  window.addEventListener('beforeunload', function (event) {
    if (submitting || !baseline) return;
    if (!otherChanged && same(current(), baseline)) return;
    save();
    event.preventDefault();
    event.returnValue = '';
  });

  window.addEventListener('storage', function (event) {
    if (event.key === 'ainoto.logout') stopped = true; // 다른 탭에서 로그아웃·탈퇴
  });
})();
