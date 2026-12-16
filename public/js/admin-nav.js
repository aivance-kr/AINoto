/* 운영 사이드바: 현재 경로에 해당하는 메뉴에 aria-current 표시 (#252) */
(function () {
  var path = location.pathname.replace(/\/+$/, '') || '/';
  var best = null;
  document.querySelectorAll('.admin-side nav a').forEach(function (a) {
    var href = a.getAttribute('href').replace(/\/+$/, '') || '/';
    if (href === '/') return;
    var hit = path === href || (href !== '/admin' && path.indexOf(href + '/') === 0);
    if (hit && (!best || href.length > best.getAttribute('href').length)) best = a;
  });
  if (best) best.setAttribute('aria-current', 'page');
})();
