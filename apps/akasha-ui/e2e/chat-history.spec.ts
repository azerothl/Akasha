import { expect, test } from "@playwright/test";

// No daemon or provider: the production React tree gets an isolated IPC and SSE fixture.
test.beforeEach(async ({ page }) => {
  await page.route("**/*", route => {
    const { hostname } = new URL(route.request().url());
    return hostname === "127.0.0.1" || hostname === "localhost" ? route.continue() : route.abort();
  });
  await page.addInitScript(() => {
    localStorage.setItem("akasha_setup_wizard_done", "1");
    localStorage.setItem("akasha_onboarding_dismissed", "1");
    localStorage.setItem("akasha_locale", "fr");
    localStorage.setItem("akasha_session_id", "one");
    localStorage.setItem("akasha_chat_threads_v1", JSON.stringify(["one", "two", "three"].map(id => ({
      id, title: "Conversation " + id, updatedAt: "2026-01-02T08:13:00Z", createdAt: "2026-01-02T08:13:00Z",
    }))));
    Object.assign(window, {
      EventSource: class {
        onmessage?: (event: MessageEvent) => void;
        progress = (event: Event) => this.onmessage?.(new MessageEvent("message", {
          data: JSON.stringify({ event_type: "progress_update", payload: {
            task_id: "example", message: (event as CustomEvent).detail,
          } }),
        }));
        constructor() { window.addEventListener("test-token", this.progress); }
        close() { window.removeEventListener("test-token", this.progress); }
      },
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: { sessionId: string; newSession?: boolean }) => {
          if (command === "check_health") return { ok: true, port: 3876 };
          if (command === "get_memory_short_term") {
            if (args.sessionId === "two" || sessionStorage.getItem("test-hold-history") === args.sessionId) {
              await new Promise(resolve =>
                window.addEventListener("release-" + args.sessionId, resolve, { once: true }));
            }
            if (sessionStorage.getItem("test-fail-history") === args.sessionId) throw new Error("offline");
            if (sessionStorage.getItem("test-old-choice")) {
              return { session_id: args.sessionId, turns: [
                { role: "assistant", content: 'TOOL: ask_user\n{"question":"Continuer ?","choices":["Oui","Non"]}' },
                { role: "user", content: "**one-39**" },
              ] };
            }
            return {
              session_id: args.sessionId,
              turns: Array.from({ length: 40 }, (_, i) => ({
                role: i % 2 ? "assistant" : "user", content: "**" + args.sessionId + "-" + i + "**\n\nExample",
              })),
            };
          }
          if (command === "send_message_ack") {
            const sent = JSON.parse(sessionStorage.getItem("test-sent") ?? "[]");
            sessionStorage.setItem("test-sent", JSON.stringify([...sent, args.newSession ? "new" : args.sessionId]));
            if (sessionStorage.getItem("test-hold-ack")) await new Promise(resolve =>
              window.addEventListener("release-ack", resolve, { once: true }));
            const message = sessionStorage.getItem("test-approval")
              ? 'TOOL: ask_user\n{"question":"Continuer ?","choices":["Oui","Non"]}' : "Accepted";
            return { session_id: args.sessionId, task_id: "example", message };
          }
          if (command === "get_task_status") return JSON.stringify({ status: "running" });
          if (command === "get_tasks") return { tasks: [] };
          if (command === "get_notes") return { notes: [] };
          if (command === "get_sessions") return { sessions: [] };
          if (command === "get_pending_human_input") {
            const changed = !!sessionStorage.getItem("test-reply");
            return { pending: sessionStorage.getItem("test-approval") ? [
              { task_id: "unrelated", request_id: "unrelated-id", question: "Continuer ?", choices: ["Oui", "Non"] },
              { task_id: "example", request_id: changed ? "second" : "first",
                question: changed ? "Autre décision ?" : "Continuer ?", choices: ["Oui", "Non"] },
            ] : [] };
          }
          if (command === "post_task_human_reply") {
            sessionStorage.setItem("test-reply", JSON.stringify(args));
            throw new Error("409 stale_approval_request");
          }
          return {};
        },
        transformCallback: () => 1,
        unregisterCallback: () => {},
      },
    });
  });
  await page.route("**/__e2e_daemon/**", route => route.fulfill({ json: { status: "ok", tasks: [] } }));
  await page.goto("/");
  await expect(page.locator(".message strong").last()).toHaveText("one-39");
});

