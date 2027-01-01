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
        onerror?: (event: Event) => void;
        disconnect = (event: Event) => this.onerror?.(event);
        progress = (event: Event) => this.onmessage?.(new MessageEvent("message", {
          data: JSON.stringify({ event_type: "progress_update", payload: {
            task_id: "example", message: (event as CustomEvent).detail,
          } }),
        }));
        delivery = (event: Event) => this.onmessage?.(new MessageEvent("message", {
          data: JSON.stringify({ event_type: "chat_delivery", payload: (event as CustomEvent).detail }),
        }));
        constructor() {
          window.addEventListener("test-token", this.progress);
          window.addEventListener("test-delivery", this.delivery);
          window.addEventListener("test-disconnect", this.disconnect);
        }
        close() {
          window.removeEventListener("test-token", this.progress);
          window.removeEventListener("test-delivery", this.delivery);
          window.removeEventListener("test-disconnect", this.disconnect);
        }
      },
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: { sessionId: string; newSession?: boolean; attachments?: unknown[] }) => {
          if (command === "check_health") return { ok: true, port: 3876 };
          if (command === "get_memory_short_term") {
            if (args.sessionId === "two" || sessionStorage.getItem("test-hold-history") === args.sessionId) {
              await new Promise(resolve =>
                window.addEventListener("release-" + args.sessionId, resolve, { once: true }));
            }
            if (sessionStorage.getItem("test-fail-history-once") === args.sessionId) {
              sessionStorage.removeItem("test-fail-history-once");
              throw new Error("transient history read failure");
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
              })).concat(JSON.parse(sessionStorage.getItem("test-deliveries-" + args.sessionId) ?? "[]")),
            };
          }
          if (command === "send_message_ack") {
            const sent = JSON.parse(sessionStorage.getItem("test-sent") ?? "[]");
            sessionStorage.setItem("test-sent", JSON.stringify([...sent, args.newSession ? "new" : args.sessionId]));
            sessionStorage.setItem("test-last-attachment-payload", JSON.stringify(args.attachments ?? []));
            if (sessionStorage.getItem("test-reject-attachment") && args.attachments?.length) {
              throw "scan.pdf: Ce PDF ne contient pas de texte lisible.";
            }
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

test("scheduled messages reach the open conversation once without replacing its draft", async ({ page }) => {
  const draft = page.locator("#chat-input");
  await draft.fill("Brouillon en cours");
  await page.evaluate(() => {
    for (const session_id of ["three", "one"]) {
      const delivery_id = crypto.randomUUID();
      const content = session_id === "one" ? "Rappel du matin" : "Autre conversation privée";
      sessionStorage.setItem("test-deliveries-" + session_id, JSON.stringify([
        { role: "assistant", delivery_id, content },
      ]));
      for (let i = 0; i < 2; i++) {
        window.dispatchEvent(new CustomEvent("test-delivery", { detail: { session_id, delivery_id } }));
      }
    }
  });
  const messages = page.locator(".message");
  await expect(messages.last()).toContainText("Rappel du matin");
  await expect(messages.filter({ hasText: "Rappel du matin" })).toHaveCount(1);
  await expect(messages.filter({ hasText: "Autre conversation privée" })).toHaveCount(0);
  await expect(draft).toHaveValue("Brouillon en cours");
});

test("scheduled messages survive one failed read and an interrupted event stream", async ({ page }) => {
  const draft = page.locator("#chat-input");
  await draft.fill("À conserver");
  await page.evaluate(() => {
    const delivery_id = crypto.randomUUID();
    sessionStorage.setItem("test-fail-history-once", "one");
    sessionStorage.setItem("test-deliveries-one", JSON.stringify([
      { role: "assistant", delivery_id, content: "Premier rappel" },
    ]));
    window.dispatchEvent(new CustomEvent("test-delivery", { detail: { session_id: "one", delivery_id } }));
  });
  const messages = page.locator(".message");
  await expect(messages.last()).toContainText("Premier rappel", { timeout: 10000 });
  await page.evaluate(() => {
    window.dispatchEvent(new Event("test-disconnect"));
    const turns = JSON.parse(sessionStorage.getItem("test-deliveries-one")!);
    turns.push({ role: "assistant", delivery_id: crypto.randomUUID(), content: "Pendant la coupure" });
    sessionStorage.setItem("test-deliveries-one", JSON.stringify(turns));
  });
  await expect(messages.last()).toContainText("Pendant la coupure", { timeout: 13500 });
  await expect(messages.filter({ hasText: "Premier rappel" })).toHaveCount(1);
  await expect(messages.filter({ hasText: "Pendant la coupure" })).toHaveCount(1);
  await expect(draft).toHaveValue("À conserver");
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

test("a long conversation scrolls inside the message list without pushing the composer away", async ({ page }) => {
  await page.setViewportSize({ width: 1340, height: 840 });
  await page.locator(".chat-message-document-btn").last().click();
  await expect(page.locator(".fusion-document")).toBeVisible();
  for (const [width, height] of [[1340, 840], [800, 600], [400, 400]]) {
    await page.setViewportSize({ width, height });
    await page.locator(".fusion-talk-tab").click();
    await expect(page.locator("#chat-input")).toBeInViewport();
    await expect(page.locator(".remote-privacy summary")).toBeInViewport({ ratio: 1 });
    expect(await page.locator(".chat-area").evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
    await expect.poll(() => page.locator(".fusion-chat").evaluate(el => el.scrollHeight - el.clientHeight))
      .toBeLessThanOrEqual(1);
  }
});

test("Fusion keeps edits with their conversation and prompts before replacing them", async ({ page }) => {
  const draft = page.locator(".fusion-document");
  const answer = page.locator(".chat-message-document-btn").last();
  await answer.click();
  await expect(draft).toContainText("one-39");
  await draft.getByRole("button", { name: "Modifier" }).click();
  const editor = page.locator(".fusion-document-editor");
  await editor.locator("textarea").fill("# Mon brouillon\n\n## 00:00 · Introduction\nUne idée.");
  await editor.getByRole("button", { name: "Appliquer" }).click();
  await expect(draft.locator(".chapter-heading span")).toHaveText("00:00");
  await answer.click();
  const proposal = page.locator(".fusion-dialog");
  await expect(proposal).toContainText("one-39");
  await page.keyboard.press("Escape");
  await expect(draft).not.toContainText("one-39");
  await answer.click();
  await proposal.getByRole("button", { name: "Ajouter à la fin" }).click();
  await expect(draft).toContainText("Une idée.");
  await expect(draft).toContainText("one-39");
  await draft.getByRole("button", { name: "Annuler la dernière modification" }).click();
  await expect(draft).not.toContainText("one-39");

  await draft.getByRole("button", { name: "Joindre à la discussion" }).click();
  await expect(page.getByText("Contexte note : Mon brouillon")).toBeVisible();
  const picker = page.locator(".chat-thread-picker");
  await picker.selectOption("three");
  await expect(page.getByText(/^Contexte note :/)).toHaveCount(0);
  await expect(draft).toHaveCount(0);
  await expect(page.locator(".message strong").last()).toHaveText("three-39");
  await answer.click();
  await expect(draft).toContainText("three-39");
  await picker.selectOption("one");
  await expect(draft).toContainText("Une idée.");
  await expect(draft).not.toContainText("three-39");
  await draft.getByRole("button", { name: "Fermer le document" }).click();
  await page.locator(".fusion-open").click();
  await expect(draft).toContainText("Mon brouillon");
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("Mon brouillon");
});

test("Fusion saves a copy without writing to the original open note", async ({ page }) => {
  await page.evaluate(() => {
    const bridge = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown> }
    }).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    const original = { id: "original", title: "Plan", content: "# Idée de départ", created_at: "", updated_at: "" };
    bridge.invoke = async (cmd, args) => {
      if (cmd === "get_notes") return { notes: [original] };
      if (cmd === "get_note") return original;
      if (cmd === "update_note") sessionStorage.setItem("updated", JSON.stringify(args));
      if (cmd === "create_note") {
        sessionStorage.setItem("created", JSON.stringify(args));
        return { ...original, ...args, id: "copy" };
      }
      return invoke(cmd, args);
    };
  });
  await page.locator("#tab-notes").click();
  await page.locator(".notes-agent-actions button").first().click();
  const draft = page.locator(".fusion-document");
  await expect(draft).toContainText("Idée de départ");
  await draft.getByRole("button", { name: "Modifier" }).click();
  await draft.locator("textarea").fill("# Version révisée");
  await draft.getByRole("button", { name: "Appliquer" }).click();
  await draft.getByRole("button", { name: "Enregistrer une copie dans Notes" }).click();
  const save = page.locator(".fusion-dialog");
  await save.locator("input").fill("Plan révisé");
  expect(await page.evaluate(() => sessionStorage.getItem("created"))).toBeNull();
  await save.getByRole("button", { name: "Enregistrer la copie" }).click();
  await expect(save).toHaveCount(0);
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("created")!)))
    .toMatchObject({ title: "Plan révisé", content: "# Version révisée" });
  await page.locator("#tab-notes").click();
  await expect(page.locator(".notes-tab-btn")).toHaveText(["Plan révisé", "Plan"]);
  await expect(page.locator(".notes-title-input")).toHaveValue("Plan");
  expect(await page.evaluate(() => sessionStorage.getItem("updated"))).toBeNull();
});

