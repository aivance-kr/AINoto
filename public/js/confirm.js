// data-confirm 속성이 있는 제출 버튼은 확인 후에만 전송한다.
document.addEventListener('click', function (e) {
  var b = e.target.closest('[data-confirm]');
  if (b && !window.confirm(b.getAttribute('data-confirm'))) e.preventDefault();
});
