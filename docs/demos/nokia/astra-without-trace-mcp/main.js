const $ = (s) => document.querySelector(s);
const icon = (path, size = 24) =>
  `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="${path}"/></svg>`;
const titles = ["Змейка", "SMS", "Рингтон"];
const icons = [
  "M8 6h8q4 0 5 6l1 5q0 5-5 1l-2-2H9l-2 2q-5 4-5-1l1-5q1-6 5-6M6 11h4m-2-2v4m7-1h.2m2-2h.2",
  "M3 20V6q0-3 3-3h12q3 0 3 3v9q0 3-3 3H7zM7 8h10M7 12h6",
  "M9 17V6l11-3v12M9 17a3.5 3 0 1 1-7 0 3.5 3 0 1 1 7 0M20 15a3.5 3 0 1 1-7 0 3.5 3 0 1 1 7 0",
];
const storage = {
  get(k) {
    try {
      return localStorage.getItem(k);
    } catch {}
  },
  set(k, v) {
    try {
      localStorage.setItem(k, v);
      return true;
    } catch {
      return false;
    }
  },
};
const colors = [
  ["Тёмно-синий", "#212c49", "#10162c", "#394663", "#68758c"],
  ["Серебристый", "#a2a7ae", "#484e5b", "#c2c6cf", "#ebecf0"],
  ["Бордовый", "#762341", "#310f1b", "#99425d", "#c57b8b"],
];
colors.forEach(([name, ...tones], i) => {
  const b = document.createElement("button");
  b.title = name;
  b.setAttribute("aria-label", name);
  b.style.background = tones[0];
  b.onclick = () => {
    ["base", "dark", "mid", "light"].forEach((k, j) =>
      $("#phone").style.setProperty("--" + k, tones[j]),
    );
    $("#shade").textContent = name;
    for (const el of $("#colors").children)
      el.classList.toggle("selected", b === el);
  };
  $("#colors").append(b);
  if (!i) b.click();
});
$("#speaker").innerHTML = "<i></i>".repeat(5);
const keys = "123456789*0#",
  latin = [
    ".,?!",
    "abc",
    "def",
    "ghi",
    "jkl",
    "mno",
    "pqrs",
    "tuv",
    "wxyz",
    "+",
    "␣",
    "↑",
  ],
  ru = [
    ".,?!",
    "абвг",
    "деёжз",
    "ийкл",
    "мноп",
    "рсту",
    "фхцч",
    "шщъы",
    "ьэюя",
    "+",
    "␣",
    "↑",
  ];
$("#pad").innerHTML = [...keys]
  .map(
    (k, i) =>
      `<button class="key" data-key="${k}"><b>${k}</b><span>${latin[i]}</span></button>`,
  )
  .join("");
const ctx = $("canvas").getContext("2d"),
  ink = "#1b291b";
