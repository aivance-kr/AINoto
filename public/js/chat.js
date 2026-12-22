/* 채팅방 화면(#39)과 실시간 연결(#40). 본문은 textContent 로만 넣는다(HTML 로 해석하지 않음) */
(function () {
  var root = document.getElementById('chat');
  if (!root) return;
  var T = root.dataset;
  function $(id) { return document.getElementById('chat-' + id); }
  var log = $('log'), list = $('messages'), more = $('more'), status = $('status'), empty = $('empty');
  var form = $('form'), input = $('input'), error = $('error'), jump = $('jump');
  var MAX_ROWS = 600;
  var rows = {};      // 메시지 id → li
  var gone = {};      // 삭제된 메시지 id
  var pending = [];   // 아직 저장을 확인받지 못한 내 메시지
  var me = null;

  function node(tag, cls, text) {
    var el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text) el.textContent = text;
    return el;
  }

  function button(text, onClick) {
    var b = node('button', 'chat-act', text);
    b.type = 'button';
    b.addEventListener('click', onClick);
    return b;
  }

  // ── 스크롤 ──
  function nearBottom() { return log.scrollHeight - log.scrollTop - log.clientHeight < 80; }
  function toBottom() { log.scrollTop = log.scrollHeight; jump.hidden = true; }

  /** 목록을 바꾸면서 맨 아래를 보고 있었으면 계속 맨 아래에 둔다. */
  function keepBottom(change, force) {
    var stick = force || nearBottom();
    change();
    if (stick) toBottom();
    return stick;
  }

  // ── 메시지 그리기 ──
  /** http(s) 주소만 링크로 바꾸고 나머지는 글자 그대로 둔다. */
  function fill(el, text) {
    var re = /https?:\/\/[^\s<>"']+/gi, at = 0, m;
    while ((m = re.exec(text))) {
      var url = m[0].replace(/[.,!?;:)\]}]+$/, '');
      try { new URL(url); } catch (e) { continue; }
      el.append(text.slice(at, m.index));
      var a = node('a', '', url);
      a.href = url;
      a.target = '_blank';
      a.rel = 'noopener noreferrer';
      el.append(a);
      at = m.index + url.length;
    }
    el.append(text.slice(at));
  }

  function neighbour(li, step) {
    do { li = li[step]; } while (li && !li.dataset.at);
    return li;
  }

  function minutes(at) { return Date.parse(at.replace(' ', 'T') + ':00Z') / 60000; }

  /** 앞 메시지와 견줘 날짜 구분선을 넣고, 같은 사람이 5분 안에 이어 쓴 글은 묶는다. */
  function dress(li) {
    if (!li) return;
    var prev = neighbour(li, 'previousElementSibling');
    var day = li.dataset.at.slice(0, 10);
    var newDay = !prev || prev.dataset.at.slice(0, 10) !== day;
    var mark = li.querySelector('.chat-date');
    if (newDay && !mark) li.prepend(node('span', 'chat-date', day));
    if (!newDay && mark) mark.remove();
    li.classList.toggle('chat-same', !newDay && prev.dataset.user === li.dataset.user &&
      minutes(li.dataset.at) - minutes(prev.dataset.at) < 5);
  }

  function addDelete(li) {
    var mine = me && (me.role === 'admin' || String(me.user_id) === li.dataset.user);
    var old = li.querySelector('.chat-act');
    if (old) old.remove();
    if (!mine || li.dataset.gone) return;
    li.querySelector('.chat-text').before(button(T['delete'], function () {
      if (window.confirm(T.delete_confirm)) transmit({ type: 'delete', message_id: Number(li.dataset.id) });
    }));
  }

  function build(m) {
    var li = node('li', 'chat-message');
    li.dataset.id = m.id;
    li.dataset.user = m.user_id;
    li.dataset.at = m.created_at;
    var time = node('time', 'chat-time muted', m.created_at.slice(11));
    time.dateTime = m.created_at.replace(' ', 'T') + '+09:00';
    var text = node('p', 'chat-text');
    fill(text, m.content);
    li.append(node('span', 'chat-author', m.nickname), ' ', time, text);
    return li;
  }

  function markDeleted(id) {
    gone[id] = true;
    var li = rows[id];
    if (!li) return;
    var text = li.querySelector('.chat-text');
    text.className = 'chat-text chat-deleted';
    text.textContent = T.deleted_message;
    li.dataset.gone = '1';
    addDelete(li);
  }

  /** 같은 id 는 한 번만, 늦게 온 메시지도 id 순서 자리에 넣는다. 새로 넣었으면 li. */
  function add(m) {
    if (rows[m.id]) return null;
    var li = build(m), after = null;
    var at = list.lastElementChild;
    while (at && (!at.dataset.id || Number(at.dataset.id) > m.id)) {
      if (at.dataset.id) after = at;
      at = at.previousElementSibling;
    }
    // 더 큰 id 가 없으면 보내는 중인 내 메시지 앞에 둔다
    list.insertBefore(li, after || list.querySelector('.chat-pending'));
    rows[m.id] = li;
    if (m.deleted || gone[m.id]) markDeleted(m.id);
    addDelete(li);
    dress(li);
    dress(neighbour(li, 'nextElementSibling'));
    empty.hidden = true;
    return li;
  }

  function ids() {
    var all = Object.keys(rows).map(Number);
    return all.length ? { first: Math.min.apply(null, all), last: Math.max.apply(null, all) } : { first: null, last: null };
  }

  /** 오래 켜 둔 화면이 무거워지지 않게 위쪽을 덜어낸다. 필요하면 다시 불러온다. */
  function trim() {
    while (list.children.length > MAX_ROWS) {
      var li = list.firstElementChild;
      if (li.dataset.id) { delete rows[li.dataset.id]; more.hidden = false; }
      li.remove();
    }
    dress(list.querySelector('[data-id]'));
  }

  function notice(text) {
    keepBottom(function () {
      var li = node('li', 'chat-notice', text);
      li.setAttribute('aria-hidden', 'true');
      list.insertBefore(li, list.querySelector('.chat-pending'));
    });
  }

  // ── 이전 메시지 ──
  var loading = false;
  function loadOlder() {
    var first = ids().first;
    if (loading || more.hidden || first === null) return;
    loading = true;
    status.textContent = '';
    var btn = more.querySelector('button');
    btn.disabled = true;
    fetch(T.url + '/messages?before_id=' + first, {
      credentials: 'same-origin', headers: { Accept: 'application/json' }
    }).then(function (r) {
      if (!r.ok) throw new Error(r.status);
      return r.json();
    }).then(function (page) {
      if (ids().first !== first) return; // 그 사이 목록을 새로 그렸다
      // 읽던 위치가 밀리지 않게 늘어난 높이만큼 내린다
      var below = log.scrollHeight - log.scrollTop;
      page.messages.reverse().forEach(add);
      var focused = document.activeElement === btn;
      more.hidden = !page.has_more;
      if (more.hidden && focused) log.focus({ preventScroll: true });
      log.scrollTop = log.scrollHeight - below;
    }).catch(function () {
      status.textContent = T.load_failed;
    }).finally(function () {
      btn.disabled = false;
      loading = false;
    });
  }

  // ── 낭독: 1초씩 모아 세 건까지만 읽고, 많으면 개수만 알린다 ──
  var heard = [], hearing = 0;
  function announce(m) {
    heard.push(m.nickname + ': ' + m.content);
    if (hearing) return;
    hearing = setTimeout(function () {
      $('announce').textContent = heard.length > 3 ? T.new_count.replace('{count}', heard.length) : heard.join('\n');
      heard = [];
      hearing = 0;
    }, 1000);
  }

  // ── 내 메시지 ──
  function uuid() {
    if (window.crypto.randomUUID) return window.crypto.randomUUID();
    // http 로 연 화면에는 randomUUID 가 없다
    var b = window.crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    var h = Array.from(b, function (n) { return (n + 256).toString(16).slice(1); }).join('');
    return [h.slice(0, 8), h.slice(8, 12), h.slice(12, 16), h.slice(16, 20), h.slice(20)].join('-');
  }

  function findPending(key) {
    return pending.filter(function (p) { return p.key === key; })[0];
  }

  function dropPending(p) {
    clearTimeout(p.timer);
    pending = pending.filter(function (q) { return q !== p; });
    p.li.remove();
  }

  function note(p, failed, text) {
    clearTimeout(p.timer);
    p.failed = failed;
    p.li.classList.toggle('chat-failed', failed);
    p.note.textContent = text;
    if (!failed) return;
    p.note.append(
      button(T.retry, function () { deliver(p); }),
      button(T.discard, function () { dropPending(p); input.focus(); })
    );
  }

  /** 보낸다. 답이 없으면 연결이 죽은 것으로 보고 다시 붙는다(같은 식별자로 다시 보내 중복되지 않는다). */
  function deliver(p) {
    note(p, false, T.sending);
    if (transmit({ type: 'send', client_msg_id: p.key, content: p.text })) {
      p.timer = setTimeout(function () { if (ws) ws.close(); }, 15000);
    }
  }

  function submit() {
    var text = input.value.trim();
    var bad = !text ? T.empty : Array.from(text).length > Number(T.max) ? T.too_long : '';
    error.textContent = bad;
    if (bad) return;
    var p = { key: uuid(), text: text, li: node('li', 'chat-message chat-pending'), note: node('span', 'chat-note') };
    p.li.append(node('p', 'chat-text', text), p.note);
    pending.push(p);
    keepBottom(function () { list.append(p.li); empty.hidden = true; }, true);
    input.value = '';
    grow();
    deliver(p);
  }

  function received(m) {
    var p = m.client_msg_id && me && m.user_id === me.user_id && findPending(m.client_msg_id);
    var added;
    var stuck = keepBottom(function () {
      if (p) dropPending(p);
      added = add(m);
    }, Boolean(p));
    if (!added || p) return;
    if (stuck) trim(); else jump.hidden = false;
    if (me && m.user_id !== me.user_id) announce(m);
  }

  // ── 접속자 ──
  var people = null;
  function showPeople(users) {
    var next = {};
    users.forEach(function (u) { next[u.user_id] = u.nickname; });
    if (people) {
      var said = [];
      Object.keys(next).forEach(function (id) { if (!(id in people)) said.push(T.joined.replace('{name}', function () { return next[id]; })); });
      Object.keys(people).forEach(function (id) { if (!(id in next)) said.push(T.left.replace('{name}', function () { return people[id]; })); });
      // 한꺼번에 드나들면 대화를 가리므로 알리지 않는다
      if (said.length <= 3) said.forEach(notice);
    }
    people = next;
    $('online').textContent = T.online.replace('{count}', users.length);
    $('people').replaceChildren.apply($('people'), users.map(function (u) { return node('li', '', u.nickname); }));
  }

  // ── 연결 ──
  var ws = null, ready = false, stopped = false, tries = 0, timer = 0, steady = 0, lastError = '';

  function show(state, text) {
    $('state').dataset.state = state;
    $('state').textContent = text;
  }

  function transmit(frame) {
    if (!ready || !ws || ws.readyState !== WebSocket.OPEN) return false;
    ws.send(JSON.stringify(frame));
    return true;
  }

  /** 다시 시도해도 소용없을 때. 지난 메시지는 계속 볼 수 있다. */
  function stop(reason) {
    stopped = true;
    show('stopped', (reason ? reason + ' ' : '') + T.status_stopped);
    form.hidden = true;
    pending.forEach(function (p) { note(p, false, T.not_sent); });
  }

  function retry(reason) {
    if (stopped || timer) return;
    show('retry', (reason ? reason + ' ' : '') + T.status_retry);
    var base = Math.min(30, Math.pow(2, tries++)) * 1000;
    timer = setTimeout(connect, base + Math.random() * base * 0.5);
  }

  function csrf() {
    try { return JSON.parse(document.body.getAttribute('hx-headers'))['X-CSRF-TOKEN']; } catch (e) { return ''; }
  }

  function connect() {
    clearTimeout(timer);
    timer = 0;
    if (ws || stopped) return;
    var sock = ws = { close: function () {}, readyState: -1 }; // 입장권을 받는 동안 자리를 잡아 둔다
    if (!tries) show('connecting', T.status_connecting);
    fetch(T.url + '/ticket', {
      method: 'POST', credentials: 'same-origin',
      headers: { Accept: 'application/json', 'X-CSRF-TOKEN': csrf() }
    }).then(function (r) {
      if (r.ok) return r.json();
      if (r.status >= 500 || r.status === 429 || r.status === 408) throw new Error(r.status);
      return r.json().catch(function () { return {}; }).then(function (body) { stop(body.error); return null; });
    }).then(function (body) {
      ws = null;
      if (body) open(body.ticket);
    }).catch(function () {
      if (ws === sock) ws = null;
      retry('');
    });
  }

  function open(ticket) {
    var sock = ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + T.ws);
    var slow = setTimeout(function () { sock.close(); }, 15000);
    lastError = '';
    sock.onopen = function () {
      var seen = ids();
      sock.send(JSON.stringify({ type: 'auth', ticket: ticket, first_seen_id: seen.first, last_seen_id: seen.last }));
    };
    sock.onmessage = function (e) {
      var f = JSON.parse(e.data);
      if (f.type === 'ready') clearTimeout(slow);
      if (on[f.type]) on[f.type](f);
    };
    sock.onclose = function (e) {
      clearTimeout(slow);
      clearTimeout(steady);
      ws = null;
      ready = false;
      pending.forEach(function (p) { clearTimeout(p.timer); });
      // 권한 없음·금지(4403), 방이나 채팅이 닫힘(4404)
      if (e.code === 4403 || e.code === 4404) stop(lastError);
      else retry(e.code === 4429 ? lastError : ''); // 4429 는 접속 한도 초과
    };
  }

  var on = {
    ready: function (f) {
      me = f.me;
      ready = true;
      steady = setTimeout(function () { tries = 0; }, 10000);
      show('online', T.status_online);
      showPeople(f.presence);
      if (f.reset) {
        keepBottom(function () {
          Object.keys(rows).forEach(function (id) { rows[id].remove(); });
          list.querySelectorAll('.chat-notice').forEach(function (li) { li.remove(); });
          rows = {};
          more.hidden = false;
        }, true);
        notice(T.reset_notice);
      }
      keepBottom(function () {
        f.deleted_ids.forEach(markDeleted);
        Object.keys(rows).forEach(function (id) { addDelete(rows[id]); });
        f.messages.forEach(received);
      });
      pending.slice().forEach(function (p) { if (!p.failed) deliver(p); });
    },
    message: function (f) { received(f.message); },
    ack: function (f) {
      var p = findPending(f.client_msg_id);
      if (p) keepBottom(function () { dropPending(p); add(f.message); }, true);
    },
    deleted: function (f) { markDeleted(f.message_id); },
    presence: function (f) { showPeople(f.users); },
    error: function (f) {
      lastError = f.message;
      var p = f.client_msg_id && findPending(f.client_msg_id);
      if (p) keepBottom(function () { note(p, true, T.not_sent + ' — ' + f.message + ' '); });
      else if (ready) error.textContent = f.message;
    }
  };

  // ── 입력 ──
  function grow() {
    input.style.height = 'auto';
    input.style.height = input.scrollHeight + 2 + 'px';
  }
  input.addEventListener('input', function () { error.textContent = ''; grow(); });
  input.addEventListener('keydown', function (e) {
    // 한글 조합 중의 Enter 는 글자를 확정하는 키다(229 는 사파리)
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    submit();
  });
  form.addEventListener('submit', function (e) { e.preventDefault(); submit(); input.focus(); });
  jump.addEventListener('click', function () { toBottom(); input.focus(); });
  more.querySelector('button').addEventListener('click', loadOlder);
  log.addEventListener('scroll', function () {
    if (log.scrollTop < 60) loadOlder();
    if (log.clientHeight !== height) return; // 높이가 바뀌며 생긴 스크롤은 사람이 움직인 것이 아니다
    following = nearBottom();
    if (following) jump.hidden = true;
  });
  // 창·키보드 때문에 목록 높이가 바뀌어도 맨 아래를 보고 있었으면 그대로 따라간다
  var following = true, height = log.clientHeight;
  if (window.ResizeObserver) {
    new ResizeObserver(function () {
      height = log.clientHeight;
      if (following) toBottom();
    }).observe(log);
  }

  // 좁은 화면: 입력창이 가상 키보드 위에 붙고 목록이 남은 높이를 채우도록 잰 값을 CSS 로 넘긴다.
  // 키보드로 화면이 낮아지면 머리글을 밀어 올려 목록 자리를 만든다
  var view = window.visualViewport;
  var tight = false;
  function fit() {
    if (view.scale > 1.01) return; // 손가락으로 확대한 것은 키보드가 아니다
    var low = view.height < 480;
    var from = low ? root.getBoundingClientRect().top : -window.scrollY;
    root.style.setProperty('--chat-top', Math.round(log.getBoundingClientRect().top - from + form.offsetHeight + 8) + 'px');
    root.style.setProperty('--chat-vh', view.height + 'px');
    root.style.setProperty('--chat-kb', Math.max(0, window.innerHeight - view.height - view.offsetTop) + 'px');
    if (low && !tight && document.activeElement === input) root.scrollIntoView({ block: 'start' });
    tight = low;
  }

  // ── 시작 ──
  list.querySelectorAll('[data-id]').forEach(function (li) {
    rows[li.dataset.id] = li;
    var time = li.querySelector('.chat-time'), text = li.querySelector('.chat-text');
    time.dateTime = li.dataset.at.replace(' ', 'T') + '+09:00';
    time.textContent = li.dataset.at.slice(11);
    if (text.classList.contains('chat-deleted')) li.dataset.gone = '1';
    else { var raw = text.textContent; text.textContent = ''; fill(text, raw); }
    dress(li);
  });
  more.hidden = !more.dataset.more;
  $('bar').hidden = false;
  if (!window.WebSocket) { toBottom(); return stop(''); }
  form.hidden = false;
  if (view) { view.addEventListener('resize', fit); view.addEventListener('scroll', fit); fit(); }
  toBottom();
  connect();
  window.addEventListener('online', function () { if (timer) { tries = 0; connect(); } });
  window.addEventListener('offline', function () { if (ws) ws.close(); });
  window.addEventListener('pageshow', function (e) { if (e.persisted && !ws) connect(); });
})();