for (const width of [1440, 390, 320]) {
  test("chat " + width + "px: follow only when at the end and switch sessions safely", async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    const area = page.locator(".chat-area");
    const distance = () => area.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
    const jump = page.getByRole("button", { name: "Dernier message" });
    const picker = page.locator(".chat-thread-picker");
    await expect.poll(distance).toBeLessThan(2);
    await expect(picker).toBeVisible();
    await expect(jump).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    const send = page.getByRole("button", { name: "Envoyer le message" });
    await page.locator("#chat-input").fill("Premier message");
    await send.click();
    await expect(page.locator(".message").last()).toContainText("Accepted");
    const progress = (message: string) => page.evaluate(detail =>
      window.dispatchEvent(new CustomEvent("test-token", { detail })), message);
    await progress("Premier fragment");
    const current = page.locator(".message-streaming");
    await expect(current).toContainText("Premier fragment");
    await expect.poll(distance).toBeLessThan(2);
    await area.evaluate(el => { el.scrollTop = 500; });
    await expect(jump).toBeVisible();
    await progress("Premier fragment\n\n" + "suite\n\n".repeat(12) + "dernier fragment");
    await expect(current).toContainText("dernier fragment");
    expect(await area.evaluate(el => el.scrollTop)).toBe(500);
    await jump.focus();
    await page.keyboard.press("Enter");
    await expect.poll(distance).toBeLessThan(2);
    await expect(area).toBeFocused();
    await expect(jump).toHaveCount(0);

    await area.evaluate(el => { el.scrollTop = 100; });
    await expect(jump).toBeVisible();
    await picker.selectOption("two");
    await expect(page.locator(".message")).toHaveCount(0);
    await picker.selectOption("three");
    await expect(page.locator(".message strong").last()).toHaveText("three-39");
    await page.evaluate(async () => {
      window.dispatchEvent(new Event("release-two"));
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    await expect(page.locator(".message strong").last()).toHaveText("three-39");
    await expect.poll(distance).toBeLessThan(2);
    await expect(jump).toHaveCount(0);
    await page.locator(".chat-thread-new").click();
    await expect(page.locator(".message")).toHaveCount(0);
    await expect(page.locator("#chat-input")).toBeFocused();
  });
}

test("a late acknowledgement stays in the original conversation", async ({ page }) => {
  await page.evaluate(() => sessionStorage.setItem("test-hold-ack", "1"));
  await page.locator("#chat-input").fill("Premier message");
  await page.getByRole("button", { name: "Envoyer le message" }).click();
  await expect(page.locator("#chat-input")).toBeDisabled();
  const picker = page.locator(".chat-thread-picker");
  await picker.selectOption("three");
  await expect(page.locator(".message strong").last()).toHaveText("three-39");
  await page.evaluate(() => window.dispatchEvent(new Event("release-ack")));
  await expect(page.locator("#chat-input")).toBeEnabled();
  await expect(picker).toHaveValue("three");
  await expect(page.locator(".message").last()).toContainText("three-39");
  await expect(page.getByText("Accepted")).toHaveCount(0);
});

test("a late slash command result stays out of the selected conversation", async ({ page }) => {
  await page.evaluate(() => sessionStorage.setItem("test-hold-ack", "1"));
  const input = page.locator("#chat-input");
  await input.fill('/task create "Vérifier le brouillon"');
  await page.getByRole("button", { name: "Envoyer le message" }).click();
  await expect(input).toBeDisabled();
  await page.locator(".chat-thread-picker").selectOption("three");
  await expect(page.locator(".message strong").last()).toHaveText("three-39");
  await page.evaluate(() => window.dispatchEvent(new Event("release-ack")));
  await expect(input).toBeEnabled();
  await expect(page.locator(".message")).toHaveCount(40);
  await expect(page.getByText(/Accepted/)).toHaveCount(0);
});

for (const timing of ["away", "loading", "restored"]) {
  test("a delayed slash result returns once to its original thread, completion while " + timing, async ({ page }) => {
    const input = page.locator("#chat-input");
    const picker = page.locator(".chat-thread-picker");
    await page.evaluate(() => sessionStorage.setItem("test-hold-ack", "1"));
    await input.fill('/task create "Vérifier le brouillon"');
    await input.press("Enter");
    await expect(input).toBeDisabled();
    await picker.selectOption("three");
    await expect(page.locator(".message strong").last()).toHaveText("three-39");
    if (timing === "loading") {
      await page.evaluate(() => sessionStorage.setItem("test-hold-history", "one"));
    }
    if (timing !== "away") {
      await picker.selectOption("one");
      if (timing === "restored") await expect(page.locator(".message strong").last()).toHaveText("one-39");
    }
    await page.evaluate(() => window.dispatchEvent(new Event("release-ack")));
    await expect(input).toBeEnabled();
    if (timing === "away") {
      await expect(page.getByText(/Accepted/)).toHaveCount(0);
      await picker.selectOption("one");
    } else if (timing === "loading") {
      await expect(page.getByText(/Accepted/)).toHaveCount(0);
      await page.evaluate(() => {
        sessionStorage.removeItem("test-hold-history");
        window.dispatchEvent(new Event("release-one"));
      });
    }
    await expect(page.locator(".message strong").last()).toHaveText("one-39");
    await expect(page.locator(".message").last()).toContainText("Accepted");
    await expect(page.getByText(/Accepted/)).toHaveCount(1);
    await picker.selectOption("three");
    await expect(page.locator(".message strong").last()).toHaveText("three-39");
    await picker.selectOption("one");
    await expect(page.locator(".message strong").last()).toHaveText("one-39");
    await expect(page.getByText(/Accepted/)).toHaveCount(0);
  });
}

test("selecting a conversation supersedes a pending /newsession", async ({ page }) => {
  const input = page.locator("#chat-input");
  await input.fill("/newsession");
  await input.press("Enter");
  await expect(page.locator(".message").last()).toContainText("Nouvelle session");
  await page.locator(".chat-thread-picker").selectOption("three");
  await expect(page.locator(".message strong").last()).toHaveText("three-39");
  await input.fill("Rester dans ce fil");
  await input.press("Enter");
  await expect(page.locator(".message").last()).toContainText("Accepted");
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("test-sent")!))).toEqual(["three"]);
});

