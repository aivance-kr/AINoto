#!/usr/bin/env node
// 채팅 부하 측정 (이슈 #41). 의존성 없음, Node 22 이상.
// 서버를 미리 띄우고 load1@test.dev ~ loadN@test.dev 계정(비밀번호 공통)과 방을 만들어 둔다.
//   load      동시 접속 유지 + 한 방에 초당 RATE 건 전송, 전달 지연 p50/p95/p99
//   hold      아무것도 보내지 않고 DURATION 초 동안 연결이 유지되는지
//   reconnect 접속해 두고 서버 재시작을 기다린다. 화면(chat.js)과 같은 간격으로 다시 붙는다
// 로그인은 IP 당 15분에 30회로 막히므로 서버를 TRUST_PROXY=true 로 띄운다. 로그인 때만 계정마다 다른
// 주소를 보내고, 입장권·웹소켓은 모두 실제 주소(같은 IP)로 나간다. 로컬 측정용 서버에만 쓴다.
// 프록시를 거쳐 잴 때는 AINOTO_URL 에 프록시, LOGIN_URL 에 서버 주소를 준다.
// 사용: PASSWORD=... USERS=200 RATE=20 DURATION=40 node scripts/chat-load.mjs load
const MODE = process.argv[2] ?? 'load';
const BASE = process.env.AINOTO_URL ?? 'http://127.0.0.1:3000';
const LOGIN = process.env.LOGIN_URL ?? BASE;
const SLUG = process.env.SLUG ?? 'lobby';
const [USERS, RATE, SECONDS] = [['USERS', 200], ['RATE', 20], ['DURATION', 40]].map(([k, d]) => Number(process.env[k] ?? d));
const PASSWORD = process.env.PASSWORD;
if (!PASSWORD) throw new Error('PASSWORD 가 필요합니다');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pick = (html, re) => html.match(re)?.[1] ?? '';

class Client {
  constructor(n) { Object.assign(this, { n, cookies: new Map(), tries: 0, limited: 0, readyAt: 0, closes: [] }); }

  async http(path, form, login = false) {
    const headers = { Cookie: [...this.cookies].map((c) => c.join('=')).join('; '), 'X-CSRF-TOKEN': this.csrf ?? '' };
    if (login) headers['X-Forwarded-For'] = `10.9.${this.n >> 8}.${this.n & 255}`;
    const r = await fetch((login ? LOGIN : BASE) + path, { method: form ? 'POST' : 'GET', headers, body: form && new URLSearchParams(form), redirect: 'manual' });
    for (const c of r.headers.getSetCookie()) {
      const [k, ...v] = c.split(';')[0].split('=');
      this.cookies.set(k, v.join('='));
    }
    return { status: r.status, text: await r.text(), to: r.headers.get('location') };
  }

  async login() {
    const token = /X-CSRF-TOKEN[^:]*:\s*(?:&quot;|")([^"&]+)/;
    this.csrf = pick((await this.http('/login', undefined, true)).text, token);
    const r = await this.http('/login', { email: `load${this.n}@test.dev`, password: PASSWORD }, true);
    const page = await this.http(`/chat/${SLUG}`, undefined, true);
    this.csrf = pick(page.text, token);
    if (page.status !== 200) throw new Error(`load${this.n} 로그인 실패: ${r.status} ${r.to} / 채팅 ${page.status}`);
  }

  /** 한 번 접속을 시도한다. 준비되면 'ready', 아니면 이유. */
  async connect() {
    const t = await this.http(`/chat/${SLUG}/ticket`, {}).catch(() => ({ status: 0 }));
    if (t.status === 429) this.limited++;
    if (t.status !== 200) return `ticket ${t.status}`;
    return new Promise((done) => {
      const ws = this.ws = new WebSocket(BASE.replace('http', 'ws') + '/chat/ws');
      let opened = false;
      ws.onopen = () => { opened = true; ws.send(JSON.stringify({ type: 'auth', ticket: JSON.parse(t.text).ticket })); };
      ws.onmessage = (e) => {
        const f = JSON.parse(e.data);
        if (f.type === 'ready') { this.readyAt = Date.now(); this.ready = true; this.tries = 0; done('ready'); }
        else this.onframe?.(f);
      };
      ws.onclose = (e) => {
        const was = this.ready;
        this.ready = false;
        if (!opened) this.refused = (this.refused ?? 0) + 1;
        done(`ws ${e.code}`);
        if (was) { this.closes.push({ at: Date.now(), code: e.code }); this.onlost?.(); }
      };
    });
  }

  /** chat.js 의 retry() 와 같은 간격으로 붙을 때까지 되풀이한다. */
  async recover() {
    while (await this.connect() !== 'ready') {
      const base = Math.min(30, 2 ** this.tries++) * 1000;
      await sleep(base + Math.random() * base * 0.5);
    }
  }
}

