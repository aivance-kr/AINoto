// 글쓰기 화면 AI 제안: 결과를 보여 주기만 하고, "적용"을 눌러야 폼 필드에 들어간다.
(function () {
  var box = document.getElementById('ai-assist');
  if (!box) return;
  var btn = document.getElementById('ai-suggest-btn');
  var out = document.getElementById('ai-suggest-result');
  var csrf = '';
  try { csrf = JSON.parse(document.body.getAttribute('hx-headers'))['X-CSRF-TOKEN']; } catch (e) {}

  function el(tag, text, cls) {
    var n = document.createElement(tag);
    if (text !== undefined) n.textContent = text;
    if (cls) n.className = cls;
    return n;
  }
  function row(label, value, apply) {
    var r = el('div', undefined, 'ai-row');
    r.appendChild(el('strong', label + ': '));
    r.appendChild(el('span', value));
    var b = el('button', '적용', 'btn btn-secondary');
    b.type = 'button';
    b.addEventListener('click', function () { apply(); b.disabled = true; b.textContent = '적용됨'; });
    r.appendChild(b);
    out.appendChild(r);
  }
  function message(text) { out.textContent = ''; out.appendChild(el('p', text, 'muted')); }

  btn.addEventListener('click', function () {
    var content = (window.tinymce && tinymce.get('content')) ? tinymce.get('content').getContent() : (document.getElementById('content') || {}).value || '';
    var src = document.querySelector('textarea[data-editor="tinymce"]');
    var fd = new FormData();
    fd.append('board', (src && src.getAttribute('data-board')) || '');
    fd.append('title', document.getElementById('title').value);
    fd.append('content', content);
    btn.disabled = true;
    message('제안을 가져오는 중…');
    fetch(box.getAttribute('data-url'), { method: 'POST', headers: { 'X-CSRF-TOKEN': csrf }, body: fd, credentials: 'same-origin' })
      .then(function (r) { return r.json().catch(function () { return {}; }).then(function (j) { return { ok: r.ok, j: j }; }); })
      .then(function (x) {
        if (!x.ok) { message(x.j.error || '제안을 가져오지 못했습니다.'); return; }
        out.textContent = '';
        var s = x.j;
        if (s.title) row('제목', s.title, function () { document.getElementById('title').value = s.title; });
        if (s.summary) row('검색 설명', s.summary, function () { document.getElementById('meta_description').value = s.summary; });
        if (s.tags && s.tags.length) row('태그', s.tags.join(', '), function () { document.getElementById('tags').value = s.tags.join(', '); });
      })
      .catch(function () { message('제안을 가져오지 못했습니다.'); })
      .then(function () { btn.disabled = false; });
  });
})();