test("Fusion navigation on a small screen preserves the composer and desktop preferences", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  const input = page.locator("#chat-input");
  await input.fill("Question en cours");
  await page.locator(".chat-message-document-btn").last().click();
  await expect(page.locator(".fusion-document")).toBeVisible();
  await expect(input).not.toBeVisible();
  await page.locator(".fusion-tabs").getByRole("button", { name: "Mission" }).click();
  await expect(page.locator(".fusion-mission-detail")).toBeVisible();
  await page.locator(".fusion-talk-tab").click();
  await expect(input).toHaveValue("Question en cours");
  await page.keyboard.press("Control+k");
  const search = page.locator(".sidebar-right input[type=search]");
  await expect(search).toBeFocused();
  await search.fill("three");
  await page.locator(".sidebar-right-task-card-inner").click();
  await expect(search).toHaveCount(0);
  await expect(page.locator(".chat-thread-picker")).toHaveValue("three");
  expect(await page.evaluate(() => localStorage.getItem("akasha_task_sidebar_open"))).toBeNull();
  await expect(input).toBeEditable();
  expect(await page.locator(".fusion-stage").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("Fusion keeps Markdown headings intact and follows only the selected session's mission", async ({ page }) => {
  const tasks = [
    { id: "other", session_id: "three", status: "completed", label: "Autre projet" },
    { id: "root", session_id: "one", status: "completed", label: "Finaliser le plan" },
  ];
  const detail = { status: "completed", todos: [
    { title: "Relire les notes", status: "done" }, { title: "Vérifier la durée", status: "completed" },
  ] };
  // The E2E build reads missions over HTTP, the desktop build uses Tauri IPC.
  await page.route("**/__e2e_daemon/api/tasks", route => route.fulfill({ json: { tasks } }));
  await page.route("**/__e2e_daemon/api/tasks/root", route => route.fulfill({ json: detail }));
  await page.addInitScript(({ tasks, detail }) => {
    const bridge = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown> }
    }).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (cmd, args) => {
      if (cmd === "get_tasks") return { tasks };
      if (cmd === "get_task_status" && args.taskId === "root") return JSON.stringify(detail);
      if (cmd === "get_memory_short_term") return { session_id: args.sessionId, turns: [
        { role: "assistant", content: "## 05:00 · Entretien\n\nUne question" },
      ] };
      return invoke(cmd, args);
    };
  }, { tasks, detail });
  await page.reload();
  await expect(page.locator(".message h2")).toHaveText("05:00 · Entretien");
  await page.locator(".chat-message-document-btn").click();
  await expect(page.locator(".chapter-heading span")).toHaveText("05:00");
  await expect(page.locator(".fusion-talk-tab")).toHaveAttribute("aria-pressed", "true");
  await page.locator(".fusion-tabs").getByRole("button", { name: "Mission" }).click();
  const mission = page.locator(".fusion-mission-detail");
  await expect(mission).toContainText("Finaliser le plan");
  await expect(mission).not.toContainText("Autre projet");
  await expect(mission).toContainText("2 / 2");
  await expect(mission.locator("li")).toHaveCount(2);
  await page.locator(".fusion-expand").click();
  await expect(page.locator(".fusion-document")).toHaveCount(0);
  await page.setViewportSize({ width: 425, height: 750 });
  await page.locator(".fusion-doc-tab").click();
  await expect(page.locator(".fusion-document")).toContainText("Entretien");
  await expect(mission).toBeHidden();
});

