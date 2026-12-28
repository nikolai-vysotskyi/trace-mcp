/**
 * Model-free load check for greenfield pages: runs the page's own local scripts
 * and fails on an uncaught error at load (`x.y is not a function`, TDZ, a null
 * element, a bad import), which syntax and static checks cannot see.
 *
 * No browser and no dependency: a small DOM (`PAGE_ENV`) is evaluated inside a
 * `node:vm` context of a separate Node process. That process gets the page
 * sources over stdin, an empty environment, `--permission` without any grant
 * (no files, child processes, workers or addons), no string code generation in
 * the host realm, and a hard timeout. No host object is handed to the page.
 *
 * It must never fail a good page. The DOM records the first browser feature it
 * does not implement (a "gap"); an error after a gap, a timeout or a crash of
 * the sandbox itself is reported as "not judged" and passes. Sizes and pixels
 * are made up, so after reading one only errors they cannot cause count.
 */
import { deflateRawSync } from 'node:zlib';

export const WEB_LOAD_CHECK_NAME = 'web-load';

/** Prefix of the stdout line `toCompactCheck` turns into a note. */
export const NOT_JUDGED_PREFIX = 'not judged: ';

export const MAX_PAGES = 5;
const MAX_PAGE_MS = 5_000;

/** Runs inside the vm context. Its value is the only handle the host keeps. */
const PAGE_ENV = String.raw`(function () {
'use strict';
const G = globalThis;
const S = Symbol('state');
let gap = '';
const errors = [];
function miss(name) { if (!gap) gap = name; }
// Page code that was not run: worth a note even when nothing failed.
let unrun = '';
function skip(name) { miss(name); if (!unrun) unrun = name; }
// Implemented, but with made-up sizes or pixels.
let guess = '';
function guessed(name) { if (!guess) guess = name; }
// Reading a name we do not implement is a gap; "_x"/"$x" are page expandos, and
// getContext is implemented wherever a browser has it.
function guard(obj, label) {
  const seen = (t, k) => { if (typeof k === 'string' && !(k in t) && !/^(?:[_$\d]|then$|toJSON$|getContext$)/.test(k)) miss(label + '.' + k); };
  return new Proxy(obj, {
    get(t, k, r) { seen(t, k); return Reflect.get(t, k, r); },
    has(t, k) { seen(t, k); return Reflect.has(t, k); },
    // Writes a browser would turn into something else; other names are expandos.
    set(t, k, v, r) { if (typeof k === 'string' && !(k in t) && /^(?:valueAs|default|outerText$|aria[A-Z]|selection|scroll|srcdoc$)/.test(k)) miss(label + '.' + k + ' setter'); return Reflect.set(t, k, v, r); },
  });
}
function report(e) {
  let name = '';
  let message = '';
  let stack = '';
  try {
    if (e !== null && typeof e === 'object') { name = String(e.name || 'Error'); message = String(e.message); stack = String(e.stack); }
    else message = String(e);
  } catch (x) { miss('an unreadable error'); }
  const ref = /^(\S+) is not defined$/.exec(message);
  errors.push({ name: name, message: message, stack: stack, gap: gap, guess: guess, missing: ref ? ref[1] : '' });
}

// ---- events ----
class Event {
  constructor(type, init) {
    if (arguments.length === 0) throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
    this.type = String(type); this.bubbles = false; this.cancelable = false; this.defaultPrevented = false;
    this.target = null; this.currentTarget = null; this.timeStamp = now; this.isTrusted = false;
    if (init) for (const k in init) this[k] = init[k];
  }
  preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
  stopPropagation() { this[S] = 1; }
  stopImmediatePropagation() { this[S] = 2; }
  composedPath() { return path(this.target); }
}
class UIEvent extends Event {}
class CustomEvent extends Event { constructor(t, i) { super(t, i); if (!('detail' in this)) this.detail = null; } }
class KeyboardEvent extends UIEvent {}
class MouseEvent extends UIEvent {}
class PointerEvent extends MouseEvent {}
function path(t) {
  const out = [];
  for (let n = t; n; n = n.parentNode) out.push(n);
  if (out[out.length - 1] === document) out.push(G);
  return out;
}
const listeners = new WeakMap();
function add(type, fn, opt) {
  const on = this === undefined ? G : this;
  if (!fn) return;
  let l = listeners.get(on);
  if (!l) listeners.set(on, l = []);
  const capture = opt === true || !!(opt && opt.capture);
  if (!l.some((x) => x.type === type && x.fn === fn && x.capture === capture)) l.push({ type: String(type), fn: fn, capture: capture, once: !!(opt && opt.once) });
  if (opt && opt.signal) miss('AbortSignal listeners');
}
function remove(type, fn, opt) {
  const l = listeners.get(this === undefined ? G : this) || [];
  const capture = opt === true || !!(opt && opt.capture);
  const i = l.findIndex((x) => x.type === type && x.fn === fn && x.capture === capture);
  if (i >= 0) l.splice(i, 1);
}
function call(fn, self, arg) { try { return typeof fn === 'function' ? fn.call(self, arg) : fn.handleEvent(arg); } catch (e) { report(e); } }
function fire(on, ev, capture) {
  ev.currentTarget = on;
  for (const x of (listeners.get(on) || []).slice()) {
    if (x.type !== ev.type || x.capture !== capture || ev[S] === 2) continue;
    if (x.once) remove.call(on, x.type, x.fn, x.capture);
    call(x.fn, on, ev);
  }
  if (capture) return;
  const name = 'on' + ev.type;
  // <body onload> and document.body.onload belong to the window.
  const forwarded = BODY_TO_WINDOW.test(name);
  if (forwarded && on === document.body) return;
  let h = Object.prototype.hasOwnProperty.call(on, name) ? on[name] : null;
  const holder = on === G ? (forwarded ? document.body : null) : on instanceof Element ? on : null;
  if (h === null && holder && holder.getAttribute(name)) h = inline(holder.getAttribute(name), name, holder);
  if (typeof h === 'function' && call(h, on, ev) === false) ev.preventDefault();
}
const BODY_TO_WINDOW = /^on(?:blur|error|focus|load|resize|scroll|beforeunload|hashchange|message|offline|online|pagehide|pageshow|popstate|storage|unhandledrejection|unload)$/;
// Plain calls only, and no name that the element or document would supply.
const ELEMENT_CALLS = /^(?:animate|checkValidity|close|hidePopover|load|pause|play|reportValidity|requestSubmit|reset|select|setCustomValidity|setRangeText|setSelectionRange|show|showModal|showPicker|showPopover|stepDown|stepUp|submit|togglePopover)$/;
function inline(code, name, el) {
  const calls = /^(?:\s*(?:return\s+)?[\w$]+[\w$.]*\((?:[^()'"]|'[^']*'|"[^"]*")*\)\s*(?:;|$))+\s*$/;
  const scoped = (w, callee) => {
    if (w in Document.prototype || w in Object.getPrototypeOf(el) || Object.getOwnPropertyNames(el).includes(w)) return true;
    let known = true;
    try { known = new Function('return typeof ' + w)() !== 'undefined'; } catch (e) {}
    return !known && (!callee || ELEMENT_CALLS.test(w));
  };
  const bare = code.replace(/'[^']*'|"[^"]*"/g, '0').matchAll(/(?<![\w$.])([A-Za-z_$][\w$]*)(\s*\()?/g);
  if (!calls.test(code) || Array.from(bare).some((m) => !/^(?:return|this|event|true|false|null|undefined|typeof|new|void)$/.test(m[1]) && scoped(m[1], !!m[2]))) { skip('inline ' + name + ' attribute'); return null; }
  try { return new Function('event', code); } catch (e) { report(e); return null; }
}
function dispatch(ev) {
  const self = this === undefined ? G : this;
  ev.target = self;
  const p = self === G ? [G] : path(self);
  for (let i = p.length - 1; i >= 0 && !ev[S]; i--) fire(p[i], ev, true);
  for (let i = 0; i < p.length && !ev[S] && (i === 0 || ev.bubbles); i++) fire(p[i], ev, false);
  return !ev.defaultPrevented;
}
class EventTarget {}
Object.assign(EventTarget.prototype, { addEventListener: add, removeEventListener: remove, dispatchEvent: dispatch });

// ---- collections ----
class NodeList {
  item(i) { return this[i] || null; }
  forEach(fn, self) { for (let i = 0; i < this.length; i++) fn.call(self, this[i], i, this); }
  entries() { return Array.from(this).entries(); }
  keys() { return Array.from(this).keys(); }
  values() { return Array.from(this).values(); }
  *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this[i]; }
}
class HTMLCollection {
  item(i) { return this[i] || null; }
  namedItem(n) { return Array.from(this).find((e) => e.id === n || e.getAttribute('name') === n) || null; }
  *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this[i]; }
}
function list(items) { const l = Object.create(NodeList.prototype); items.forEach((x, i) => { l[i] = x; }); Object.defineProperty(l, 'length', { value: items.length }); return l; }
function live(get, Type, extra, set) {
  return new Proxy(Object.create(Type.prototype, extra || {}), {
    set: set || Reflect.set,
    get(t, k, r) {
      if (k === 'length') return get().length;
      if (typeof k !== 'string' || k in t) return Reflect.get(t, k, r);
      return /^\d+$/.test(k) ? get()[k] : get().find((e) => e.id === k || (e.getAttribute && e.getAttribute('name') === k)) || undefined;
    },
    has(t, k) { return k === 'length' || (/^\d+$/.test(String(k)) ? Number(k) < get().length : k in t); },
    ownKeys() { return get().map((x, i) => String(i)); },
    getOwnPropertyDescriptor(t, k) { const v = get()[k]; return v ? { value: v, enumerable: true, configurable: true } : undefined; },
  });
}

// ---- nodes ----
function toNode(x) { return x instanceof Node ? x : new Text(String(x)); }
class Node extends EventTarget {
  constructor(type, name) {
    super();
    this[S] = { kids: [], parent: null };
    this.nodeType = type; this.nodeName = name;
    return guard(this, name.toLowerCase());
  }
  get ownerDocument() { return document; }
  get parentNode() { return this[S].parent; }
  get parentElement() { const p = this[S].parent; return p instanceof Element ? p : null; }
  get childNodes() { return live(() => this[S].kids, NodeList); }
  get children() { return live(() => elements(this), HTMLCollection); }
  get childElementCount() { return elements(this).length; }
  get firstChild() { return this[S].kids[0] || null; }
  get lastChild() { return this[S].kids[this[S].kids.length - 1] || null; }
  get firstElementChild() { return elements(this)[0] || null; }
  get lastElementChild() { return elements(this).pop() || null; }
  get nextSibling() { return sibling(this, 1, false); }
  get previousSibling() { return sibling(this, -1, false); }
  get nextElementSibling() { return sibling(this, 1, true); }
  get previousElementSibling() { return sibling(this, -1, true); }
  get isConnected() { let n = this; while (n.parentNode) n = n.parentNode; return n === document; }
  hasChildNodes() { return this[S].kids.length > 0; }
  contains(n) { for (; n; n = n.parentNode) if (n === this) return true; return false; }
  getRootNode() { let n = this; while (n.parentNode) n = n.parentNode; return n; }
  insertBefore(n, ref) {
    if (!(n instanceof Node)) throw new TypeError("Failed to execute 'insertBefore' on 'Node': parameter 1 is not of type 'Node'.");
    if (n.contains(this)) throw new Error("Failed to execute 'insertBefore' on 'Node': The new child element contains the parent.");
    const nodes = n.nodeType === 11 ? n[S].kids.slice() : [n];
    if (n === ref) ref = n.nextSibling;
    for (const x of nodes) {
      if (x.parentNode) x.remove();
      const kids = this[S].kids;
      const at = ref ? kids.indexOf(ref) : kids.length;
      if (at < 0) throw new Error("Failed to execute 'insertBefore' on 'Node': The node before which the new node is to be inserted is not a child of this node.");
      kids.splice(at, 0, x);
      x[S].parent = this;
      if (parsing && x instanceof HTMLOptionElement) inserted(x);
      if (!parsing && x.nodeType === 1) {
        if (/^(?:SCRIPT|IFRAME)$/.test(x.tagName)) skip('scripted <' + x.localName + '>');
        for (const o of [x].concat(walk(x))) if (o instanceof HTMLOptionElement) inserted(o);
        if (x.isConnected) for (const e of [x].concat(walk(x))) nameGlobal(e);
      }
    }
    return n;
  }
  appendChild(n) {
    if (!(n instanceof Node)) throw new TypeError("Failed to execute 'appendChild' on 'Node': parameter 1 is not of type 'Node'.");
    return this.insertBefore(n, null);
  }
  removeChild(n) {
    if (!(n instanceof Node)) throw new TypeError("Failed to execute 'removeChild' on 'Node': parameter 1 is not of type 'Node'.");
    if (n.parentNode !== this) throw new Error("Failed to execute 'removeChild' on 'Node': The node to be removed is not a child of this node.");
    this[S].kids.splice(this[S].kids.indexOf(n), 1); n[S].parent = null; return n;
  }
  replaceChild(n, old) { this.insertBefore(n, old); return this.removeChild(old); }
  remove() { if (this.parentNode) this.parentNode.removeChild(this); }
  append() { for (const x of arguments) this.appendChild(toNode(x)); }
  prepend() { const f = this.firstChild; for (const x of arguments) this.insertBefore(toNode(x), f); }
  before() { for (const x of arguments) if (this.parentNode) this.parentNode.insertBefore(toNode(x), this); }
  after() { const f = this.nextSibling; for (const x of arguments) if (this.parentNode) this.parentNode.insertBefore(toNode(x), f); }
  replaceWith() { this.before.apply(this, arguments); this.remove(); }
  replaceChildren() { while (this.firstChild) this.firstChild.remove(); this.append.apply(this, arguments); }
  get textContent() { return this[S].kids.map((k) => k.nodeType === 8 ? '' : k.textContent).join(''); }
  set textContent(v) { this.replaceChildren(); if (v !== null && String(v) !== '') this.appendChild(new Text(String(v))); }
  querySelector(sel) { const m = selector(sel); return walk(this).find(m) || null; }
  querySelectorAll(sel) { return list(walk(this).filter(selector(sel))); }
  getElementsByTagName(n) { return live(() => walk(this).filter((e) => n === '*' || e.localName === String(n).toLowerCase()), HTMLCollection); }
  getElementsByClassName(n) { return live(() => walk(this).filter((e) => String(n).split(/\s+/).every((c) => e.classList.contains(c))), HTMLCollection); }
  cloneNode(deep) {
    let c;
    if (this.nodeType === 3) return new Text(this.data);
    if (this.nodeType === 8) return new Comment(this.data);
    if (this.nodeType === 11) c = new DocumentFragment();
    else { c = make(this.localName, this.namespaceURI); this[S].attrs.forEach((v, k) => c.setAttribute(k, v)); if (this[S].value !== undefined) c.value = this[S].value; }
    if (deep) for (const k of this[S].kids) c.appendChild(k.cloneNode(true));
    return c;
  }
}
function elements(n) { return n[S].kids.filter((k) => k.nodeType === 1); }
function walk(n) { const out = []; (function go(x) { for (const k of x[S].kids) if (k.nodeType === 1) { out.push(k); go(k); } })(n); return out; }
function sibling(n, step, el) {
  const kids = n.parentNode ? n.parentNode[S].kids : [];
  let i = kids.indexOf(n) + step;
  while (kids[i] && el && kids[i].nodeType !== 1) i += step;
  return kids[i] || null;
}
class CharacterData extends Node {
  constructor(type, name, data) { const p = super(type, name); this.data = data; return p; }
  get textContent() { return this.data; }
  set textContent(v) { this.data = String(v); }
  get nodeValue() { return this.data; }
  set nodeValue(v) { this.data = String(v); }
  get length() { return this.data.length; }
}
class Text extends CharacterData { constructor(d) { super(3, '#text', d === undefined ? '' : String(d)); } }
class Comment extends CharacterData { constructor(d) { super(8, '#comment', d === undefined ? '' : String(d)); } }
class DocumentFragment extends Node {
  constructor() { super(11, '#document-fragment'); }
  getElementById(id) { return walk(this).find((e) => e.id === String(id)) || null; }
}

class DOMTokenList {
  constructor(el) { this[S] = el; }
  get value() { return this[S].className; }
  set value(v) { this[S].className = v; }
  get length() { return tokens(this[S]).length; }
  item(i) { return tokens(this[S])[i] || null; }
  contains(c) { return tokens(this[S]).includes(String(c)); }
  add() { const t = tokens(this[S]); for (const c of arguments) { token(c); if (!t.includes(String(c))) t.push(String(c)); } this[S].setAttribute('class', t.join(' ')); }
  remove() { const a = Array.from(arguments, String); this[S].setAttribute('class', tokens(this[S]).filter((c) => !a.includes(c)).join(' ')); }
  toggle(c, force) { const on = force === undefined ? !this.contains(c) : !!force; if (on) this.add(c); else this.remove(c); return on; }
  replace(a, b) { if (!this.contains(a)) return false; this.remove(a); this.add(b); return true; }
  forEach(fn, self) { tokens(this[S]).forEach(fn, self); }
  toString() { return this.value; }
  entries() { return tokens(this[S]).entries(); }
  keys() { return tokens(this[S]).keys(); }
  values() { return tokens(this[S]).values(); }
  [Symbol.iterator]() { return tokens(this[S])[Symbol.iterator](); }
}
function tokens(el) { return (el.getAttribute('class') || '').split(/\s+/).filter(Boolean); }
function token(c) { if (/^$|\s/.test(String(c))) throw new Error("Failed to execute 'add' on 'DOMTokenList': The token provided ('" + c + "') is not a valid token."); }
const kebab = (k) => k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
function styleOf(el) {
  const props = new Map();
  const load = (text) => { props.clear(); for (const d of String(text).split(';')) { const i = d.indexOf(':'); if (i > 0) props.set(d.slice(0, i).trim(), d.slice(i + 1).trim()); } };
  load(el.getAttribute('style') || '');
  const text = () => Array.from(props, (p) => p[0] + ': ' + p[1] + ';').join(' ');
  const save = () => el[S].attrs.set('style', text());
  const api = {
    setProperty(k, v) { if (v === null || v === '') props.delete(k); else props.set(String(k), String(v)); save(); },
    removeProperty(k) { const v = props.get(k) || ''; props.delete(k); save(); return v; },
    getPropertyValue(k) { return props.get(k) || ''; },
    getPropertyPriority() { return ''; },
    item(i) { return Array.from(props.keys())[i] || ''; },
  };
  return new Proxy(api, {
    get(t, k) { return typeof k === 'symbol' || k in t ? t[k] : k === 'cssText' ? text() : k === 'length' ? props.size : props.get(kebab(k)) || ''; },
    set(t, k, v) { if (k === 'cssText') { load(v); save(); } else api.setProperty(kebab(String(k)), v); return true; },
  });
}

const BOX = { x: 0, y: 0, left: 0, top: 0, right: 320, bottom: 240, width: 320, height: 240 };
const REFLECT = 'title lang dir name type src href alt placeholder rel target role max min step pattern accept autocomplete htmlFor'.split(' ');
const REFLECT_BOOL = 'hidden disabled readOnly required autofocus multiple loop controls autoplay defer noModule inert defaultChecked'.split(' ');
class Element extends Node {
  constructor(name, ns) {
    const p = super(1, ns ? name : name.toUpperCase());
    this[S].attrs = new Map();
    this.localName = name; this.tagName = this.nodeName; this.namespaceURI = ns || 'http://www.w3.org/1999/xhtml';
    return p;
  }
  getAttribute(k) { const v = this[S].attrs.get(String(k).toLowerCase()); return v === undefined ? null : v; }
  setAttribute(k, v) {
    k = String(k).toLowerCase(); this[S].attrs.set(k, String(v));
    if (k === 'style') this[S].style = null;
    if (/^on/.test(k) && !parsing) miss('scripted ' + k + ' attribute');
  }
  getAttributeNS(ns, k) { return this.getAttribute(k); }
  setAttributeNS(ns, k, v) { this.setAttribute(k, v); }
  hasAttribute(k) { return this[S].attrs.has(String(k).toLowerCase()); }
  removeAttribute(k) { this[S].attrs.delete(String(k).toLowerCase()); if (k === 'style') this[S].style = null; }
  toggleAttribute(k, f) { const on = f === undefined ? !this.hasAttribute(k) : !!f; if (on) { if (!this.hasAttribute(k)) this.setAttribute(k, ''); } else this.removeAttribute(k); return on; }
  getAttributeNames() { return Array.from(this[S].attrs.keys()); }
  get id() { return this.getAttribute('id') || ''; }
  set id(v) { this.setAttribute('id', v); }
  get className() { if (this instanceof SVGElement) miss('SVG className'); return this.getAttribute('class') || ''; }
  set className(v) { this.setAttribute('class', v); }
  get classList() { return this[S].classes || (this[S].classes = new DOMTokenList(this)); }
  set classList(v) { this.setAttribute('class', v); }
  matches(sel) { return selector(sel)(this); }
  closest(sel) { const m = selector(sel); for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (m(n)) return n; return null; }
  get innerHTML() { return this[S].kids.map(html).join(''); }
  set innerHTML(v) { this.replaceChildren(); parse(v === null ? '' : String(v), this); }
  get outerHTML() { return html(this); }
  set outerHTML(v) { if (!this.parentNode) return; const f = new DocumentFragment(); parse(v === null ? '' : String(v), f); this.replaceWith(f); }
  insertAdjacentElement(where, el) {
    const at = { beforebegin: 'before', afterbegin: 'prepend', beforeend: 'append', afterend: 'after' }[String(where).toLowerCase()];
    if (!at) throw new Error("Failed to execute 'insertAdjacentElement' on 'Element': The value provided ('" + where + "') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'.");
    this[at](el); return el;
  }
  insertAdjacentHTML(where, v) { const f = new DocumentFragment(); parse(String(v), f); this.insertAdjacentElement(where, f); }
  insertAdjacentText(where, v) { this.insertAdjacentElement(where, new Text(v)); }
  getBoundingClientRect() { guessed('getBoundingClientRect'); return Object.assign({}, BOX); }
  scrollIntoView() {} scrollTo() {} scrollBy() {} setPointerCapture() {} releasePointerCapture() {}
  hasPointerCapture() { return false; }
}
const SIZES = { clientWidth: 320, clientHeight: 240, offsetWidth: 320, offsetHeight: 240, scrollWidth: 320, scrollHeight: 240, clientLeft: 0, clientTop: 0, offsetLeft: 0, offsetTop: 0 };
for (const k in SIZES) Object.defineProperty(Element.prototype, k, { configurable: true, get() { guessed(k); return SIZES[k]; } });
for (const k of ['scrollTop', 'scrollLeft']) Object.defineProperty(Element.prototype, k, { configurable: true, get() { guessed(k); return 0; }, set() {} });
class HTMLElement extends Element {
  get style() { return this[S].style || (this[S].style = styleOf(this)); }
  set style(v) { this.setAttribute('style', v); }
  get dataset() {
    const el = this;
    const at = (k) => 'data-' + kebab(String(k));
    return new Proxy({}, {
      get(t, k) { const v = typeof k === 'string' ? el.getAttribute(at(k)) : null; return v === null ? t[k] : v; },
      set(t, k, v) { el.setAttribute(at(k), v); return true; },
      has(t, k) { return typeof k === 'string' && el.hasAttribute(at(k)); },
      deleteProperty(t, k) { el.removeAttribute(at(k)); return true; },
      ownKeys() { return el.getAttributeNames().filter((n) => /^data-/.test(n)).map((n) => n.slice(5).replace(/-([a-z])/g, (m, c) => c.toUpperCase())); },
      getOwnPropertyDescriptor(t, k) { return el.hasAttribute(at(k)) ? { value: el.getAttribute(at(k)), enumerable: true, configurable: true } : undefined; },
    });
  }
  get innerText() { return this.textContent; }
  set innerText(v) { this.textContent = v; }
  get tabIndex() { const t = this.getAttribute('tabindex'); return t !== null ? Number(t) : /^(?:a|button|input|select|textarea)$/.test(this.localName) ? 0 : -1; }
  set tabIndex(v) { this.setAttribute('tabindex', v); }
  click() { if (!this.disabled) this.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true })); }
  focus() {
    if (focused === this || this.disabled || !this.isConnected || (this.tabIndex < 0 && !this.hasAttribute('tabindex'))) return;
    if (focused) focused.blur();
    focused = this; this.dispatchEvent(new Event('focus')); this.dispatchEvent(new Event('focusin', { bubbles: true }));
  }
  blur() { if (focused !== this) return; focused = null; this.dispatchEvent(new Event('blur')); this.dispatchEvent(new Event('focusout', { bubbles: true })); }
}
for (const k of REFLECT) {
  const a = k === 'htmlFor' ? 'for' : k;
  Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get() { const v = this.getAttribute(a); return v !== null ? v : k === 'type' ? ({ input: 'text', button: 'submit' }[this.localName] || '') : ''; }, set(v) { this.setAttribute(a, v); } });
}
for (const k of REFLECT_BOOL) Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get() { return this.hasAttribute(k); }, set(v) { this.toggleAttribute(k, !!v); } });
class SVGElement extends Element {}
for (const k of ['style', 'dataset', 'tabIndex', 'focus', 'blur']) Object.defineProperty(SVGElement.prototype, k, Object.getOwnPropertyDescriptor(HTMLElement.prototype, k));
class HTMLInputElement extends HTMLElement {
  get value() { const v = this[S].value; return v !== undefined ? v : this.getAttribute('value') || (/^(?:checkbox|radio)$/.test(this.type) ? 'on' : ''); }
  set value(v) { this[S].value = v === null ? '' : String(v); }
  get checked() { return this[S].checked === undefined ? this.hasAttribute('checked') : this[S].checked; }
  set checked(v) { this[S].checked = !!v; }
  get maxLength() { return Number(this.getAttribute('maxlength') || -1); }
  set maxLength(v) { this.setAttribute('maxlength', v); }
  select() {}
}
class HTMLTextAreaElement extends HTMLInputElement {
  get value() { return this[S].value !== undefined ? this[S].value : this.textContent; }
  set value(v) { this[S].value = v === null ? '' : String(v); }
}
class HTMLSelectElement extends HTMLElement {
  get options() {
    const sel = this;
    const fn = (f) => ({ value: f, configurable: true });
    return live(() => opts(sel), HTMLCollection, {
      add: fn((o, before) => sel.add(o, before)), remove: fn((i) => sel.remove(i)), selectedIndex: { get: () => sel.selectedIndex, configurable: true },
    }, (t, k, v) => {
      if (k === 'length') sel.length = v;
      else if (k === 'selectedIndex') sel.selectedIndex = v;
      else miss('select.options.' + String(k) + ' setter');
      return true;
    });
  }
  get length() { return opts(this).length; }
  set length(n) { const o = opts(this); if (n > o.length) miss('growing a select'); o.slice(n).forEach((e) => e.remove()); }
  add(o, before) {
    if (!(o instanceof HTMLElement)) throw new TypeError("Failed to execute 'add' on 'HTMLSelectElement': The provided value is not of type '(HTMLOptGroupElement or HTMLOptionElement)'.");
    const ref = typeof before === 'number' ? opts(this)[before] : before;
    if (ref) ref.before(o); else this.appendChild(o);
  }
  remove(i) { if (arguments.length === 0) super.remove(); else if (opts(this)[i]) opts(this)[i].remove(); }
  // null: nothing selected; undefined: the default choice.
  get selectedIndex() {
    if (this.multiple || this.hasAttribute('size')) miss('list box selection');
    const o = opts(this);
    const own = this[S].value;
    if (own === null) return -1;
    if (o.includes(own)) return o.indexOf(own);
    const marked = o.map((e) => e.hasAttribute('selected')).lastIndexOf(true);
    return marked >= 0 ? marked : o.findIndex((e) => !e.disabled);
  }
  set selectedIndex(i) { this[S].value = opts(this)[i] || null; }
  get value() { const x = opts(this)[this.selectedIndex]; return x ? x.value : ''; }
  set value(v) { this[S].value = opts(this).find((e) => e.value === String(v)) || null; }
}
// A selected option takes over; any option revives a select with no choice.
function inserted(o) {
  const sel = o.closest('select');
  if (!sel) return;
  if (o[S].selected || o.hasAttribute('selected')) sel[S].value = o;
  else if (sel[S].value === null) sel[S].value = undefined;
}
function opts(sel) { return walk(sel).filter((e) => e.localName === 'option'); }
class HTMLOptionElement extends HTMLElement {
  get value() { const v = this.getAttribute('value'); return v === null ? this.textContent.trim() : v; }
  set value(v) { this.setAttribute('value', v); }
  get selected() { const sel = this.closest('select'); return sel ? opts(sel)[sel.selectedIndex] === this : !!this[S].selected || this.hasAttribute('selected'); }
  set selected(v) {
    this[S].selected = !!v;
    const sel = this.closest('select');
    if (sel && v) sel[S].value = this;
    else if (sel && this.selected) miss('option.selected = false');
  }
  get text() { return this.textContent.trim(); }
  set text(v) { this.textContent = v; }
}
class HTMLBodyElement extends HTMLElement {}
for (const k of 'blur error focus load resize scroll beforeunload hashchange message offline online pagehide pageshow popstate storage unhandledrejection unload'.split(' ')) {
  Object.defineProperty(HTMLBodyElement.prototype, 'on' + k, { configurable: true, get() { return G['on' + k]; }, set(v) { G['on' + k] = v; } });
}
class HTMLButtonElement extends HTMLElement {
  get value() { return this.getAttribute('value') || ''; }
  set value(v) { this.setAttribute('value', v); }
}
class HTMLCanvasElement extends HTMLElement {
  get width() { return size(this, 'width', 300); }
  set width(v) { this.setAttribute('width', Math.trunc(v) || 0); }
  get height() { return size(this, 'height', 150); }
  set height(v) { this.setAttribute('height', Math.trunc(v) || 0); }
  getContext(kind) {
    if (kind !== '2d') { miss('canvas context ' + kind); return null; }
    return this[S].ctx || (this[S].ctx = guard(new CanvasRenderingContext2D(this), 'context2d'));
  }
}
function size(el, k, d) { const n = parseInt(el.getAttribute(k), 10); return n >= 0 ? n : d; }
class ImageData {
  constructor(a, b, c) {
    if (typeof a === 'number') { this.width = a; this.height = b; this.data = new Uint8ClampedArray(a * b * 4); }
    else { this.data = a; this.width = b; this.height = c || a.length / 4 / b; }
  }
}
class CanvasRenderingContext2D {
  constructor(canvas) {
    Object.assign(this, { canvas: canvas, fillStyle: '#000000', strokeStyle: '#000000', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, lineDashOffset: 0,
      font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic', direction: 'ltr', letterSpacing: '0px', wordSpacing: '0px', fontKerning: 'auto', fontStretch: 'normal',
      fontVariantCaps: 'normal', textRendering: 'auto', globalAlpha: 1, globalCompositeOperation: 'source-over', imageSmoothingEnabled: true, imageSmoothingQuality: 'low',
      shadowBlur: 0, shadowColor: 'rgba(0, 0, 0, 0)', shadowOffsetX: 0, shadowOffsetY: 0, filter: 'none' });
  }
  createLinearGradient() { return { addColorStop() {} }; }
  createRadialGradient() { return { addColorStop() {} }; }
  createConicGradient() { return { addColorStop() {} }; }
  createPattern() { return { setTransform() {} }; }
  createImageData(a, b) { return a instanceof ImageData ? new ImageData(a.width, a.height) : new ImageData(Math.abs(Math.trunc(a)), Math.abs(Math.trunc(b))); }
  // Nothing is rasterised: pixels and text widths are not the real ones.
  getImageData(x, y, w, h) { guessed('context2d.getImageData'); return new ImageData(Math.abs(Math.trunc(w)), Math.abs(Math.trunc(h))); }
  measureText(t) { guessed('context2d.measureText'); return { width: String(t).length * 6 }; }
  getLineDash() { return []; }
}
for (const k of ('save restore scale rotate translate transform setTransform resetTransform clearRect fillRect strokeRect fillText strokeText beginPath closePath moveTo lineTo ' +
  'bezierCurveTo quadraticCurveTo arc arcTo ellipse rect roundRect fill stroke clip drawImage putImageData setLineDash reset').split(' ')) CanvasRenderingContext2D.prototype[k] = function () {};

const TAGS = { input: HTMLInputElement, textarea: HTMLTextAreaElement, select: HTMLSelectElement, option: HTMLOptionElement, button: HTMLButtonElement, body: HTMLBodyElement, canvas: HTMLCanvasElement };
const SVG_NS = 'http://www.w3.org/2000/svg';
function make(name, ns) {
  if (ns && ns !== 'http://www.w3.org/1999/xhtml') return ns === SVG_NS ? new SVGElement(String(name), ns) : new Element(String(name), ns);
  name = String(name).toLowerCase();
  if (!/^[a-z][^\s<>\/]*$/.test(name)) throw new Error("Failed to execute 'createElement' on 'Document': The tag name provided ('" + name + "') is not a valid name.");
  return new (Object.prototype.hasOwnProperty.call(TAGS, name) ? TAGS[name] : HTMLElement)(name);
}

// ---- selectors: null means "cannot tell", reported as a gap ----
const PSEUDO = {
  'first-child': (e) => !e.previousElementSibling, 'last-child': (e) => !e.nextElementSibling, checked: (e) => !!e.checked,
  disabled: (e) => !!e.disabled, enabled: (e) => !e.disabled, empty: (e) => !e.firstChild, root: (e) => e === document.documentElement, focus: (e) => e === focused,
};
function compound(src) {
  const tests = [];
  const re = /\*|([\w-]+)|#([\w-]+)|\.([\w-]+)|\[\s*([\w-]+)\s*(?:([~|^$*]?=)\s*(?:"([^"]*)"|'([^']*)'|([\w-]+))\s*)?\]|:([\w-]+)(?:\(((?:[^()"']|"[^"]*"|'[^']*')*)\))?/y;
  while (re.lastIndex < src.length) {
    const at = re.lastIndex;
    const m = re.exec(src);
    if (!m || (m[1] && at > 0)) return null;
    if (m[1]) tests.push((e) => e.localName.toLowerCase() === m[1].toLowerCase());
    else if (m[2]) tests.push((e) => e.id === m[2]);
    else if (m[3]) tests.push((e) => e.classList.contains(m[3]));
    else if (m[4]) {
      const v = m[6] !== undefined ? m[6] : m[7] !== undefined ? m[7] : m[8];
      tests.push((e) => {
        const a = e.getAttribute(m[4]);
        if (a === null || !m[5]) return a !== null;
        return { '=': a === v, '~=': a.split(/\s+/).includes(v), '|=': a === v || a.startsWith(v + '-'), '^=': a.startsWith(v), '$=': a.endsWith(v), '*=': a.includes(v) }[m[5]];
      });
    } else if (m[9] === 'not' || m[9] === 'is' || m[9] === 'where') { const s = selector(m[10] || ''); tests.push((e) => s(e) === (m[9] !== 'not')); }
    else if (m[9] === 'nth-child' && /^\s*\d+\s*$/.test(m[10] || '')) tests.push((e) => e.parentNode && elements(e.parentNode).indexOf(e) === Number(m[10]) - 1);
    else if (m[9] && m[10] === undefined && Object.prototype.hasOwnProperty.call(PSEUDO, m[9])) tests.push(PSEUDO[m[9]]);
    else if (m[9]) return null;
  }
  return (e) => tests.every((t) => t(e));
}
function selector(text) {
  const src = String(text).trim();
  const unknown = () => { miss('selector ' + src.slice(0, 40)); return () => false; };
  const parts = src.match(/\s*[>+~,]\s*(?!=)|\s+|(?:[^\s>+~,\[("']|\[(?:"[^"]*"|'[^']*'|[^\]"'])*\]|\((?:"[^"]*"|'[^']*'|[^)"'])*\))+/g);
  if (!parts || parts.join('') !== src) return unknown();
  const alts = [[]];
  for (const p of parts) {
    const c = p.trim();
    if (c === ',') alts.push([]);
    else if (c === '' || /^[>+~]$/.test(c)) alts[alts.length - 1].push(c || ' ');
    else { const t = compound(c); if (!t) return unknown(); alts[alts.length - 1].push(t); }
  }
  if (alts.some((a) => a.length % 2 === 0 || a.some((x, i) => (typeof x === 'function') !== (i % 2 === 0)))) return unknown();
  const test = (e, a, i) => {
    if (!a[i](e)) return false;
    if (i === 0) return true;
    const c = a[i - 1];
    if (c === '>') return !!e.parentElement && test(e.parentElement, a, i - 2);
    if (c === '+') return !!e.previousElementSibling && test(e.previousElementSibling, a, i - 2);
    for (let n = c === '~' ? e.previousElementSibling : e.parentElement; n; n = c === '~' ? n.previousElementSibling : n.parentElement) if (test(n, a, i - 2)) return true;
    return false;
  };
  return (e) => alts.some((a) => test(e, a, a.length - 1));
}

// ---- HTML ----
const VOID = /^(?:area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/;
const RAW = /^(?:script|style|textarea|title|noscript|iframe|xmp)$/;
const BLOCK = /^(?:address|article|aside|blockquote|div|dl|fieldset|footer|form|h[1-6]|header|hr|main|menu|nav|ol|p|pre|section|table|ul)$/;
const HEAD = /^(?:title|meta|link|style|script|base|noscript|template)$/;
const ENT = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0' };
function decode(s) {
  return s.replace(/&(?:#x([\da-f]+)|#(\d+)|([a-z]\w*));/gi, (m, h, d, n) => { if (n) return ENT[n] || m; const c = parseInt(h || d, h ? 16 : 10); return c <= 0x10ffff ? String.fromCodePoint(c) : '\ufffd'; });
}
const encode = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
function html(n) {
  if (n.nodeType === 3) return n.parentNode && /^(?:script|style)$/.test(n.parentNode.localName) ? n.data : encode(n.data);
  if (n.nodeType === 8) return '<!--' + n.data + '-->';
  const a = Array.from(n[S].attrs, (p) => ' ' + p[0] + '="' + p[1].replace(/&/g, '&amp;').replace(/"/g, '&quot;') + '"').join('');
  return '<' + n.localName + a + '>' + (VOID.test(n.localName) ? '' : n[S].kids.map(html).join('') + '</' + n.localName + '>');
}
let parsing = false;
function parse(text, root) { const was = parsing; parsing = true; try { for (const x of parser(text, root, false)) void x; } finally { parsing = was; } if (!was && root.isConnected) walk(root).forEach(nameGlobal); }
// Yields at every </script> of the page, so a script sees only the elements above it.
function* parser(text, root, page) {
  const open = [root];
  const top = () => open[open.length - 1];
  const re = /<!--([\s\S]*?)(?:-->|$)|<![^>]*>|<\/([a-z][^\s>\/]*)[^>]*>|<([a-z][^\s>\/]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/gi;
  let at = 0;
  let m;
  const put = (n) => {
    if (page) {
      const t = n.nodeType === 1 ? n.localName : '';
      if (t === 'html' || t === 'head' || t === 'body') {
        const have = t === 'html' ? document.documentElement : document[t];
        if (t === 'body') { if (!document.body) root.documentElement.appendChild(n); else n[S].attrs.forEach((v, k) => have.setAttribute(k, v)); open.length = 1; open.push(root.documentElement, document.body); }
        else { n[S].attrs.forEach((v, k) => have.setAttribute(k, v)); open.length = 1; open.push(root.documentElement); if (t === 'head') open.push(have); }
        return false;
      }
      if (!document.body && !(top() === document.head && !/^[a-z]/.test(t) && n.nodeType !== 1)) {
        if (HEAD.test(t) || n.nodeType === 8 || (n.nodeType === 3 && !n.data.trim())) { document.head.appendChild(n); return true; }
        root.documentElement.appendChild(make('body')); open.length = 1; open.push(root.documentElement, document.body);
      }
    }
    top().appendChild(n);
    return true;
  };
  const say = (s) => { if (s) put(new Text(decode(s))); };
  while ((m = re.exec(text)) !== null) {
    say(text.slice(at, m.index));
    at = re.lastIndex;
    if (m[1] !== undefined) put(new Comment(m[1]));
    else if (m[2]) {
      const t = m[2].toLowerCase();
      for (let i = open.length - 1; i > 0; i--) if (open[i].localName.toLowerCase() === t) { if (!(page && /^(?:html|body)$/.test(t))) open.length = i; break; }
    } else if (m[3]) {
      const inSvg = top() instanceof SVGElement && top().localName !== 'foreignObject';
      const t = m[3].toLowerCase();
      const el = t === 'svg' || inSvg ? make(m[3], SVG_NS) : make(t);
      const selfClosed = /\/\s*$/.test(m[4]);
      for (const a of m[4].matchAll(/([^\s"'<>\/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'<>]+)))?/g)) {
        const k = a[1].toLowerCase();
        if (!el[S].attrs.has(k)) el[S].attrs.set(k, decode(a[2] !== undefined ? a[2] : a[3] !== undefined ? a[3] : a[4] || ''));
      }
      if (t === 'template' || t === 'base' || t === 'iframe' || t === 'frameset') miss('<' + t + '>');
      if (t === 'tr' && top().localName === 'table') miss('implied <tbody>');
      const auto = /^(?:li|option|tr)$/.test(t) ? new RegExp('^' + t + '$') : /^t[dh]$/.test(t) ? /^t[dh]$/ : /^d[dt]$/.test(t) ? /^d[dt]$/ : BLOCK.test(t) ? /^p$/ : null;
      if (auto && open.length > 1 && auto.test(top().localName)) open.pop();
      if (!put(el)) continue;
      nameGlobal(el);
      if (!inSvg && RAW.test(t)) {
        const end = new RegExp('</' + t + '\\s*>', 'ig');
        end.lastIndex = at;
        const e = end.exec(text);
        const body = text.slice(at, e ? e.index : text.length);
        if (body) el.appendChild(new Text(t === 'textarea' || t === 'title' ? decode(body) : body));
        const line = text.slice(0, at).split('\n').length - 1;
        at = re.lastIndex = e ? end.lastIndex : text.length;
        if (t === 'script' && page) yield { el: el, code: body, line: line };
      } else if (!VOID.test(t) && !(selfClosed && el instanceof SVGElement)) open.push(el);
    }
  }
  say(text.slice(at));
}

// ---- document and window ----
let focused = null;
let ready = 'loading';
class Document extends Node {
  constructor() { super(9, '#document'); }
  get documentElement() { return elements(this)[0] || null; }
  get head() { return elements(this.documentElement).find((e) => e.localName === 'head') || null; }
  get body() { return elements(this.documentElement).find((e) => e.localName === 'body') || null; }
  get title() { const t = this.querySelector('title'); return t ? t.textContent.trim() : ''; }
  set title(v) { let t = this.querySelector('title'); if (!t) this.head.appendChild(t = make('title')); t.textContent = v; }
  get readyState() { return ready; }
  set body(v) { miss('document.body setter'); }
  get activeElement() { return focused || this.body; }
  get defaultView() { return G; }
  get location() { return G.location; }
  set location(v) { miss('navigation'); }
  get scrollingElement() { return this.documentElement; }
  get forms() { return this.getElementsByTagName('form'); }
  get images() { return this.getElementsByTagName('img'); }
  hasFocus() { return true; }
  getElementById(id) { return walk(this).find((e) => e.id === String(id)) || null; }
  getElementsByName(n) { return live(() => walk(this).filter((e) => e.getAttribute('name') === String(n)), NodeList); }
  createElement(n) { return make(n); }
  createElementNS(ns, n) { return make(n, ns); }
  createTextNode(d) { return new Text(d); }
  createComment(d) { return new Comment(d); }
  createDocumentFragment() { return new DocumentFragment(); }
}
const document = new Document();
Object.assign(document, { hidden: false, visibilityState: 'visible', cookie: '', characterSet: 'UTF-8', compatMode: 'CSS1Compat', referrer: '', currentScript: null, fullscreenElement: null, nodeValue: null,
  URL: 'http://localhost/', fonts: guard({ status: 'loaded', ready: Promise.resolve(), check: () => true, load: () => Promise.resolve([]), addEventListener() {} }, 'document.fonts') });
document.appendChild(make('html')).appendChild(make('head'));

function storage() {
  const m = new Map();
  const api = { getItem: (k) => m.has(String(k)) ? m.get(String(k)) : null, setItem: (k, v) => { m.set(String(k), String(v)); }, removeItem: (k) => { m.delete(String(k)); }, clear: () => m.clear(), key: (i) => Array.from(m.keys())[i] || null };
  return new Proxy(api, {
    get: (t, k) => k in t ? t[k] : k === 'length' ? m.size : m.get(k),
    set: (t, k, v) => { m.set(String(k), String(v)); return true; },
    has: (t, k) => k in t || m.has(k),
    deleteProperty: (t, k) => { m.delete(k); return true; },
    ownKeys: () => Array.from(m.keys()),
    getOwnPropertyDescriptor: (t, k) => m.has(k) ? { value: m.get(k), enumerable: true, configurable: true } : undefined,
  });
}
let now = 0;
let seq = 0;
const tasks = new Map();
function later(fn, ms, every, args) {
  if (typeof fn !== 'function') { skip('string timer'); return 0; }
  const id = ++seq;
  tasks.set(id, { fn: fn, at: now + Math.max(Number(ms) || 0, 1), every: every ? Math.max(Number(ms) || 0, 4) : 0, args: args, id: id });
  return id;
}
const cancel = (id) => { tasks.delete(id); };
const define = (k, v) => Object.defineProperty(G, k, { value: v, writable: true, configurable: true, enumerable: true });
const quiet = {};
for (const k of 'log info warn error debug table group groupCollapsed groupEnd time timeEnd timeLog trace dir dirxml assert count countReset clear'.split(' ')) quiet[k] = () => {};
const classes = { Event, UIEvent, CustomEvent, KeyboardEvent, MouseEvent, PointerEvent, EventTarget, NodeList, HTMLCollection, Node, CharacterData, Text, Comment, DocumentFragment, DOMTokenList, Element, HTMLElement, SVGElement,
  HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement, HTMLOptionElement, HTMLBodyElement, HTMLButtonElement, HTMLCanvasElement, ImageData, CanvasRenderingContext2D, Document };
for (const k in classes) Object.defineProperty(G, k, { value: classes[k], writable: true, configurable: true });
class ResizeObserver {
  constructor(fn) { if (typeof fn !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'Function'."); this[S] = fn; }
  observe(el) { guessed('ResizeObserver'); later(() => this[S]([{ target: el, contentRect: Object.assign({}, BOX), borderBoxSize: [{ inlineSize: 320, blockSize: 240 }], contentBoxSize: [{ inlineSize: 320, blockSize: 240 }] }], this), 16, false, []); }
  unobserve() {}
  disconnect() {}
}
define('ResizeObserver', ResizeObserver);
function clone(v, seen) {
  if (v === null || typeof v !== 'object') { if (typeof v === 'function') miss('structuredClone of a function'); return v; }
  if (seen.has(v)) return seen.get(v);
  if (!Array.isArray(v) && Object.getPrototypeOf(v) !== Object.prototype) { miss('structuredClone of a class'); return v; }
  const c = Array.isArray(v) ? [] : {};
  seen.set(v, c);
  for (const k of Object.keys(v)) c[k] = clone(v[k], seen);
  return c;
}
define('structuredClone', (v) => clone(v, new Map()));
const vars = {
  window: G, self: G, top: G, parent: G, frames: G, document: document, console: quiet, name: '', length: 0, closed: false, origin: 'http://localhost', isSecureContext: true,
  innerWidth: 1280, innerHeight: 720, outerWidth: 1280, outerHeight: 800, devicePixelRatio: 1, scrollX: 0, scrollY: 0, pageXOffset: 0, pageYOffset: 0, screenX: 0, screenY: 0, frameElement: null, opener: null, event: undefined,
  screen: guard({ width: 1280, height: 800, availWidth: 1280, availHeight: 800, colorDepth: 24, pixelDepth: 24 }, 'screen'),
  navigator: guard({ userAgent: 'Mozilla/5.0', platform: '', vendor: '', language: 'en-US', languages: ['en-US'], onLine: true, maxTouchPoints: 0, cookieEnabled: true, hardwareConcurrency: 4, vibrate: () => true }, 'navigator'),
  location: guard({ href: 'http://localhost/', protocol: 'http:', host: 'localhost', hostname: 'localhost', port: '', pathname: '/', search: '', hash: '', origin: 'http://localhost', toString() { return this.href; } }, 'location'),
  history: guard({ length: 1, state: null, scrollRestoration: 'auto', pushState() {}, replaceState() {} }, 'history'),
  performance: guard({ now: () => now, timeOrigin: Date.now(), mark() {}, measure() {} }, 'performance'),
  localStorage: storage(), sessionStorage: storage(),
  setTimeout: (f, ms, ...a) => later(f, ms, false, a), setInterval: (f, ms, ...a) => later(f, ms, true, a), clearTimeout: cancel, clearInterval: cancel,
  requestAnimationFrame: (f) => { if (typeof f !== 'function') throw new TypeError("Failed to execute 'requestAnimationFrame' on 'Window': parameter 1 is not of type 'Function'."); return later(() => f(now), 16, false, []); }, cancelAnimationFrame: cancel,
  queueMicrotask: (f) => { Promise.resolve().then(() => call(f)); },
  addEventListener: add, removeEventListener: remove, dispatchEvent: dispatch,
  matchMedia: (q) => guard({ matches: false, media: String(q), onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }, 'matchMedia()'),
  alert() {}, focus() {}, blur() {}, scroll() {}, scrollTo() {}, scrollBy() {}, print() {}, stop() {}, close() {},
};
for (const k in vars) define(k, vars[k]);
define('Image', function () { return make('img'); });
define('Option', function (text, value, selected) {
  const o = make('option');
  if (text !== undefined) o.textContent = String(text);
  if (value !== undefined) o.value = value;
  if (selected) o.setAttribute('selected', '');
  if (arguments.length > 3) o.selected = arguments[3];
  return o;
});
for (const k of ('beforeunload blur click contextmenu dblclick error focus hashchange input keydown keypress keyup load message mousedown mousemove mouseup offline online pagehide pageshow pointerdown pointermove pointerup popstate ' +
  'resize scroll storage touchcancel touchend touchmove touchstart unhandledrejection unload wheel').split(' ')) if (k !== 'touchstart' && k !== 'touchend' && k !== 'touchmove' && k !== 'touchcancel') define('on' + k, null);
// Real window members we do not implement: reading one, even with typeof, is a gap.
for (const k of ('AbortController AbortSignal Animation Audio AudioBuffer AudioContext AudioNode AudioParam Blob BroadcastChannel CSS CSSStyleSheet ClipboardItem CustomElementRegistry DOMException DOMMatrix DOMParser DOMPoint DOMRect ' +
  'DataTransfer DragEvent File FileReader FocusEvent FontFace FormData GPU GainNode HTMLAnchorElement HTMLAudioElement HTMLDialogElement HTMLDivElement HTMLFormElement HTMLImageElement HTMLMediaElement HTMLVideoElement Headers InputEvent ' +
  'IntersectionObserver KeyframeEffect MediaRecorder MessageChannel MutationObserver Notification OfflineAudioContext OffscreenCanvas OscillatorNode Path2D PerformanceObserver Range ReadableStream Request Response ' +
  'SVGSVGElement Selection ShadowRoot SharedWorker SpeechSynthesisUtterance StorageEvent TextDecoder TextEncoder Touch TouchEvent TransitionEvent URL URLSearchParams WebGL2RenderingContext WebGLRenderingContext WebSocket WheelEvent Window Worker ' +
  'XMLHttpRequest XMLSerializer webkitAudioContext webkitURL webkitRequestAnimationFrame atob btoa caches cancelIdleCallback chrome clientInformation confirm cookieStore createImageBitmap crypto customElements external fetch find ' +
  'getComputedStyle getSelection indexedDB launchQueue moveBy moveTo navigation open postMessage prompt reportError requestIdleCallback resizeBy resizeTo scheduler screenLeft screenTop speechSynthesis styleMedia ' +
  'trustedTypes visualViewport').split(' ')) {
  Object.defineProperty(G, k, { configurable: true, get() { miss(k); return undefined; }, set(v) { define(k, v); } });
}
// <canvas id="lcd"> is also the global "lcd" until a script defines that name.
function nameGlobal(el) {
  const id = el.id;
  if (!id || id in G) return;
  Object.defineProperty(G, id, { configurable: true, get() { return document.getElementById(id) || undefined; }, set(v) { define(id, v); } });
}

let page = null;
const deferred = [];
gap = guess = ''; // setup itself is never the page's doing
return {
  report: report,
  skip: (s) => skip(String(s)),
  unrun: () => unrun,
  open(text) { parsing = true; page = parser(String(text), document, true); },
  // The next script to run, as JSON, or '' when the document is parsed.
  next() {
    document.currentScript = null;
    parsing = true;
    for (let r = page.next(); !r.done; r = page.next()) {
      const el = r.value.el;
      const type = (el.getAttribute('type') || '').toLowerCase().trim();
      const module = type === 'module';
      if (type === 'importmap') miss('import map');
      if ((type && !module && !/^(?:text|application)\/(?:x-)?(?:java|ecma)script$/.test(type)) || (el.hasAttribute('nomodule') && !module)) continue;
      const src = el.getAttribute('src');
      const job = JSON.stringify({ src: src, code: r.value.code, line: r.value.line, module: module });
      if (module || (src !== null && (el.hasAttribute('defer') || el.hasAttribute('async')))) { deferred.push(job); continue; }
      document.currentScript = el;
      parsing = false;
      return job;
    }
    if (!document.body) document.documentElement.appendChild(make('body'));
    parsing = false;
    if (ready === 'loading') ready = 'interactive';
    return deferred.shift() || '';
  },
  loaded() { document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true })); },
  complete() { ready = 'complete'; document.dispatchEvent(new Event('readystatechange')); G.dispatchEvent(new Event('load')); },
  // Runs the next timer of the first two (virtual) seconds.
  tick() {
    let t = null;
    for (const x of tasks.values()) if (!t || x.at < t.at || (x.at === t.at && x.id < t.id)) t = x;
    if (!t || t.at > 2000) return false;
    now = Math.max(now, t.at);
    if (t.every) t.at = now + t.every; else tasks.delete(t.id);
    try { t.fn.apply(G, t.args); } catch (e) { report(e); }
    return true;
  },
  first: () => errors.length ? JSON.stringify(errors[0]) : '',
};
})()`;

