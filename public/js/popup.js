// 팝업(이슈 #154): 한 화면에 하나만 연다. "오늘 하루 보지 않기"는 서울 시각 자정까지 이 브라우저에 기억한다.
(function () {
  var KEY = 'ainoto.popup.hide.';
  var DAY = 86400000;
  var KST = 9 * 3600000;

  function nextMidnight(now) {
    return (Math.floor((now + KST) / DAY) + 1) * DAY - KST;
  }

  // 저장소를 못 쓰는 브라우저에서는 닫기만 동작한다
  function isHidden(id) {
    try { return Number(localStorage.getItem(KEY + id)) > Date.now(); } catch (e) { return false; }
  }

  function hide(id) {
    try { localStorage.setItem(KEY + id, String(nextMidnight(Date.now()))); } catch (e) { /* 무시 */ }
  }

  var dialogs = document.querySelectorAll('dialog[data-popup-id]');
  for (var i = 0; i < dialogs.length; i++) {
    var dialog = dialogs[i];
    if (isHidden(dialog.dataset.popupId) || typeof dialog.showModal !== 'function') continue;
    open(dialog);
    break;
  }

  // showModal 이 바깥을 비활성화해 초점을 가두고, Esc 로 닫는다
  function open(d) {
    var previous = document.activeElement;
    d.addEventListener('click', function (event) {
      if (event.target.closest('[data-popup-hide-today]')) {
        hide(d.dataset.popupId);
        d.close();
      } else if (event.target.closest('[data-popup-close]')) {
        d.close();
      }
    });
    d.addEventListener('close', function () {
      if (previous && previous.isConnected && previous.focus) previous.focus();
    });
    d.showModal();
  }
})();
