import { useLayoutEffect, useRef, useState, type ReactNode } from "react";

type Props = {
  children: ReactNode;
  jumpLabel: string;
  empty?: boolean;
};

// Key by conversation. Only the chat scrolls, never the outer window or the composer.
export function ChatViewport({ children, jumpLabel, empty = false }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const previousTop = useRef(0);
  const [showJump, setShowJump] = useState(false);

  function updateFollowing(next: boolean) {
    if (following.current === next) return;
    following.current = next;
    setShowJump(!next);
  }

  function revealLatest(area: HTMLDivElement) {
    area.scrollTop = area.scrollHeight;
    previousTop.current = area.scrollTop;
  }

  function handleScroll(area: HTMLDivElement) {
    if (empty || !area.clientHeight) return;
    // A scroll event queued by revealLatest may arrive after the next token
    // increased the content height. Detach only when the reader moves up.
    if (atEnd(area)) updateFollowing(true);
    else if (area.scrollTop < previousTop.current) updateFollowing(false);
    previousTop.current = area.scrollTop;
  }

  useLayoutEffect(() => {
    if (!empty && typeof ResizeObserver === "undefined" && following.current) revealLatest(scroller.current!);
  }, [children, empty]);

  useLayoutEffect(() => {
    const area = scroller.current!;
    if (empty) {
      // Start the welcome screen at its heading even on a short viewport.
      area.scrollTop = 0;
      previousTop.current = 0;
      updateFollowing(true);
      return;
    }
    if (typeof ResizeObserver === "undefined") return;
    const stack = content.current!;
    function sync() {
      // A hidden discussion has no dimensions. Don't reattach the reader
      // when switching to the document or mission tab.
      if (!area.clientHeight) return;
      if (following.current) revealLatest(area);
      else if (atEnd(area)) updateFollowing(true);
    }
    sync();
    // Includes lazy Markdown, late images, incoming tokens, and composer resizing.
    const observer = new ResizeObserver(sync);
    observer.observe(stack);
    observer.observe(area);
    return () => observer.disconnect();
  }, [empty]);

  return (
    <div className="chat-viewport">
      <div
        ref={scroller}
        className="chat-area"
        tabIndex={0}
        onScroll={(event) => handleScroll(event.currentTarget)}
      >
        <div ref={content} className="chat-scroll-content">{children}</div>
      </div>
      {showJump && (
        <button
          type="button"
          className="chat-jump-latest"
          onClick={() => {
            const area = scroller.current!;
            updateFollowing(true);
            revealLatest(area);
            area.focus({ preventScroll: true });
          }}
        >
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path d="M8 2v11m-5-5 5 5 5-5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          {jumpLabel}
        </button>
      )}
    </div>
  );
}

function atEnd(area: HTMLDivElement) {
  return area.scrollHeight - area.clientHeight - area.scrollTop <= 24;
}
