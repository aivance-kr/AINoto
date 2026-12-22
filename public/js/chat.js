/* 채팅방 화면 (#39): 최신 메시지로 스크롤, 이전 메시지 불러오기. 본문은 textContent 로만 넣는다 */
(function () {
  var log = document.getElementById('chat-log');
  if (!log) return;
  log.scrollTop = log.scrollHeight;

  var more = document.getElementById('chat-more');
  var list = document.getElementById('chat-messages');
  var status = document.getElementById('chat-status');
  if (!more || !list) return;
  var button = more.querySelector('button');
  more.hidden = false;
  log.scrollTop = log.scrollHeight;

  function node(tag, cls, text) {
    var el = document.createElement(tag);
    el.className = cls;
    el.textContent = text;
    return el;
  }

  function item(m) {
    var li = document.createElement('li');
    li.className = 'chat-message';
    li.dataset.id = m.id;
    li.append(
      node('span', 'chat-author', m.nickname), ' ',
      node('time', 'chat-time muted', m.created_at),
      node('p', m.deleted ? 'chat-text chat-deleted' : 'chat-text', m.deleted ? log.dataset.deleted : m.content)
    );
    return li;
  }

  button.addEventListener('click', function () {
    var first = list.firstElementChild;
    button.disabled = true;
    status.textContent = '';
    fetch(log.dataset.url + '?before_id=' + encodeURIComponent(first.dataset.id), {
      credentials: 'same-origin',
      headers: { Accept: 'application/json' }
    }).then(function (r) {
      if (!r.ok) throw new Error(r.status);
      return r.json();
    }).then(function (page) {
      // 읽던 위치가 밀리지 않게 늘어난 높이만큼 내린다
      var before = log.scrollHeight - log.scrollTop;
      var frag = document.createDocumentFragment();
      page.messages.forEach(function (m) { frag.append(item(m)); });
      list.insertBefore(frag, first);
      more.hidden = !page.has_more;
      if (more.hidden) log.focus({ preventScroll: true });
      log.scrollTop = log.scrollHeight - before;
    }).catch(function () {
      status.textContent = log.dataset.error;
    }).finally(function () {
      button.disabled = false;
    });
  });
})();