test("uploads send file bytes and a rejected upload preserves a retryable draft", async ({ page }) => {
  const file = page.locator('input[accept="image/*,.txt,.md,.pdf,.csv"]');
  const composer = page.locator("#chat-input");
  const send = page.getByRole("button", { name: "Envoyer le message" });
  await page.evaluate(() => sessionStorage.setItem("test-reject-attachment", "1"));
  await file.setInputFiles({ name: "scan.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.4") });
  await composer.fill("Donne la référence exacte du document joint.");
  await send.click();
  await expect(page.getByRole("alert").filter({ hasText: "pas de texte lisible" })).toBeVisible();
  await expect(composer).toHaveValue("Donne la référence exacte du document joint.");
  await expect(page.locator(".message").filter({ hasText: "Donne la référence exacte" })).toHaveCount(0);
  await page.getByRole("button", { name: "Retirer scan.pdf" }).click();
  const sentinel = "Référence de contrôle : NEIGE-TXT-1829.";
  await page.evaluate(() => sessionStorage.removeItem("test-reject-attachment"));
  await file.evaluate((el, text) => {
    // setInputFiles('*.txt') infers text/plain in Chromium, even with an empty
    // fixture MIME. Supply an actual untyped File to exercise the fallback.
    const data = new DataTransfer();
    data.items.add(new File([text], "preuve.txt"));
    (el as HTMLInputElement).files = data.files;
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }, sentinel);
  await send.click();
  await expect(page.locator(".message").last()).toContainText("Accepted");
  const payload = await page.evaluate(() => JSON.parse(sessionStorage.getItem("test-last-attachment-payload")!));
  expect(payload).toEqual([{ name: "preuve.txt", type: "document",
    mime_type: "application/octet-stream", content_base64: Buffer.from(sentinel).toString("base64") }]);
  await expect(page.locator(".chat-attachment-chip")).toHaveCount(0);
});