/** Local reference -> file key; shared by the launcher and the sandbox. */
const RESOLVE = String.raw`
const P = require('path').posix;
function resolveRef(ref, from, has) {
  let r = String(ref).trim().split(/[?#]/)[0];
  if (!r || /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(r)) return '';
  try { r = decodeURIComponent(r); } catch (e) {}
  const dir = P.dirname(from);
  const bases = r.charAt(0) === '/' ? ['.', 'public', dir] : [dir];
  for (const b of bases) { const k = P.normalize(P.join(b, r.replace(/^\/+/, ''))); if (!/^\.\.(?:\/|$)/.test(k) && has(k)) return k; }
  return '';
}`;

/** Main script of the locked-down process: stdin = {env, page, files}. */
const SANDBOX = String.raw`'use strict';
const vm = require('vm');
const input = JSON.parse(require('fs').readFileSync(0, 'utf8'));
const out = process.stdout;
${RESOLVE}
const has = (k) => Object.prototype.hasOwnProperty.call(input.files, k);
const context = vm.createContext(Object.create(null));
const api = vm.runInContext(input.env, context, { filename: 'sandbox-env' });
process.on('unhandledRejection', (e) => api.report(e));
process.on('uncaughtException', (e) => api.report(e));
// Nothing here is reachable from the page; removed in case that ever changes.
for (const k of ['fetch', 'WebSocket', 'EventSource', 'require', 'module', 'process']) delete globalThis[k];
const turn = () => new Promise((r) => setImmediate(r));
const importModuleDynamically = () => { api.skip('dynamic import()'); return new Promise(() => {}); };
const modules = new Map();
const mod = (code, id, line) => new vm.SourceTextModule(code, { context, identifier: 'page:' + id, lineOffset: line, importModuleDynamically, initializeImportMeta(meta) { meta.url = 'http://localhost/' + id; } });
function link(spec, parent) {
  const k = /^[.\/]/.test(spec) ? resolveRef(spec, parent.identifier.slice(5), has) : '';
  if (!k) { api.skip('module ' + spec); throw new Error('module not available'); }
  if (!modules.has(k)) modules.set(k, mod(input.files[k], k, 0));
  return modules.get(k);
}
async function run(job) {
  let file = input.page;
  if (job.src !== null) {
    file = resolveRef(job.src, input.page, has);
    if (!file) { api.skip('script ' + job.src); return; }
  }
  const code = job.src !== null ? input.files[file] : job.code;
  const line = job.src !== null ? 0 : job.line;
  try {
    if (!job.module) { new vm.Script(code, { filename: 'page:' + file, lineOffset: line, importModuleDynamically }).runInContext(context); return; }
    const m = job.src !== null && modules.get(file) || mod(code, file, line);
    if (job.src !== null) modules.set(file, m);
    if (m.status === 'unlinked') await m.link(link);
    // Not awaited past one turn: a top-level await may need timers.
    m.evaluate().catch((e) => api.report(e));
  } catch (e) { api.report(e); }
}
function verdict() {
  const raw = api.first();
  if (!raw) return api.unrun() ? { ok: true, note: input.page + ': loaded without errors, but this check did not run: ' + api.unrun() } : { ok: true };
  const e = JSON.parse(raw);
  // Made-up sizes cannot cause these; anything else might come from them.
  if (!e.gap && e.guess && !/^[\w$.]+ is not (?:a function|defined)$|before initialization$|already been declared$|constant variable\.$|does not provide an export/.test(e.message)) e.gap = e.guess;
  // A CamelCase name may be a browser class missing here, unless the page declares it.
  if (!e.gap && /^[A-Z][A-Za-z\d]*[a-z]/.test(e.missing) && !Object.values(input.files).some((s) => new RegExp('\\b(?:class|function|const|let|var)\\s+' + e.missing.replace(/\$/g, '\\$') + '\\b').test(s))) e.gap = e.missing;
  const at = /page:([^\n]*?):(\d+)/.exec(e.stack);
  const text = (at ? at[1] + ':' + at[2] : input.page) + ': uncaught ' + (e.name || 'error') + ' when the page loads: ' + e.message.split('\n')[0].slice(0, 160);
  return e.gap ? { ok: true, note: text + ' - after using ' + e.gap + ', which this check cannot reproduce' } : { ok: false, error: text + (/getContext is not a function/.test(e.message) ? ': that element is not a <canvas>; give the canvas an id no other element has, SVG ids included' : '') };
}
(async () => {
  api.open(input.files[input.page]);
  for (let j = api.next(); j; j = api.next()) { await run(JSON.parse(j)); await turn(); }
  api.loaded(); await turn();
  api.complete(); await turn();
  for (let i = 0; i < 3000 && api.tick(); i++) await turn();
  out.write(JSON.stringify(verdict()));
})();`;