function box(x, y, w, h) {
  ctx.fillStyle = ink;
  ctx.fillRect(x, y, w, h);
}
const alphabet = "АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ";
const rows = [
  "699f999",
  "f88e99e",
  "e99e99e",
  "f888888",
  "699999f",
  "f88e88f",
  "a0fe88f",
  "bba4abb",
  "e11611e",
  "999bdf9",
  "969bdf9",
  "99acaa9",
  "7999999",
  "9ff9999",
  "999f999",
  "6999996",
  "f999999",
  "e99e888",
  "6988896",
  "f444444",
  "999711e",
  "4eee444",
  "9966699",
  "99999f1",
  "9997111",
  "bbbbbbf",
  "bbbbbf1",
  "ccceeae",
  "999dbbd",
  "888e99e",
  "6917196",
  "bdbbbbb",
  "7997599",
];
const glyph = {};
[...alphabet].forEach((c, i) => (glyph[c] = rows[i]));
Object.assign(glyph, {
  А: "699f999",
  Ж: "15150e040e1515",
  Ф: "040e15150e0404",
  Ш: "1515151515151f",
  Щ: "15151515151f01",
  Ы: "1111111d15151d",
  Ю: "1215151d151512",
  М: "111b1515111111",
  Л: "7999999",
  Д: "060a0a0a0a1f11",
});
[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"].forEach(
  (c, i) =>
    (glyph[c] = [
      "699f999",
      "e99e99e",
      "6988896",
      "e99999e",
      "f88e88f",
      "f88e888",
      "698b996",
      "999f999",
      "e44444e",
      "7111196",
      "99acaa9",
      "888888f",
      glyph.М,
      "99db999",
      "6999996",
      "e99e888",
      "69999b7",
      "e99ea99",
      "698611e",
      "f444444",
      "9999996",
      "9999966",
      glyph.Ш,
      "9966699",
      "9964444",
      "f11248f",
      "6999996",
      "4c4444e",
      "691248f",
      "e11611e",
      "99af111",
      "f88e11e",
      "688e996",
      "f112444",
      "6996996",
      "6997116",
    ][i]),
);
Object.assign(glyph, {
  " ": "0000000",
  ".": "0000044",
  ",": "0000048",
  "!": "4444404",
  "?": "6912404",
  ":": "0040040",
  "-": "000e000",
  "+": "004e400",
  "*": "0a4ea00",
  "#": "05f5f50",
  "/": "1122448",
  "@": "69bb986",
});
function print(str, y, x, mixed = false) {
  const letters = [...String(str)].map(
    (c) => glyph[c.toUpperCase()] || glyph["?"],
  );
  if (x === undefined)
    x = Math.floor(
      (85 - letters.reduce((n, a) => n + (a.length === 14 ? 6 : 5), 0)) / 2,
    );
  for (const [idx, a] of letters.entries()) {
    const small = mixed && /[а-яёa-z]/.test(str[idx]);
    const w = a.length === 14 ? 5 : 4;
    for (let j = 0; j < 7; j++) {
      const bits = parseInt(
        a.slice((j * a.length) / 7, ((j + 1) * a.length) / 7),
        16,
      );
      for (let i = 0; i < w; i++)
        if (bits & (1 << (w - 1 - i)))
          box(x + i, y + (small ? 2 + Math.round((j * 2) / 3) : j), 1, 1);
    }
    x += w + 1;
  }
}
let tab = 0,
  mode = "menu",
  timer,
  muted = false,
  audio,
  voice;
let body,
  food,
  dir,
  turn,
  score = 0;
let msg = storage.get("draft") || "",
  layout = 0,
  last = "",
  stamp = 0,
  cycle = 0;
let beat = 0,
  bpm = 120,
  bars = [];
