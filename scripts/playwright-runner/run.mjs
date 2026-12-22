#!/usr/bin/env node
/**
 * Akasha browser automation runner (spec 39).
 * Reads JSON commands from stdin (one per line), executes via Playwright, writes JSON result to stdout.
 * Commands: init, navigate, snapshot, click, fill, wait, screenshot, close.
 * Usage: node run.mjs [--headless]  (default headless=true)
 */

import { chromium } from 'playwright';
import { createInterface } from 'readline';
import { Writable } from 'node:stream';

/** Readline must not use process.stdout here — it would mix with JSON lines from send(). */
const readlineSink = new Writable({
  write(_chunk, _encoding, callback) {
    callback();
  },
});

const args = process.argv.slice(2);
const headless = !args.includes('--headed');

let browser = null;
let context = null;
let page = null;
let allowedDomains = [];
let blockedDomains = [];
let consoleLog = [];
let networkLog = [];
const sockets = new Set();

function appendLog(buffer, record) {
  buffer.push({ at: new Date().toISOString(), ...record });
  if (buffer.length > 200) buffer.splice(0, buffer.length - 200);
}

function scrubText(text) {
  return String(text)
    .replace(/((?:authorization|proxy-authorization|cookie|set-cookie)\s*:\s*)[^\r\n]+/gi, '$1[redacted]')
    .replace(/(\bbearer\s+)[^\s,;]+/gi, '$1[redacted]')
    .replace(/((?:api[_-]?key|token|password|secret|bearer)\s*[:=]\s*)[^\s,;]+/gi, '$1[redacted]').slice(0, 2000);
}

function scrubUrl(raw) {
  try {
    const url = new URL(raw);
    url.username = ''; url.password = '';
    for (const key of url.searchParams.keys()) if (/token|key|secret|password|auth|signature/i.test(key)) url.searchParams.set(key, '[redacted]');
    return url.toString().slice(0, 1024);
  } catch { return String(raw).slice(0, 1024); }
}

function domainAllowed(raw) {
  try {
    const url = new URL(raw);
    if (['about:', 'data:', 'blob:'].includes(url.protocol)) return true;
    if (!['http:', 'https:', 'ws:', 'wss:'].includes(url.protocol)) return false;
    const host = url.hostname.toLowerCase();
    const match = rule => rule === '*' || host === rule || host.endsWith(`.${rule}`);
    return !blockedDomains.some(match) && allowedDomains.some(match);
  } catch { return false; }
}

async function configurePolicy(params = {}) {
  if (!context) throw new Error('Browser not initialized');
  if (!Array.isArray(params.allowed_domains) || !Array.isArray(params.blocked_domains)) throw new Error('Domain policy arrays required');
  allowedDomains = params.allowed_domains.map(value => String(value).trim().toLowerCase());
  blockedDomains = params.blocked_domains.map(value => String(value).trim().toLowerCase());
  for (const socket of sockets) if (!domainAllowed(socket.url())) { await socket.close({ code: 1008, reason: 'Domain policy changed' }).catch(() => {}); sockets.delete(socket); }
  if (page && !domainAllowed(page.url())) {
    await page.goto('about:blank');
    if (params.next_command !== 'navigate') throw new Error('Current page is no longer authorized; navigate to an allowed domain');
  }
}


function send(obj) {
  console.log(JSON.stringify(obj));
}

function formatPlaywrightError(e, action, timeoutSecs) {
  const msg = e?.message || String(e);
  const looksLikeTimeout = /timed out|timeout/i.test(msg);
  const looksLikeMissingBrowser = /Executable doesn't exist|browserType\.launch|playwright install/i.test(msg);
  if (looksLikeMissingBrowser) {
    return `${action}: Playwright browser is not installed. Run "npx playwright install chromium" (or use install_playwright in Akasha tools).`;
  }
  if (looksLikeTimeout) {
    return `${action}: timed out after ${timeoutSecs}s. Retry with a higher timeout_secs. If browser binaries are missing, run "npx playwright install chromium" (install_playwright).`;
  }
  return msg;
}

