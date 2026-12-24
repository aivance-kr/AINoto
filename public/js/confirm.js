// data-confirm 속성이 있는 제출 버튼은 확인 후에만 전송한다.
document.addEventListener('click', function (e) {
  var b = e.target.closest('[data-confirm]');
  if (b && !window.confirm(b.getAttribute('data-confirm'))) e.preventDefault();
});
// data-select-on-focus 입력칸은 포커스하면 전체 선택한다(CSP 가 인라인 onfocus 를 막는다).
document.addEventListener('focusin', function (e) {
  if (e.target.matches('input[data-select-on-focus]')) e.target.select();
});
