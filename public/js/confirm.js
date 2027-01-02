// data-confirm 속성이 있는 제출 버튼은 확인 후에만 전송한다.
document.addEventListener('click', function (e) {
  var b = e.target.closest('[data-confirm]');
  if (b && !window.confirm(b.getAttribute('data-confirm'))) e.preventDefault();
});
// data-select-on-focus 입력칸은 포커스하면 전체 선택한다(CSP 가 인라인 onfocus 를 막는다).
document.addEventListener('focusin', function (e) {
  if (e.target.matches('input[data-select-on-focus]')) e.target.select();
});
// 글쓰기 저장본(post-draft.js, 이슈 #138) 정리. 등록 뒤·로그아웃은 어느 화면에서나 일어나므로 공통 스크립트에 둔다.
(function () {
  var PREFIX = 'ainoto.draft.';
  var MAX_AGE = 3 * 86400000;

  function sweep(shouldRemove) {
    try {
      Object.keys(localStorage).forEach(function (key) {
        if (key.indexOf(PREFIX) === 0 && shouldRemove(key)) localStorage.removeItem(key);
      });
    } catch (e) { /* 저장소를 못 쓰는 브라우저 */ }
  }

  // 서버가 저장·로그아웃·탈퇴에 성공했을 때만 내려주는 쿠키. 검증 오류·세션 만료로는 저장본을 지우지 않는다
  var done = document.cookie.match(/(?:^|; )ainoto_draft_done=([^;]+)/);
  if (done) {
    // 로그아웃·탈퇴는 all: 전부 지우고, 열려 있는 다른 글쓰기 탭의 자동 저장도 멈춘다
    var all = done[1] === 'all';
    sweep(function (key) { return all || key === PREFIX + done[1]; });
    if (all) try { localStorage.setItem('ainoto.logout', String(Date.now())); } catch (e) { /* 무시 */ }
    document.cookie = 'ainoto_draft_done=; Path=/; Max-Age=0; SameSite=Lax';
  }
  sweep(function (key) {
    try { return !(Date.now() - JSON.parse(localStorage.getItem(key)).t < MAX_AGE); } catch (e) { return true; }
  });
})();
