// Compare production builds with identical synthetic Tauri history. From apps/akasha-ui:
// CHROMIUM=/optional/path/to/chrome RUNS=8 node scripts/bench-chat.mjs ../before-dist dist
import assert from "node:assert/strict";
import { resolve, sep } from "node:path";
import { chromium } from "playwright";

const builds = process.argv.slice(2);
if (!builds.length) builds.push("dist");
const runs = Number(process.env.RUNS ?? 4);
assert.ok(Number.isInteger(runs) && runs > 0, "RUNS must be a positive integer");
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM || undefined });

function seedChat() {
  const threads = ["Planifier le lancement", "Dossier de presse", "Livraison du prototype"].map((title, i) => ({
    id: "s" + (i + 1), title, createdAt: "2026-01-02T08:10:00Z", updatedAt: "2026-01-02T08:1" + i + ":00Z",
  }));
  localStorage.setItem("akasha_setup_wizard_done", "1");
  localStorage.setItem("akasha_onboarding_dismissed", "1");
  localStorage.setItem("akasha_ui_mode", "simple");
  localStorage.setItem("akasha_locale", "fr");
  localStorage.setItem("akasha_session_id", "s1");
  localStorage.setItem("akasha_chat_threads_v1", JSON.stringify(threads));
  window.__TAURI_INTERNALS__ = {
    invoke: async (cmd, a = {}) => {
      if (cmd === "get_memory_short_term") {
        const session_id = a.sessionId ?? "s1";
        const turns = Array.from({ length: 80 }, (_, i) => ({
          role: i % 2 ? "assistant" : "user",
          content: i % 2
            ? "**Étape " + i + " : vérifier le devis**\n\n- Confirmer les dates avec le client.\n- Joindre le document et actualiser les tarifs.\n\nLe document reste en brouillon."
            : "Donne-moi la prochaine étape pour le projet " + i + ".",
        }));
        return { session_id, turns };
      }
      if (cmd === "check_health") return { ok: true, port: 3876 };
      if (cmd === "get_tasks") return { tasks: [] };
      if (cmd === "get_notes") return { notes: [] };
      if (cmd === "get_sessions") return { sessions: [] };
      if (cmd === "get_pending_human_input") return { pending: [] };
      if (cmd === "daemon_request" || cmd === "daemon_get_text") return { ok: true, status: 200, text: "{}" };
      return {};
    },
    transformCallback: () => 1,
    unregisterCallback: () => {},
  };
  window.EventSource = class extends EventTarget { close() {} };
}

async function measure(dir) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on("pageerror", err => errors.push(err.message));
  // No network access or real daemon, model, credentials or profile.
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    const path = resolve(dir, "." + (url.pathname === "/" ? "/index.html" : url.pathname));
    if (url.origin !== "http://akasha.localhost" || !path.startsWith(resolve(dir) + sep)) return route.abort();
    return route.fulfill({ path }).catch(() => route.abort());
  });
  await page.addInitScript(seedChat);
  try {
    await page.goto("http://akasha.localhost/#/chat");
    const cold = await page.waitForFunction(() =>
      document.querySelectorAll(".message strong").length === 40 && performance.now(),
      undefined, { timeout: 10000 });
    const mountMs = await cold.jsonValue();
    await page.waitForTimeout(500);
    // Alternating controlled values + a synchronous layout read; excludes paint and provider time.
    const inputMs = await page.evaluate(async () => {
      const field = document.querySelector("#chat-input");
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
      const samples = [];
      for (let i = 0; i < 15; i++) {
        await new Promise(resolve => requestAnimationFrame(resolve));
        const start = performance.now();
        setter.call(field, i % 2 ? "" : "Bonjour");
        field.dispatchEvent(new Event("input", { bubbles: true }));
        field.getBoundingClientRect();
        samples.push(performance.now() - start);
        if (document.querySelector(".input-group-append button").disabled !== Boolean(i % 2))
          throw new Error("Send button did not react to input");
      }
      return samples.slice(3);
    });
    assert.deepEqual(errors, []);
    return { dir, mountMs, inputMs };
  } catch (e) {
    console.error(errors.slice(0, 3), (await page.locator("body").innerText()).slice(0, 300));
    throw e;
  } finally {
    await page.close();
  }
}

try {
  console.log("Chromium", browser.version());
  const records = [];
  for (let i = 0; i < runs; i++) {
    for (const dir of i % 2 ? [...builds].reverse() : builds) {
      const row = await measure(dir);
      records.push(row);
      console.log(JSON.stringify(row));
    }
  }
  for (const dir of builds) {
    const rows = records.filter(r => r.dir === dir);
    console.log(JSON.stringify({
      dir,
      cold: describe(rows.map(r => r.mountMs)),
      input: describe(rows.flatMap(r => r.inputMs)),
    }));
  }
} finally {
  await browser.close();
}

function describe(ms) {
  const values = ms.sort((a, b) => a - b);
  const mid = Math.floor(ms.length / 2);
  return {
    count: values.length,
    medianMs: (values[mid] + values[Math.floor((ms.length - 1) / 2)]) / 2,
    p95Ms: values[Math.ceil(values.length * 0.95) - 1],
  };
}