async function handleInit(params = {}) {
  try {
    if (browser) {
      await browser.close();
        browser = null;
      context = null;
      page = null;
    }
    const headlessMode = params.headless !== false;
    browser = await chromium.launch({ headless: headlessMode });
    context = await browser.newContext({
      userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
      viewport: { width: 1280, height: 720 },
      ignoreHTTPSErrors: true,
      serviceWorkers: 'block',
    });
    allowedDomains = []; blockedDomains = []; consoleLog = []; networkLog = [];
    sockets.clear();
    await context.route('**/*', async route => {
      if (domainAllowed(route.request().url())) await route.continue();
      else {appendLog(networkLog, { kind: 'blocked', url: scrubUrl(route.request().url()) }); await route.abort('blockedbyclient');}
    });
    // Playwright >= 1.48; a routed socket does not connect until connectToServer is called.
    await context.routeWebSocket('**/*', socket => {
      if (domainAllowed(socket.url())) {sockets.add(socket); socket.connectToServer();}
      else void socket.close({code:1008, reason:'Domain denied'});
    });
    page = await context.newPage();
    page.on('console', event => appendLog(consoleLog, { kind:event.type(), text:scrubText(event.text()) }));
    page.on('pageerror', error => appendLog(consoleLog, { kind:'pageerror', text:scrubText(error.message) }));
    page.on('response', response => appendLog(networkLog, {kind:'response',url:scrubUrl(response.url()),status:response.status()}));
    page.on('requestfailed', request => appendLog(networkLog, {kind:'failed',url:scrubUrl(request.url()),error:scrubText(request.failure()?.errorText ?? '')}));
    page.setDefaultTimeout((params.action_timeout_secs || 30) * 1000);
    send({ ok: true, result: 'initialized', protocol: 2 });
  } catch (e) {
    send({ ok: false, error: e.message || String(e) });
  }
}

async function handleNavigate(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const url = params.url || '';
    const allowHttp = !!params.allow_http;
    if (!url.startsWith('https://') && !(allowHttp && url.startsWith('http://'))) {
      send({ ok: false, error: allowHttp ? 'Invalid URL: expected http(s) URL.' : 'Domain policy: only https URLs are allowed by default (set allow_http=true only for trusted local/test domains).' });
      return;
    }
    const timeoutSecs = params.timeout_secs ?? 30;
    const response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout: timeoutSecs * 1000 });
    const title = await page.title();
    const status = response ? response.status() : 0;
    send({ ok: true, result: { title, status: status, url: page.url() } });
  } catch (e) {
    send({ ok: false, error: formatPlaywrightError(e, 'navigate', params.timeout_secs ?? 30) });
  }
}

// Read the current document before moving so virtualized lists retain earlier hits.
async function scanPage(phrase) {
  const needle = String(phrase || '').trim().toLowerCase();
  const excerpts = [];
  let previousLength = 0;
  let previousHeight;
  let state = 'scroll limit reached';
  for (let step = 0; step <= 6; step++) {
    if (!domainAllowed(page.url())) throw new Error('Current page is no longer authorized');
    const sample = await page.evaluate(({needle, previousLength}) => {
      const text = document.body?.innerText || '';
      const index = needle ? text.toLowerCase().indexOf(needle) : -1;
      const start = index >= 0 ? Math.max(0, index - 700) : 0;
      return {
        found: index >= 0,
        length: text.length,
        excerpt: index >= 0 ? text.slice(start, start + 3000)
          : previousLength && text.length > previousLength
            ? text.slice(previousLength, previousLength + 6000)
            : text.slice(-850),
        y: window.scrollY,
        height: document.scrollingElement?.scrollHeight,
      };
    }, {needle, previousLength});
    if (sample.found) return 'Match after ' + step + ' scrolls\n' + sample.excerpt;
    if (sample.length !== previousLength || sample.height !== previousHeight) {
      excerpts.push(sample.excerpt);
    }
    previousLength = sample.length;
    previousHeight = sample.height;
    if (step === 6) break;
    await page.evaluate(() => window.scrollBy({top: innerHeight * 0.9, behavior: 'instant'}));
    await page.waitForTimeout(350);
    const stalled = await page.evaluate(({y, height}) =>
      window.scrollY === y && document.scrollingElement?.scrollHeight === height, sample);
    if (stalled) {
      state = 'no further movement';
      break;
    }
  }
  return [needle ? 'No match in scanned text' : 'Page excerpts', state, ...excerpts].join('\n');
}