test("an old question in the same session cannot answer a new task", async ({ page }) => {
  await page.evaluate(() => {
    localStorage.setItem("akasha_task_sessions_v1", JSON.stringify({ example: "one" }));
    sessionStorage.setItem("test-old-choice", "1");
    sessionStorage.setItem("test-approval", "1");
  });
  await page.reload();
  await expect(page.locator(".global-human-input-banner")).toBeVisible();
  const card = page.locator(".message-ask-user-card");
  await expect(card).toBeVisible();
  await expect(card.getByRole("button")).toHaveCount(0);
});

test("a chat choice binds to the displayed task, never to the first pending item", async ({ page }) => {
  await page.evaluate(() => sessionStorage.setItem("test-approval", "1"));
  await page.reload();
  await expect(page.locator(".message strong").last()).toHaveText("one-39");
  await page.locator("#chat-input").fill("Préparer une proposition");
  await page.getByRole("button", { name: "Envoyer le message" }).click();
  const card = page.locator(".message-ask-user-card");
  await card.getByRole("button", { name: "Non" }).click();
  await expect(card.getByRole("button")).toHaveCount(0);
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("test-reply")!))).toMatchObject({
    taskId: "example", requestId: "first", response: "Non",
  });
  await expect(page.locator(".global-human-input-banner")).toBeVisible();
});

for (const session of ["one", "two"]) {
  test("draft survives a delayed " + (session === "one" ? "initial" : "selected") + " history", async ({ page }) => {
    if (session === "one") {
      await page.evaluate(() => sessionStorage.setItem("test-hold-history", "one"));
      await page.reload();
    } else {
      await page.locator(".chat-thread-picker").selectOption(session);
    }
    const input = page.locator("#chat-input");
    const send = page.getByRole("button", { name: "Envoyer le message" });
    const draft = "Un nouveau message";
    await input.fill(draft);
    await expect(send).toBeDisabled();
    await input.press("Enter");
    await input.press("Alt+Enter");
    await expect(input).toHaveValue(draft);
    expect(await page.evaluate(() => sessionStorage.getItem("test-sent"))).toBeNull();

    await page.evaluate(id => window.dispatchEvent(new Event("release-" + id)), session);
    const turns = Array.from({ length: 40 }, (_, i) => session + "-" + i);
    await expect(page.locator(".message strong")).toHaveText(turns);
    await expect(input).toHaveValue(draft);
    await expect(send).toBeEnabled();
    await send.click();
    const rows = page.locator(".message");
    await expect(rows).toHaveCount(42);
    await expect(page.locator(".message strong")).toHaveText(turns);
    await expect(rows.nth(40)).toContainText(draft);
    await expect(rows.nth(41)).toContainText("Accepted");
    expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("test-sent")!))).toEqual([session]);
  });
}

test("a stale read cannot enable send while another history is pending; errors release it", async ({ page }) => {
  await page.evaluate(() => {
    sessionStorage.setItem("test-hold-history", "three");
    sessionStorage.setItem("test-fail-history", "three");
  });
  const picker = page.locator(".chat-thread-picker");
  await picker.selectOption("two");
  await picker.selectOption("three");
  const input = page.locator("#chat-input");
  await input.fill("Brouillon");
  await page.evaluate(async () => {
    window.dispatchEvent(new Event("release-two"));
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  const send = page.getByRole("button", { name: "Envoyer le message" });
  await expect(send).toBeDisabled();
  await page.evaluate(() => window.dispatchEvent(new Event("release-three")));
  await expect(input).toHaveValue("Brouillon");
  await expect(send).toBeEnabled();
  await expect(page.locator(".message")).toHaveCount(0);
});

test("creating a conversation does not wait for a previous history", async ({ page }) => {
  await page.locator(".chat-thread-picker").selectOption("two");
  await page.locator(".chat-thread-new").click();
  await page.locator("#chat-input").fill("Nouveau fil");
  await expect(page.getByRole("button", { name: "Envoyer le message" })).toBeEnabled();
});