test("pending and late file reads cannot cross chat threads", async ({ page }) => {
  const file = page.locator('input[accept="image/*,.txt,.md,.pdf,.csv"]');
  const picker = page.locator(".chat-thread-picker");
  const selected = { name: "private.txt", mimeType: "text/plain", buffer: Buffer.from("AMBRE-9012") };
  await file.setInputFiles(selected);
  await expect(page.locator(".chat-attachment-chip")).toContainText("private.txt");
  await page.evaluate(() => {
    const original = FileReader.prototype.readAsDataURL;
    FileReader.prototype.readAsDataURL = function (blob) {
      window.addEventListener("release-file", () => original.call(this, blob), { once: true });
    };
  });
  await file.setInputFiles({ ...selected, name: "late.txt" });
  await picker.selectOption("three");
  await expect(page.locator(".message strong").last()).toHaveText("three-39");
  await page.evaluate(() => window.dispatchEvent(new Event("release-file")));
  const input = page.locator("#chat-input");
  await input.fill("Message sans pièce jointe");
  await page.getByRole("button", { name: "Envoyer le message" }).click();
  await expect(page.locator(".message").last()).toContainText("Accepted");
  await expect(page.locator(".chat-attachment-chip")).toHaveCount(0);
  expect(await page.evaluate(() => sessionStorage.getItem("test-last-attachment-payload"))).toBe("[]");
});

test("unsupported local inputs report an error without uploading bytes", async ({ page }) => {
  const file = page.locator('input[accept="image/*,.txt,.md,.pdf,.csv"]');
  await file.setInputFiles({ name: "document.docx", mimeType: "application/octet-stream", buffer: Buffer.from("not uploaded") });
  await expect(page.getByRole("alert").filter({ hasText: "Format de pièce jointe non pris en charge" })).toBeVisible();
  await expect(page.locator(".chat-attachment-chip")).toHaveCount(0);
  expect(await page.evaluate(() => sessionStorage.getItem("test-sent"))).toBeNull();
});