const quantile = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * q))];
const clients = Array.from({ length: USERS }, (_, i) => new Client(i + 1));
for (let i = 0; i < USERS; i += 20) await Promise.all(clients.slice(i, i + 20).map((c) => c.login()));
for (let i = 0; i < USERS; i += 20) {
  const got = await Promise.all(clients.slice(i, i + 20).map((c) => c.connect()));
  const bad = got.find((g) => g !== 'ready');
  if (bad) throw new Error(`접속 실패: ${bad}`);
}
const report = { mode: MODE, users: USERS, connected: clients.filter((c) => c.ready).length };

if (MODE === 'load') {
  const delays = [];
  const errors = {};
  let sent = 0;
  for (const c of clients) c.onframe = (f) => {
    if (f.type === 'message') delays.push(performance.now() - Number(f.message.content.split(' ')[1]));
    if (f.type === 'error') errors[f.code] = (errors[f.code] ?? 0) + 1;
  };
  const start = performance.now();
  while (sent < RATE * SECONDS) {
    const c = clients[sent % USERS];
    c.ws.send(JSON.stringify({ type: 'send', client_msg_id: crypto.randomUUID(), content: `load ${performance.now()} ${sent}` }));
    sent++;
    await sleep(Math.max(0, start + (sent * 1000) / RATE - performance.now()));
  }
  await sleep(2000);
  delays.sort((a, b) => a - b);
  const ms = (q) => Number(quantile(delays, q)?.toFixed(1));
  Object.assign(report, { sent, delivered: delays.length, expected: sent * USERS, errors, p50: ms(0.5), p95: ms(0.95), p99: ms(0.99), max: ms(1) });
}
if (MODE === 'hold') {
  const start = Date.now();
  await sleep(SECONDS * 1000);
  report.closes = clients.flatMap((c) => c.closes.map((x) => ({ code: x.code, after_s: Math.round((x.at - start) / 1000) })));
}
if (MODE === 'reconnect') {
  let back = 0;
  const all = new Promise((done) => {
    for (const c of clients) c.onlost = () => c.recover().then(() => { if (++back === USERS) done(); });
  });
  console.error('접속 완료. 이제 서버를 재시작하세요.');
  await Promise.race([all, sleep(SECONDS * 1000)]);
  const lost = Math.min(...clients.flatMap((c) => c.closes.map((x) => x.at)));
  const took = clients.filter((c) => c.ready).map((c) => (c.readyAt - lost) / 1000).sort((a, b) => a - b);
  Object.assign(report, {
    reconnected: took.length, limited_users: clients.filter((c) => c.limited).length,
    limited_responses: clients.reduce((n, c) => n + c.limited, 0),
    refused_ws: clients.reduce((n, c) => n + (c.refused ?? 0), 0),
    half_s: quantile(took, 0.5), p95_s: quantile(took, 0.95), last_s: took.at(-1),
  });
}
report.still_connected = clients.filter((c) => c.ready).length;
console.log(JSON.stringify(report));
process.exit(0);