// Older protocol-2 daemons send only {cmd:"snapshot"}. On those clients,
// a second read of the same document can retrieve lazy-loaded content.
let legacyReadUrl;
async function handleSnapshot(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const legacy = params.scroll === undefined && params.cmd === 'snapshot';
    const repeat = legacy && legacyReadUrl === page.url();
    legacyReadUrl = legacy ? page.url() : undefined;
    if (params.scroll === true || repeat) {
      const text = await scanPage(params.find);
      send({ok: true, result: {text, links: []}});
      return;
    }
    const text = await page.evaluate((compact) => {
      const body = document.body;
      if (!body) return '';
      if (compact) {
        const main = document.querySelector('main, [role="main"], #content, .page_inner');
        const root = main?.innerText?.trim().length > 120 ? main : body;
        const visible = root.innerText.replace(/[ \t]+/g, ' ').replace(/\n{3,}/g, '\n\n').trim();
        const headings = [...root.querySelectorAll('h1,h2,h3,h4')].filter(e => e.getClientRects().length);
        const anchors = [...root.querySelectorAll('a[href]')].filter(e => e.getClientRects().length);
        const labels = anchors.filter(a => a.title && a.innerText.trim().endsWith('...') && /^https?:/.test(a.href))
          .slice(0, 4).map(a => a.title.slice(0, 180) + ' [' + a.href + ']').join('\n');
        const outline = visible.length > 5500 ? headings.slice(0, 20).map(h => h.innerText.slice(0, 70)).join(' | ') : '';
        const links = anchors.filter(a => /^https?:/.test(a.href) && a.innerText.trim())
          .slice(0, 18).map(a => (a.title || a.innerText).slice(0, 100) + ' [' + a.href + ']').join('\n');
        return [location.origin + location.pathname, labels, outline, visible, links].filter(Boolean).join('\n');
      }
      const getText = (el) => {
        if (el.nodeType === Node.TEXT_NODE) return el.textContent || '';
        if (el.nodeType !== Node.ELEMENT_NODE) return '';
        const tag = el.tagName.toLowerCase();
        if (tag === 'script' || tag === 'style') return '';
        let out = '';
        for (const child of el.childNodes) out += getText(child);
        if (tag === 'p' || tag === 'div' || tag === 'br' || tag === 'li' || tag === 'h1' || tag === 'h2' || tag === 'h3' || tag === 'tr') out += '\n';
        if (tag === 'a' && el.href) out += ` [${el.href}]`;
        return out;
      };
      return getText(body).replace(/\n{3,}/g, '\n\n').trim();
    }, params.compact === true);
    if (params.compact && /^(?:forbidden|access denied|403 forbidden|404 not found)$/i.test(text.split('\n').slice(1).join(' ').trim())) {
      send({ok: false, error: 'Access error page, no readable content. Check the exact site address in the search results. Do not retry this address.'});
      return;
    }
    const links = await page.evaluate(() => {
      const as = Array.from(document.querySelectorAll('a[href]'));
      return as.slice(0, 100).map(a => ({ href: a.href, text: (a.textContent || '').trim().slice(0, 80) }));
    });
    send({ ok: true, result: { text: text.slice(0, 100000), links } });
  } catch (e) {
    send({ ok: false, error: formatPlaywrightError(e, 'snapshot', 30) });
  }
}

async function handleClick(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const sel = (params && params.selector) || '';
    if (!sel) {
      send({ ok: false, error: 'click requires params.selector (CSS selector)' });
      return;
    }
    const timeout = (params.timeout_secs ?? 30) * 1000;
    await page.click(sel, { timeout });
    send({ ok: true, result: { clicked: true, selector: sel } });
  } catch (e) {
    send({ ok: false, error: formatPlaywrightError(e, 'click', params.timeout_secs ?? 30) });
  }
}

async function handleFill(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const sel = (params && params.selector) || '';
    const value = (params && params.value) != null ? String(params.value) : '';
    if (!sel) {
      send({ ok: false, error: 'fill requires params.selector' });
      return;
    }
    const timeout = (params.timeout_secs ?? 30) * 1000;
    await page.fill(sel, value, { timeout });
    send({ ok: true, result: { filled: true, selector: sel } });
  } catch (e) {
    send({ ok: false, error: formatPlaywrightError(e, 'fill', params.timeout_secs ?? 30) });
  }
}

async function handleWait(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const ms = params && params.milliseconds;
    const sel = params && params.selector;
    if (typeof ms === 'number' && ms >= 0 && !sel) {
      const capped = Math.min(ms, 120000);
      await new Promise((r) => setTimeout(r, capped));
      send({ ok: true, result: { waited_ms: capped } });
      return;
    }
    if (!sel || typeof sel !== 'string') {
      send({ ok: false, error: 'wait requires params.selector (string) or params.milliseconds (number)' });
      return;
    }
    const timeout = (params.timeout_secs ?? 30) * 1000;
    await page.waitForSelector(sel, { timeout });
    send({ ok: true, result: { waited: true, selector: sel } });
  } catch (e) {
    send({ ok: false, error: e.message || String(e) });
  }
}

