// 채팅방 목록의 접속 인원을 화면이 뜬 뒤 다시 맞춘다.
// 방에서 나오며 연 목록은 이전 화면의 웹소켓이 닫히기 전에 서버가 그려서, 방금 나온 사람까지 세어져 있다.
(function () {
  var root = document.querySelector('[data-online-url]');
  if (!root) return;
  var text = root.getAttribute('data-online-text') || '{count}';

  function apply(body) {
    document.querySelectorAll('[data-online-room]').forEach(function (el) {
      var n = body.rooms[el.getAttribute('data-online-room')];
      if (n !== undefined) el.textContent = text.replace('{count}', n);
    });
    var total = document.querySelector('[data-online-total]');
    if (total) total.textContent = total.getAttribute('data-online-total').replace('{count}', body.total);
    var button = document.querySelector('[data-online-confirm]');
    if (!button) return;
    if (body.total) button.setAttribute('data-confirm', button.getAttribute('data-online-confirm').replace('{count}', body.total));
    else button.removeAttribute('data-confirm');
  }

  function refresh() {
    fetch(root.getAttribute('data-online-url'), { credentials: 'same-origin', headers: { Accept: 'application/json' } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (body) { if (body) apply(body); })
      .catch(function () {}); // 실패하면 처음 그린 숫자를 그대로 둔다
  }

  // pageshow 는 처음 열 때와 뒤로 가기로 되살아날 때 모두 온다. 이전 연결이 닫힐 시간을 조금 둔다
  window.addEventListener('pageshow', function () { setTimeout(refresh, 1000); });
})();
