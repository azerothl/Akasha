import { useCallback, useLayoutEffect, useRef, type Dispatch, type SetStateAction } from "react";
import { invoke } from "@tauri-apps/api/core";
import { DAEMON_PORT } from "../daemonPort";

type Turn = { role: string; content: string; delivery_id?: string };
export type ChatHistory = { session_id?: string; turns?: Turn[] };

type Options<Row> = {
  sessionId: string | null;
  incognito: boolean;
  historyLoading: boolean;
  historyRows: (sid: string, turns: Turn[]) => Row[];
  setMessages: Dispatch<SetStateAction<Row[]>>;
};

type Scope = { sessionId: string; pending: Set<string>; ready: boolean; reading: boolean };

/** SSE is broadcast. Only read the active conversation and merge the announced assistant turns. */
export function useChatDeliveries<Row extends { deliveryId?: string }>({
  sessionId, incognito, historyLoading, historyRows, setMessages,
}: Options<Row>) {
  const active = useRef<Scope | null>(null);

  const flush = useCallback(async (scope: Scope) => {
    if (scope.reading) return;
    scope.reading = true;
    try {
      while (active.current === scope && scope.ready && scope.pending.size) {
        const ids = new Set(scope.pending);
        scope.pending.clear();
        try {
          const history = await invoke<ChatHistory>("get_memory_short_term", {
            sessionId: scope.sessionId, port: DAEMON_PORT,
          });
          if (active.current !== scope || history?.session_id !== scope.sessionId) continue;
          const turns = history.turns?.filter(turn =>
            turn.role === "assistant" && typeof turn.content === "string" &&
            typeof turn.delivery_id === "string" && ids.delete(turn.delivery_id));
          if (!turns?.length) continue;
          const rows = historyRows(scope.sessionId, turns);
          setMessages(previous => {
            const existing = new Set(previous.map(row => row.deliveryId));
            const additions = rows.filter(row => row.deliveryId && !existing.has(row.deliveryId));
            return additions.length ? [...previous, ...additions] : previous;
          });
        } catch {
          // A failed refresh must leave the local transcript intact. Reopening loads persisted turns.
        }
      }
    } finally {
      scope.reading = false;
    }
  }, [historyRows, setMessages]);

  // Invalidate even a round trip away from and back to the same conversation.
  useLayoutEffect(() => {
    if (!sessionId || incognito) return;
    active.current = { sessionId, pending: new Set(), ready: false, reading: false };
    return () => { active.current = null; };
  }, [sessionId, incognito]);

  useLayoutEffect(() => {
    const scope = active.current;
    if (!scope) return;
    // Let the initial history replace the transcript before appending newer deliveries.
    scope.ready = !historyLoading;
    void flush(scope);
  }, [sessionId, incognito, historyLoading, flush]);

  return useCallback((payload: unknown) => {
    const scope = active.current;
    if (!scope || !payload || typeof payload !== "object") return;
    const { session_id, delivery_id } = payload as Record<string, unknown>;
    if (session_id !== scope.sessionId || typeof delivery_id !== "string" || !delivery_id.trim()) return;
    scope.pending.add(delivery_id);
    void flush(scope);
  }, [flush]);
}
