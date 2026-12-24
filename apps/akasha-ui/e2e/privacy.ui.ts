import { expect, test } from "@playwright/test";

// UI-only regression. HTTP/SQLCipher/native-credential evidence is supplied by
// the Rust suites; these responses are deliberately controlled fixtures.
for (const scenario of [1440, 900, "late greeting", "late acknowledgement"] as const) test(`remote choice and revocation: ${scenario}`, async ({ page }) => {
  const width = typeof scenario === "number" ? scenario : 1440;
  await page.setViewportSize({ width, height: 1000 });
  await page.addInitScript(() => {
    localStorage.clear();
    for (const [key, value] of Object.entries({ akasha_setup_wizard_done: "1", akasha_onboarding_dismissed: "1", akasha_locale: "fr", akasha_chat_composer_mode: "ask" })) localStorage.setItem(key, value);
    Object.assign(window, { __TAURI_INTERNALS__: {
      invoke: async (command: string, args: unknown) => {
        const response = await fetch("/__privacy_ipc", { method: "POST", body: JSON.stringify({ command, args }) });
        const result = await response.json();
        if (command === "get_first_message") {
          requestAnimationFrame(() => requestAnimationFrame(() => document.body.dataset.greeted = "true"));
        }
        return result;
      }, transformCallback: () => 1, unregisterCallback: () => {},
    } });
  });
  const service = { name: "Exemple de test", endpoint: "https://model.example/v1", local: false, recipient: "model:test", data_classes: ["message", "history", "memory", "documents", "tool_results"] };
  let revoked = false;
  const sends: unknown[] = [];
  let release!: () => void;
  const delayed = new Promise<void>(resolve => { release = resolve; });
  let greetingStarted = false;
  const search = { ...service, name: "Recherche", recipient: "search:test", data_classes: ["web_query"] };
  const privacy = () => ({ services: [service], search_services: [search], memory: { state: "encrypted", encrypted_at_rest: true }, grants: [{ ...service, scope: "task:12345678", expires_at: "2099-01-01T00:00:00Z", revoked }] });
  await page.route("**/__privacy_ipc", async (route) => {
    const { command, args = {} } = route.request().postDataJSON();
    let value: unknown = {};
    if (command === "check_health") value = { ok: true, port: 3876 };
    if (command === "get_memory_short_term" && typeof scenario === "string") {
      value = { session_id: args.sessionId || "restored", turns: [] };
    }
    if (command === "get_first_message" && scenario === "late greeting") {
      greetingStarted = true;
      await delayed;
      value = { session_id: "daily", message: "Bonjour" };
    }
    if (command === "daemon_get_text") value = { ok: true, status: 200, text: JSON.stringify(args.path === "/api/privacy" ? privacy() : { items: [] }) };
    if (command === "daemon_request") { expect(JSON.parse(args.body)).toEqual({ scope: "task:12345678", recipient: "model:test" }); revoked = true; value = { ok: true, status: 200, text: '{"revoked":true}' }; }
    if (command === "send_message_ack") {
      sends.push(args.remoteConsents);
      if (scenario === "late acknowledgement" && args.newSession) await delayed;
      value = { ack: true, task_id: "", session_id: args.sessionId || "chat-test", message: "Reçu" };
    }
    if (["get_tasks", "get_sessions", "get_notes"].includes(command)) value = { tasks: [], sessions: [], notes: [] };
    if (command === "get_pending_human_input") value = { pending: [] };
    await route.fulfill({ json: value });
  });
  await page.goto("/");
  const details = page.locator("details.remote-privacy");
  await details.locator("summary").click();
  const model = details.getByRole("checkbox", { name: /Modèle distant/ });
  const web = details.getByRole("checkbox", { name: /Recherche Web/ });
  const send = async () => {
    const count = sends.length + 1;
    await page.getByPlaceholder("Votre message…").fill(`Explique la demande ${count}`);
    await page.getByRole("button", { name: "Envoyer le message", exact: true }).click();
    await expect.poll(() => sends.length).toBe(count);
    await expect(model).toBeEnabled();
  };
  const threads = page.locator(".chat-thread-picker");
  const grant = { recipient: service.recipient, data_classes: service.data_classes };
  if (scenario === "late greeting") {
    await expect.poll(() => greetingStarted).toBe(true);
    await model.check();
    release();
    await expect(page.locator("body")).toHaveAttribute("data-greeted", "true");
    await expect(threads).toHaveValue("restored");
    await expect(model).toBeChecked();
    await send();
    expect(sends).toEqual([[grant]]);
    return;
  }
  if (scenario === "late acknowledgement") {
    await expect(threads).toHaveValue("restored");
    await page.getByPlaceholder("Votre message…").fill("/newsession");
    await page.getByRole("button", { name: "Envoyer le message", exact: true }).click();
    await expect(threads).toHaveValue("");
    await model.check();
    await page.getByPlaceholder("Votre message…").fill("Premier message");
    await page.getByRole("button", { name: "Envoyer le message", exact: true }).click();
    await expect.poll(() => sends.length).toBe(1);
    await threads.selectOption("restored");
    release();
    await expect(model).toBeEnabled();
    await expect(threads).toHaveValue("restored");
    await expect(model).not.toBeChecked();
    await send();
    await threads.selectOption("chat-test");
    await expect(model).toBeChecked();
    await send();
    expect(sends).toEqual([[grant], [], [grant]]);
    return;
  }
  await model.check();
  await web.check();
  await send();
  await expect(model).toBeChecked();
  await expect(web).not.toBeChecked();
  await send();
  await model.uncheck();
  await send();
  await send();
  expect(sends).toEqual([[grant, { recipient: search.recipient, data_classes: search.data_classes }], [grant], [], []]);
  await model.check();
  const original = await threads.inputValue();
  await page.locator(".fusion-new").click();
  await expect(model).not.toBeChecked();
  await threads.selectOption(original);
  await expect(model).toBeChecked();
  await page.locator(".permissions-bell-trigger").click();
  await expect(page.getByText("Mémoire long terme chiffrée.", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Révoquer", exact: true }).click();
  await expect(page.getByText("Aucune autorisation active.", { exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: `test-results/privacy-${width}.png`, fullPage: true });
});
