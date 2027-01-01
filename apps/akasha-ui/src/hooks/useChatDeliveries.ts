import { useCallback, useLayoutEffect, useRef, type Dispatch, type SetStateAction } from "react";
import { invoke } from "@tauri-apps/api/core";
import { DAEMON_PORT } from "../daemonPort";

type Turn = { role: string; content: string; delivery_id?: string };
export type ChatHistory = { session_id?: string; turns?: Turn[] };

type Options<Row> = {
  sessionId: string | null;
  incognito: boolean;
  historyLoading: boolean;
  messages: Row[];
  historyRows: (sid: string, turns: Turn[]) => Row[];
  setMessages: Dispatch<SetStateAction<Row[]>>;
};

type Scope = {
  sessionId: string;
  pending: Set<string>;
  seen: Set<string>;
  reconcile: boolean;
  ready: boolean;
  reading: boolean;
  retry?: number;
  delay: number;
};

function cancelRetry(scope: Scope) {
  if (scope.retry !== undefined) window.clearTimeout(scope.retry);
  scope.retry = undefined;
}

/** SSE is broadcast. Only read the active conversation and merge the announced assistant turns. */
export function useChatDeliveries<Row extends { deliveryId?: string }>({
  sessionId, incognito, historyLoading, messages, historyRows, setMessages,
}: Options<Row>) {
  const active = useRef<Scope | null>(null);
  const openedBeforeSession = useRef(false);
  const awaitingSession = useRef(false);

  const flush = useCallback(async function refresh(scope: Scope) {
    if (active.current !== scope || !scope.ready || scope.reading || scope.retry !== undefined ||
        (!scope.pending.size && !scope.reconcile)) return;
    scope.reading = true;
    const scan = scope.reconcile;
    scope.reconcile = false;
    const requested = new Set(scope.pending);
    let valid = false;
    try {
      const history = await invoke<ChatHistory>("get_memory_short_term", {
        sessionId: scope.sessionId, port: DAEMON_PORT,
      });
      if (active.current !== scope || !scope.ready || history?.session_id !== scope.sessionId ||
          !Array.isArray(history.turns)) return;
      const found = new Set<string>();
      const turns = history.turns.filter(({ role, content, delivery_id: id }) => {
        if (role !== "assistant" || typeof content !== "string" || typeof id !== "string" || !id.trim() ||
            (!scan && !requested.has(id)) || scope.seen.has(id) || found.has(id)) return false;
        found.add(id);
        return true;
      });
      if (turns.length) {
        const rows = historyRows(scope.sessionId, turns);
        setMessages(previous => {
          const existing = new Set(previous.map(row => row.deliveryId));
          const additions = rows.filter(row => row.deliveryId && !existing.has(row.deliveryId));
          return additions.length ? [...previous, ...additions] : previous;
        });
        for (const id of found) {
          scope.pending.delete(id);
          scope.seen.add(id);
        }
      }
      valid = true;
    } catch {
      // Keep outstanding IDs and retry without replacing local turns or drafts.
    } finally {
      scope.reading = false;
      if (!valid && scan) scope.reconcile = true;
      if (active.current === scope && scope.ready) {
        if (!valid || [...requested].some(id => scope.pending.has(id))) {
          scope.retry = window.setTimeout(() => {
            scope.retry = undefined;
            void refresh(scope);
          }, scope.delay);
          scope.delay = Math.min(30_000, scope.delay * 2);
        } else {
          scope.delay = 1000;
          // A new announcement or reconnect may have arrived during the IPC read.
          if (scope.pending.size || scope.reconcile) void refresh(scope);
        }
      }
    }
  }, [historyRows, setMessages]);

  // Invalidate even a round trip away from and back to the same conversation.
  useLayoutEffect(() => {
    awaitingSession.current = !sessionId && !incognito;
    if (incognito) openedBeforeSession.current = false;
    if (!sessionId || incognito) return;
    const scope = {
      sessionId, pending: new Set<string>(), seen: new Set<string>(),
      reconcile: openedBeforeSession.current, ready: false, reading: false, delay: 1000,
    };
    openedBeforeSession.current = false;
    active.current = scope;
    return () => {
      active.current = null;
      cancelRetry(scope);
    };
  }, [sessionId, incognito]);

  useLayoutEffect(() => {
    const scope = active.current;
    if (!scope || scope.ready === !historyLoading) return;
    // Let the initial history replace the transcript before appending newer deliveries.
    scope.ready = !historyLoading;
    if (!scope.ready) {
      cancelRetry(scope);
      return;
    }
    for (const row of messages) {
      if (!row.deliveryId) continue;
      scope.seen.add(row.deliveryId);
      scope.pending.delete(row.deliveryId);
    }
    void flush(scope);
  }, [sessionId, incognito, historyLoading, messages, flush]);

  const receive = useCallback((payload: unknown) => {
    const scope = active.current;
    if (!scope || !payload || typeof payload !== "object") return;
    const { session_id, delivery_id } = payload as Record<string, unknown>;
    if (session_id !== scope.sessionId || typeof delivery_id !== "string" || !delivery_id.trim()) return;
    if (scope.seen.has(delivery_id) || scope.pending.has(delivery_id)) return;
    scope.pending.add(delivery_id);
    cancelRetry(scope);
    void flush(scope);
  }, [flush]);

  const reconcile = useCallback(() => {
    const scope = active.current;
    if (!scope) {
      // On startup the stream can open before the daemon supplies a default session ID.
      if (awaitingSession.current) openedBeforeSession.current = true;
      return;
    }
    scope.reconcile = true;
    cancelRetry(scope);
    void flush(scope);
  }, [flush]);
  return { receive, reconcile };
}
