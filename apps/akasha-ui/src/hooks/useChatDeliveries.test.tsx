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
  vi.resetAllMocks();
});

type Row = { text: string; deliveryId?: string; streaming?: boolean };
function historyRows(_sid: string, turns: NonNullable<ChatHistory["turns"]>): Row[] {
  return turns.map(turn => ({ text: turn.content, deliveryId: turn.delivery_id }));
}

const initialProps = { sessionId: "A", incognito: false, historyLoading: false };
const notice = { session_id: "A", delivery_id: "one" };
const turn = { role: "assistant", content: "Rappel", delivery_id: "one" };
function setup(historyLoading = false) {
  return renderHook(props => {
    const [messages, setMessages] = useState<Row[]>([{ text: "local", streaming: true }]);
    const receive = useChatDeliveries({ ...props, historyRows, setMessages });
    return { messages, setMessages, receive };
  }, { initialProps: { ...initialProps, historyLoading } });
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
  act(() => receive(notice));
  expect(invoke).not.toHaveBeenCalled();
  rerender(initialProps);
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

it("keeps local edits and ignores history without the exact session ID", async () => {
  const { result } = setup();
  vi.mocked(invoke).mockResolvedValueOnce({ turns: [turn] })
    .mockResolvedValueOnce({ session_id: "B", turns: [turn] })
    .mockRejectedValueOnce(new Error("offline"));
  await act(async () => {
    result.current.receive(notice);
    result.current.setMessages([{ text: "local change" }]);
  });
  await act(async () => result.current.receive(notice));
  await act(async () => result.current.receive(notice));
  expect(result.current.messages).toEqual([{ text: "local change" }]);
});