const melody = [
  76, 79, 83, 0, 81, 79, 74, 78, 81, 86, 0, 83, 79, 76, 0, 71, 74, 78, 79, 83,
  81, 78, 74, 0,
];
function apple(x, y) {
  [2, 4, 27, 31, 31, 14].forEach((r, j) => {
    for (let i = 0; i < 5; i++)
      if (r & (16 >> i))
        box(x + i, y + j, 1, 1);
  });
}
function draw() {
  ctx.clearRect(0, 0, 84, 48);
  if (mode === "game" || mode === "pause") {
    print(score, 0, 0);
    print("РЕК " + Math.max(score, Number(storage.get("best")) || 0), 0, 43);
    box(0, 8, 84, 1);
    body.forEach(([x, y]) => box(x * 4, 10 + y * 4, 3, 3));
    box(food[0] * 4 + 1, 10 + food[1] * 4, 2, 4);
    box(food[0] * 4, 11 + food[1] * 4, 4, 2);
    if (mode === "pause") {
      ctx.clearRect(25, 21, 34, 13);
      print("Пауза", 24);
    }
    return;
  }
  let action = ["Играть", "Создать", "Слушать"][tab];
  if (mode === "sms") {
    print(["АБВ", "абв", "ABC", "abc"][layout], 0, 0);
    print(String(160 - msg.length), 0, 65);
    box(0, 8, 84, 1);
    const lines = msg.match(/.{1,13}/gu) || [];
    if (msg.length % 13 === 0) lines.push("");
    lines.slice(-3).forEach((line, i) => print(line, 11 + i * 9, 0, true));
    box((msg.length % 13) * 6, 18 + Math.min(2, lines.length - 1) * 9, 4, 1);
    action = "Сохранить";
  } else if (mode === "end") {
    print(score === 184 ? "Победа" : "Конец игры", 5);
    print("Счёт " + score, 21);
    action = "Ещё раз";
  } else if (mode === "saved" || mode === "error") {
    print(mode === "saved" ? "Сохранено" : "Ошибка записи", 15);
    action = "Назад";
  } else {
    print(mode === "music" ? bpm + " BPM" : titles[tab], 1);
    if (!tab) {
      for (const [x, y, w, h] of [
        [12, 14, 19, 5],
        [12, 14, 5, 11],
        [12, 23, 29, 5],
        [36, 23, 5, 11],
        [36, 30, 20, 5],
        [51, 18, 5, 13],
        [51, 17, 9, 7],
      ])
        box(x, y, w, h);
      ctx.clearRect(56, 18, 2, 2);
      box(60, 21, 3, 1);
      apple(68, 16);
    } else if (tab === 1) {
      box(26, 14, 32, 20);
      ctx.clearRect(28, 16, 28, 16);
      for (let i = 0; i < 15; i++) {
        box(27 + i, 15 + Math.floor(i * 0.7), 2, 2);
        box(55 - i, 15 + Math.floor(i * 0.7), 2, 2);
      }
    } else {
      for (let i = 0; i < 16; i++) {
        const h =
          mode === "music"
            ? bars[i]
            : [3, 8, 13, 7, 17, 22, 15, 8, 5, 13, 17, 10, 20, 13, 7, 4][i];
        for (let j = 0; j < h; j += 3) box(11 + i * 4, 33 - j, 3, 2);
      }
      if (mode === "music") action = "Стоп";
    }
  }
  box(0, 38, 84, 1);
  print(action, 41);
}
function tone(note, length) {
  if (muted || !note || !window.AudioContext) return;
  audio ??= new AudioContext();
  audio.resume();
  const osc = audio.createOscillator(),
    g = audio.createGain(),
    t = audio.currentTime;
  osc.type = "square";
  osc.frequency.value = 440 * 2 ** ((note - 69) / 12);
  g.gain.setValueAtTime(0.042, t);
  g.gain.exponentialRampToValueAtTime(0.001, t + length);
  osc.connect(g).connect(audio.destination);
  osc.start();
  osc.stop(t + length);
  voice = osc;
}
function music() {
  const n = melody[beat++ % melody.length];
  bars = Array.from({ length: 16 }, (_, i) =>
    n
      ? Math.max(2, 22 - Math.abs(i - (n - 71)) * 3 + Math.sin(i + beat) * 5)
      : 2,
  );
  tone(n, 26 / bpm);
  draw();
  timer = setTimeout(music, 30000 / bpm);
}
function stop() {
  clearTimeout(timer);
  voice?.stop();
  last = "";
}
function select(i) {
  stop();
  tab = i;
  mode = "menu";
  Array.from($("nav").children).forEach((el, j) =>
    el.classList.toggle("selected", j === i),
  );
  labels();
  draw();
}
function spawn() {
  const empty = [];
  for (let i = 0; i < 189; i++)
    if (!body.some(([x, y]) => x + 21 * y === i))
      empty.push([i % 21, Math.floor(i / 21)]);
  food = empty[Math.floor(Math.random() * empty.length)];
}
function step() {
  dir = turn;
  const x = body[0][0] + dir[0],
    y = body[0][1] + dir[1],
    eat = x === food[0] && y === food[1];
  if (!eat) body.pop();
  if (
    x < 0 ||
    x >= 21 ||
    y < 0 ||
    y >= 9 ||
    body.some(([a, b]) => x === a && y === b)
  ) {
    mode = "end";
    tone(45, 0.3);
    draw();
    return;
  }
  body.unshift([x, y]);
  if (eat) {
    tone(84, 0.1);
    score++;
    storage.set("best", Math.max(score, +storage.get("best") || 0));
    if (score === 184) {
      mode = "end";
      draw();
      return;
    }
    spawn();
  }
  draw();
  timer = setTimeout(step, Math.max(95, 320 - score * 12));
}
function pause() {
  stop();
  mode = "pause";
  draw();
}
function labels() {
  Array.from($("#pad").children).forEach(
    (b, i) =>
      (b.lastChild.textContent = (mode === "sms" && layout < 2 ? ru : latin)[
        i
      ]),
  );
}
function type(k, physical) {
  if (k === "Backspace") {
    last = "";
    msg = msg.slice(0, -1);
    return;
  }
  if (physical) {
    last = "";
    if (msg.length < 160 && glyph[k.toUpperCase()]) msg += k;
    return;
  }
  if (k === "#") {
    last = "";
    layout = (layout + 1) % 4;
    labels();
    return;
  }
  if (!keys.includes(k)) return;
  const set =
    k === "0"
      ? " "
      : k === "*"
        ? "+-*/#@"
        : (layout < 2 ? ru : latin)[keys.indexOf(k)] + k;
  const repeat = k !== "0" && k === last && Date.now() - stamp < 850;
  if (!repeat && msg.length >= 160) return;
  cycle = repeat ? (cycle + 1) % set.length : 0;
  if (repeat) msg = msg.slice(0, -1);
  msg += layout % 2 ? set[cycle] : set[cycle].toUpperCase();
  last = k;
  stamp = Date.now();
}
const dirs = {
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
};
function press(k, physical = false) {
  if (k === "Escape" || (k === "Backspace" && (mode !== "sms" || !msg))) {
    select(tab);
    return;
  }
  if (mode === "sms" && k !== "Enter") {
    type(k, physical);
    draw();
    return;
  }
  if (mode === "game" || mode === "pause") {
    const next =
      dirs[k] ||
      {
        2: dirs.ArrowUp,
        4: dirs.ArrowLeft,
        6: dirs.ArrowRight,
        8: dirs.ArrowDown,
      }[k];
    if (next && next[0] * dir[0] + next[1] * dir[1] === 0) turn = next;
    if (k === "Enter") {
      if (mode === "game") pause();
      else {
        mode = "game";
        step();
      }
    }
    return;
  }
  if (dirs[k]) {
    const d = ["ArrowUp", "ArrowLeft"].includes(k) ? -1 : 1;
    if (mode === "music") {
      bpm = Math.min(220, Math.max(60, bpm - 10 * d));
      draw();
    } else select((tab + 3 + d) % 3);
  } else if (k === "Enter") {
    if (["music", "saved", "error"].includes(mode)) select(tab);
    else if (mode === "sms") {
      mode = storage.set("draft", msg) ? "saved" : "error";
      labels();
    } else if (tab === 0) {
      mode = "game";
      body = [
        [8, 4],
        [7, 4],
        [6, 4],
        [5, 4],
        [4, 4],
      ];
      food = [14, 4];
      dir = turn = [1, 0];
      score = 0;
      timer = setTimeout(step, 420);
    } else if (tab === 1) {
      mode = "sms";
      last = "";
      labels();
    } else {
      mode = "music";
      beat = 0;
      music();
    }
    draw();
  }
}
titles.forEach((t, i) => {
  const b = document.createElement("button");
  b.innerHTML = icon(icons[i]) + t;
  b.onclick = () => {
    b.blur();
    select(i);
    press("Enter");
  };
  $("nav").append(b);
});
document
  .querySelectorAll("[data-key]")
  .forEach((b) => (b.onclick = () => press(b.dataset.key)));
