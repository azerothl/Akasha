import { useCallback, useEffect, useRef, useState } from "react";
import { useFocusScope } from "./useFocusScope";

const compactQuery = "(max-width: 1024px)";

// On small windows, history and tasks are temporary drawers. Opening one
// should neither hide the app on next launch nor change the desktop preference.
export function useContextSidebar(key: string) {
  const ref = useRef<HTMLElement>(null);
  const [compact, setCompact] = useState(() => window.matchMedia(compactQuery).matches);
  const [drawer, setDrawer] = useState(false);
  const [docked, setDocked] = useState(() => {
    try { return localStorage.getItem(key) === "1"; }
    catch { return false; }
  });
  useEffect(() => {
    const media = window.matchMedia(compactQuery);
    const change = () => {
      setCompact(media.matches);
      setDrawer(false);
    };
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);

  const setOpen = useCallback((next: boolean) => {
    if (compact) return setDrawer(next);
    setDocked(next);
    try { localStorage.setItem(key, next ? "1" : "0"); }
    catch { /* Still usable without persistent storage. */ }
  }, [compact, key]);

  const dismiss = useCallback(() => setDrawer(false), []);
  useFocusScope(ref, compact && drawer, dismiss, { inertOutside: true });
  return { ref, open: compact ? drawer : docked, setOpen, dismiss };
}
