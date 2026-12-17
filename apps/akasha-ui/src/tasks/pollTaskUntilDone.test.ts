// @vitest-environment jsdom
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import { pollTaskUntilDone, type PollTaskUntilDoneDeps } from "./pollTaskUntilDone";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
afterEach(() => {
  vi.useRealTimers();
  vi.resetAllMocks();
});

it("preserves the parent task and expiry when polling a delegated approval", async () => {
  vi.useFakeTimers();
  const approval = {
    question: "Continuer la tâche ?",
    context: "Limite de tours atteinte",
    choices: ["Continuer (+10 tours)", "Arrêter"],
    request_id: "request-1",
    parent_task_id: "parent",
    expires_at: "2030-01-01T10:00:00Z",
  };
  let waiting = true;
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "get_task_status") return JSON.stringify({ status: waiting ? "waiting_user_input" : "completed" });
    if (command === "get_task_human_input") return waiting ? approval : null;
    return { events: [] };
  });
  const setPendingHumanInput = vi.fn<PollTaskUntilDoneDeps["setPendingHumanInput"]>();
  const setHumanInputModalTaskId = vi.fn();
  const polling = pollTaskUntilDone("child", {
    daemonPort: 3876,
    sessionId: "chat",
    sessionIdRef: { current: "chat" },
    taskIdToSessionIdRef: { current: { child: "chat" } },
    ackTextByTaskRef: { current: {} },
    chatMapByTaskIdRef: { current: {} },
    humanInputAutoOpenedRef: { current: new Set() },
    selectedTaskIdForTodosRef: { current: null },
    fetchTasksEventsRef: { current: vi.fn() },
    chatInputRef: { current: null },
    akashaSessionIdKey: "akasha_session_id",
    normalizeTaskEventsInvokeResponse: () => [],
    extractChatMapVisualFromTaskEvents: () => null,
    extractChatMapVisualFromAssistantText: () => null,
    findLastChatAssistantIndex: () => -1,
    chatMapMessageCacheKey: vi.fn(),
    applyChatStreamProgress: vi.fn(),
    fetchTasksList: vi.fn(),
    enrichUsageWithPricing: () => undefined,
    setRunningTaskChips: vi.fn(),
    setRunningTaskEvents: vi.fn(),
    setTasksEvents: vi.fn(),
    setPendingHumanInput,
    setHumanInputModalTaskId,
    setChatMapByTaskId: vi.fn(),
    setMessages: vi.fn(),
  });

  await vi.advanceTimersToNextTimerAsync();
  expect(setHumanInputModalTaskId).toHaveBeenCalledWith("child");
  expect(setPendingHumanInput).toHaveBeenCalledOnce();
  const [update] = setPendingHumanInput.mock.calls[0]!;
  const pending = typeof update === "function" ? update({}) : update;

  waiting = false;
  await vi.runAllTimersAsync();
  await polling;
  expect(pending.child).toEqual(approval);
});
