/* 운영 상단 메뉴: 현재 경로의 메뉴·그룹 표시(#252), 바깥 클릭·Esc 로 펼친 그룹 닫기 */
(function () {
  var nav = document.querySelector('.admin-nav');
  if (!nav) return;

  var path = location.pathname.replace(/\/+$/, '') || '/';
  var best = null;
  nav.querySelectorAll('a').forEach(function (a) {
    var href = a.getAttribute('href').replace(/\/+$/, '') || '/';
    if (href === '/') return;
    var hit = path === href || (href !== '/admin' && path.indexOf(href + '/') === 0);
    if (hit && (!best || href.length > best.getAttribute('href').length)) best = a;
  });
  if (best) {
    best.setAttribute('aria-current', 'page');
    var current = best.closest('.admin-group');
    if (current) current.classList.add('is-current');
  }

  var groups = nav.querySelectorAll('.admin-group');
  function closeExcept(keep) {
    groups.forEach(function (g) { if (g !== keep) g.open = false; });
  }
  // details[name] 미지원 브라우저에서도 한 번에 한 그룹만 열리게 한다
  document.addEventListener('click', function (e) {
    closeExcept(e.target.closest('.admin-group'));
  });
  // 키보드로 메뉴 밖으로 나가면 닫는다
  nav.addEventListener('focusout', function (e) {
    if (e.relatedTarget) closeExcept(e.relatedTarget.closest('.admin-group'));
  });
  document.addEventListener('keydown', function (e) {
    if (e.key !== 'Escape') return;
    var open = nav.querySelector('.admin-group[open]');
    if (!open) return;
    var inside = open.contains(document.activeElement);
    open.open = false;
    if (inside) open.querySelector('summary').focus();
  });
})();