/** `node -e <unpack> -- <launcher> <ms per page> <pages>`, run in the isolated copy. */
const LAUNCHER = String.raw`
const fs = require('fs');
const path = require('path');
const cp = require('child_process');
const ENV = ${JSON.stringify(PAGE_ENV)};
const SANDBOX = ${JSON.stringify(SANDBOX)};
const NOTE = ${JSON.stringify(NOT_JUDGED_PREFIX)};
${RESOLVE}
const root = fs.realpathSync('.');
function load(file) {
  try {
    const real = fs.realpathSync(file);
    if (real.indexOf(root + path.sep) !== 0 || fs.statSync(real).size > 2e6) return null;
    return fs.readFileSync(real, 'utf8');
  } catch (e) { return null; }
}
const limit = Number(process.argv[2]);
const failed = [];
for (const arg of process.argv.slice(3)) {
  const page = path.posix.normalize(arg);
  const files = {};
  const queue = [page];
  while (queue.length > 0 && Object.keys(files).length < 200) {
    const file = queue.shift();
    if (Object.prototype.hasOwnProperty.call(files, file)) continue;
    const text = load(file);
    if (text === null) continue;
    files[file] = text;
    const refs = /["'=]([^"'=\s<>]+\.m?js(?:[?#][^"'\s<>]*)?)(?=["'\s>])/g;
    for (let m = refs.exec(text); m; m = refs.exec(text)) { const k = resolveRef(m[1], file, fs.existsSync); if (k) queue.push(k); }
  }
  if (files[page] === undefined) continue;
  const env = {};
  for (const k of ['ELECTRON_RUN_AS_NODE', 'SystemRoot']) if (process.env[k]) env[k] = process.env[k];
  const permission = process.allowedNodeEnvironmentFlags.has('--permission') ? '--permission' : '--experimental-permission';
  const r = cp.spawnSync(process.execPath, [permission, '--no-warnings', '--experimental-vm-modules', '--disallow-code-generation-from-strings', '--max-old-space-size=512', '--input-type=commonjs', '-e', SANDBOX],
    { input: JSON.stringify({ env: ENV, page: page, files: files }), env: env, cwd: root, encoding: 'utf8', timeout: limit, killSignal: 'SIGKILL', maxBuffer: 1e6, windowsHide: true });
  let v = null;
  try { v = JSON.parse(r.stdout); } catch (e) {}
  if (v && !v.ok) failed.push(v.error);
  else if (!v || v.note) process.stdout.write(NOTE + (v ? v.note : page + (r.error && r.error.code === 'ETIMEDOUT' ? ' did not finish loading in ' + limit + ' ms' : ' could not be run in the sandbox')) + '\n');
}
if (failed.length > 0) { process.stderr.write(failed.join('\n') + '\n'); process.exit(1); }
`;

/** The launcher itself exceeds the Windows command line limit (32,767 chars). */
const PACKED_LAUNCHER = deflateRawSync(LAUNCHER).toString('base64');
export const UNPACK =
  "new Function('require', require('zlib').inflateRawSync(Buffer.from(process.argv[1], 'base64')).toString())(require)";

/** The command that loads `pages` (relative paths in the isolated copy). */
export function webLoadCommand(pages: readonly string[], timeoutMs: number): string[] {
  const targets = pages.slice(0, MAX_PAGES);
  // Stay well inside the check's own timeout, which would count as a failure.
  const perPage = Math.min(MAX_PAGE_MS, Math.floor((timeoutMs * 0.6) / targets.length));
  return [
    process.execPath,
    '--input-type=commonjs',
    '-e',
    UNPACK,
    '--',
    PACKED_LAUNCHER,
    String(perPage),
    ...targets,
  ];
}