function speaker() {
  $("#sound").innerHTML =
    icon(
      "M11 4L6 9H2v6h4l5 5z" +
        (muted ? "M16 9l6 6m0-6-6 6" : "M15 8q4 4 0 8M18 5q7 7 0 14"),
      18,
    ) + (muted ? "Без звука" : "Звук вкл.");
}
$("#sound").onclick = () => {
  muted = !muted;
  voice?.stop();
  speaker();
  tone(80, 0.1);
};
$("#help").insertAdjacentHTML(
  "afterbegin",
  icon(
    "M2 5h20v14H2zM6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M9 15h6",
    20,
  ),
);
$("#help").onclick = () => {
  if (mode === "game") pause();
  $("dialog").showModal();
};
$("#close").onclick = () => $("dialog").close();
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    if (mode === "game") pause();
    if (mode === "music") select(tab);
  }
});
document.addEventListener("click", (e) => e.target.closest?.("button")?.blur());
document.addEventListener("keydown", (e) => {
  if (e.metaKey || e.altKey || e.ctrlKey || $("dialog").open) return;
  if (
    e.key === "Enter" &&
    e.target.matches("button:focus-visible") &&
    mode === "menu"
  )
    return;
  if (
    e.key.length === 1 ||
    dirs[e.key] ||
    ["Backspace", "Escape", "Enter"].includes(e.key)
  ) {
    e.preventDefault();
    if (!e.repeat || mode === "sms") press(e.key, true);
  }
});
speaker();
select(0);