async function handleScreenshot(params) {
  if (!page) {
    send({ ok: false, error: 'Browser not initialized; send init first.' });
    return;
  }
  try {
    const fullPage = !!(params && params.full_page);
    const buf = await page.screenshot({ type: 'png', fullPage });
    send({ ok: true, result: { format: 'png', data_base64: buf.toString('base64'), url:scrubUrl(page.url()), viewport:page.viewportSize() } });
  } catch (e) {
    send({ ok: false, error: e.message || String(e) });
  }
}

async function handleClose() {
  try {
    if (browser) {
      await browser.close();
      browser = null;
      context = null;
      page = null;
    }
    send({ ok: true, result: 'closed' });
  } catch (e) {
    send({ ok: false, error: e.message || String(e) });
  }
}

async function dispatch(line) {
  let cmd;
  try {
    cmd = JSON.parse(line);
  } catch {
    send({ ok: false, error: 'Invalid JSON' });
    return;
  }
  const action = cmd.cmd || cmd.action;
  const params = cmd.params || cmd;
  if (!['snapshot', 'configure_policy'].includes(action)) legacyReadUrl = undefined;
  switch (action) {
    case 'init':
      await handleInit(params);
      break;
    case 'configure_policy':
      try { await configurePolicy(params); send({ok:true,result:'policy configured'}); }
      catch (error) {send({ok:false,error:scrubText(error.message)});}
      break;
    case 'viewport':
      if (!page) {send({ok:false,error:'Navigate first'}); break;}
      try {
        const width=Number(params.width), height=Number(params.height);
        if (!Number.isInteger(width) || !Number.isInteger(height) || width<320 || width>3840 || height<240 || height>2160) throw new Error('Viewport outside supported bounds');
        await page.setViewportSize({width,height}); send({ok:true,result:{width,height}});
      } catch (error) {send({ok:false,error:scrubText(error.message)});}
      break;
    case 'console':
      send({ok:true,result:{url:scrubUrl(page?.url() ?? ''), entries:consoleLog}});
      break;
    case 'network':
      send({ok:true,result:{url:scrubUrl(page?.url() ?? ''), entries:networkLog}});
      break;
    case 'research_read': {
      // Separate ephemeral context: no task cookies, redirects or cross-origin assets.
      let isolated;
      try {
        const target = new URL(params.url);
        if (target.protocol !== 'https:' || target.username || target.password || !domainAllowed(target.href)) throw new Error('Research URL not permitted');
        isolated = await browser.newContext({serviceWorkers:'block',acceptDownloads:false});
        await isolated.routeWebSocket('**/*', socket => socket.close());
        await isolated.route('**/*', async route => {
          const req = route.request();
          if (req.method() !== 'GET' || new URL(req.url()).origin !== target.origin || !domainAllowed(req.url())) return route.abort();
          const response = await route.fetch({maxRedirects:0, timeout:10000});
          if (response.status() >= 300 && response.status() < 400) return route.abort();
          await route.fulfill({response});
        });
        const tab = await isolated.newPage();
        const response = await tab.goto(target.href,{waitUntil:'domcontentloaded',timeout:15000});
        if (!response?.ok()) throw new Error('No readable document');
        await tab.waitForFunction(()=>document.body?.innerText.trim().length>180,null,{timeout:4000}).catch(()=>{});
        if (tab.url() !== target.href) throw new Error('Unexpected navigation');
        const text = await tab.evaluate(()=>(document.querySelector('main,article') || document.body).innerText.slice(0,60000));
        send({ok:true,result:{text}});
      } catch(error) {send({ok:false,error:scrubText(error.message)});}
      finally {await isolated?.close().catch(()=>{});}
      break;
    }
    case 'navigate':
      await handleNavigate(params);
      break;
    case 'snapshot':
      await handleSnapshot(params);
      break;
    case 'click':
      await handleClick(params);
      break;
    case 'fill':
      await handleFill(params);
      break;
    case 'wait':
      await handleWait(params);
      break;
    case 'screenshot':
      await handleScreenshot(params);
      break;
    case 'close':
      await handleClose();
      break;
    default:
      send({ ok: false, error: `Unknown command: ${action}` });
  }
}

async function main() {
  const rl = createInterface({ input: process.stdin, output: readlineSink, terminal: false });
  for await (const line of rl) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    await dispatch(trimmed);
  }
  await handleClose();
  process.exit(0);
}

main().catch((e) => {
  send({ ok: false, error: e.message || String(e) });
  process.exit(1);
});
