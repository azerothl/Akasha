// @vitest-environment jsdom
import { useState } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import { DAEMON_PORT } from "../daemonPort";
import { useChatDeliveries, type ChatHistory } from "./useChatDeliveries";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.resetAllMocks();
});

async function advance(ms: number) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
}

type Row = { text: string; deliveryId?: string; streaming?: boolean };
function historyRows(_sid: string, turns: NonNullable<ChatHistory["turns"]>): Row[] {
  return turns.map(turn => ({ text: turn.content, deliveryId: turn.delivery_id }));
}

const initialProps = { sessionId: "A" as string | null, incognito: false, historyLoading: false };
const notice = { session_id: "A", delivery_id: "one" };
const turn = { role: "assistant", content: "Rappel", delivery_id: "one" };
function setup(historyLoading = false, sessionId: string | null = "A") {
  return renderHook(props => {
    const [messages, setMessages] = useState<Row[]>([{ text: "local", streaming: true }]);
    const deliveries = useChatDeliveries({ ...props, messages, historyRows, setMessages });
    return { messages, setMessages, ...deliveries };
  }, { initialProps: { ...initialProps, historyLoading, sessionId } });
}

it("reads only the active non-private session and ignores untrusted content on the broadcast", async () => {
  const { result, rerender } = setup();
  const receive = result.current.receive;
  act(() => {
    receive({ ...notice, session_id: "B" });
    receive({ session_id: "A", content: "forged" });
    receive({ ...notice, delivery_id: " " });
  });
  rerender({ ...initialProps, incognito: true });
  act(() => {
    receive(notice);
    result.current.reconcile();
  });
  expect(invoke).not.toHaveBeenCalled();
  rerender(initialProps);
  expect(invoke).not.toHaveBeenCalled();
  vi.mocked(invoke).mockResolvedValueOnce({ session_id: "A", turns: [
    { ...turn, role: "user" }, { ...turn, delivery_id: "other" }, turn, turn,
  ] });
  await act(async () => receive({ ...notice, content: "forged" }));
  expect(invoke).toHaveBeenCalledWith("get_memory_short_term", { sessionId: "A", port: DAEMON_PORT });
  expect(result.current.messages).toEqual([
    { text: "local", streaming: true }, { text: "Rappel", deliveryId: "one" },
  ]);
});

it("waits for hydration and merges by delivery ID even for identical reminders and replays", async () => {
  const { result, rerender } = setup(true);
  const history = { session_id: "A", turns: [turn, { ...turn, delivery_id: "two" }] };
  vi.mocked(invoke).mockResolvedValue(history);
  act(() => {
    result.current.receive(notice);
    result.current.receive({ ...notice, delivery_id: "two" });
    result.current.setMessages(historyRows("A", [turn]));
  });
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => rerender(initialProps));
  await act(async () => result.current.receive(notice));
  expect(result.current.messages).toEqual(historyRows("A", history.turns));
});

it.each([{ sessionId: "B" }, { incognito: true }])(
  "discards a late reply even after returning from %o", async change => {
    let resolve!: (history: ChatHistory) => void;
    vi.mocked(invoke).mockReturnValueOnce(new Promise<ChatHistory>(done => { resolve = done; }));
    const { result, rerender } = setup();
    act(() => result.current.receive(notice));
    rerender({ ...initialProps, ...change });
    rerender(initialProps);
    await act(async () => resolve({ session_id: "A", turns: [turn] }));
    expect(result.current.messages).toEqual([{ text: "local", streaming: true }]);
  },
);

it("keeps local edits and retries errors, mismatched sessions and missing turns with backoff", async () => {
  vi.useFakeTimers();
  const { result } = setup();
  vi.mocked(invoke).mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ turns: [turn] })
    .mockResolvedValueOnce({ session_id: "B", turns: [turn] })
    .mockResolvedValueOnce({ session_id: "A", turns: [] })
    .mockResolvedValueOnce({ session_id: "A", turns: [turn] });
  await act(async () => {
    result.current.receive(notice);
    result.current.setMessages([{ text: "local change" }]);
  });
  for (const [i, delay] of [1000, 2000, 4000, 8000].entries()) {
    act(() => result.current.receive(notice));
    await advance(delay - 1);
    expect(invoke).toHaveBeenCalledTimes(i + 1);
    expect(result.current.messages).toEqual([{ text: "local change" }]);
    await advance(1);
  }
  expect(result.current.messages).toEqual([{ text: "local change" }, { text: "Rappel", deliveryId: "one" }]);
  await advance(60_000);
  expect(invoke).toHaveBeenCalledTimes(5);
});

it.each(["switch", "private", "unmount"])("cancels retries on %s", async change => {
  vi.useFakeTimers();
  vi.mocked(invoke).mockRejectedValue(new Error("offline"));
  const { result, rerender, unmount } = setup();
  await act(async () => result.current.receive(notice));
  if (change === "unmount") unmount();
  else {
    rerender({ ...initialProps, sessionId: change === "switch" ? "B" : "A", incognito: change === "private" });
    rerender(initialProps);
  }
  await advance(90_000);
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("recovers missed deliveries after a failed reconnect scan and ignores ordinary or previously cleared rows", async () => {
  vi.useFakeTimers();
  const { result } = setup();
  const history = { session_id: "A", turns: [
    { role: "assistant", content: "Ordinary" }, { ...turn, role: "user", delivery_id: "ignore" }, turn, turn,
  ] };
  vi.mocked(invoke).mockRejectedValueOnce(new Error("offline")).mockResolvedValue(history);
  await act(async () => result.current.reconcile());
  await advance(1000);
  expect(result.current.messages).toEqual([
    { text: "local", streaming: true }, { text: "Rappel", deliveryId: "one" },
  ]);
  act(() => result.current.setMessages([]));
  await act(async () => result.current.reconcile());
  await act(async () => result.current.receive(notice));
  expect(result.current.messages).toEqual([]);
  await advance(60_000);
  expect(invoke).toHaveBeenCalledTimes(3);
});

it("defers a stream opening until the first session and its history are ready", async () => {
  const { result, rerender } = setup(true, null);
  act(() => result.current.reconcile());
  rerender({ ...initialProps, historyLoading: true });
  act(() => result.current.setMessages(historyRows("A", [turn])));
  expect(invoke).not.toHaveBeenCalled();
  const turns = [turn, { ...turn, delivery_id: "two" }];
  vi.mocked(invoke).mockResolvedValue({ session_id: "A", turns });
  await act(async () => rerender(initialProps));
  expect(result.current.messages).toEqual(historyRows("A", turns));
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("serializes reconciliation behind a live read without losing notices that arrive in flight", async () => {
  let resolve!: (history: ChatHistory) => void;
  const turns = [turn, { ...turn, delivery_id: "two" }, { ...turn, delivery_id: "three" }];
  vi.mocked(invoke).mockReturnValueOnce(new Promise<ChatHistory>(done => { resolve = done; }))
    .mockResolvedValueOnce({ session_id: "A", turns });
  const { result } = setup();
  act(() => {
    result.current.receive(notice);
    result.current.receive({ ...notice, delivery_id: "two" });
    result.current.reconcile();
    result.current.setMessages([{ text: "new" }]);
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  await act(async () => resolve({ session_id: "A", turns: [turn] }));
  expect(result.current.messages).toEqual([{ text: "new" }, ...historyRows("A", turns)]);
  expect(invoke).toHaveBeenCalledTimes(2);
});
