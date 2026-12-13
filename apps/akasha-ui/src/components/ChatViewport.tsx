import { useLayoutEffect, useRef, useState, type ReactNode } from "react";

type Props = {
  children: ReactNode;
  jumpLabel: string;
};

// Key by conversation. Only the chat scrolls, never the outer window or the composer.
export function ChatViewport({ children, jumpLabel }: Props) {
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
    // A scroll event queued by revealLatest may arrive after the next token
    // increased the content height. Detach only when the reader moves up.
    if (atEnd(area)) updateFollowing(true);
    else if (area.scrollTop < previousTop.current) updateFollowing(false);
    previousTop.current = area.scrollTop;
  }

  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined" && following.current) revealLatest(scroller.current!);
  }, [children]);

  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const area = scroller.current!;
    const stack = content.current!;
    function sync() {
      if (following.current) revealLatest(area);
      else if (atEnd(area)) updateFollowing(true);
    }
    sync();
    // Includes lazy Markdown, late images, incoming tokens, and composer resizing.
    const observer = new ResizeObserver(sync);
    observer.observe(stack);
    observer.observe(area);
    return () => observer.disconnect();
  }, []);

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
