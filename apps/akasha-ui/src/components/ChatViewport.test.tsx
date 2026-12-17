// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ChatViewport } from "./ChatViewport";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("keeps the reading position across hidden tabs and starts an empty thread at the top", () => {
  let resize: () => void;
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { resize = callback; }
    observe() {}
    disconnect() {}
  });
  const view = (empty: boolean) => (
    <ChatViewport empty={empty} jumpLabel="Dernier message">
      {empty ? "Bienvenue" : "Messages"}
    </ChatViewport>
  );
  const { container, rerender } = render(view(false));
  const area = container.querySelector<HTMLDivElement>(".chat-area")!;
  let hidden = false;
  let top = 0;
  Object.defineProperties(area, {
    clientHeight: { get: () => hidden ? 0 : 200 },
    scrollHeight: { get: () => hidden ? 0 : 1000 },
    scrollTop: {
      get: () => hidden ? 0 : top,
      set: (value: number) => { top = Math.min(value, 800); },
    },
  });
  act(() => resize());
  expect(area.scrollTop).toBe(800);
  area.scrollTop = 100;
  fireEvent.scroll(area);
  expect(screen.getByRole("button", { name: "Dernier message" })).toBeTruthy();

  hidden = true;
  act(() => resize());
  fireEvent.scroll(area);
  hidden = false;
  act(() => resize());
  expect(area.scrollTop).toBe(100);

  rerender(view(true));
  expect(area.scrollTop).toBe(0);
  expect(screen.queryByRole("button")).toBeNull();
  rerender(view(false));
  expect(area.scrollTop).toBe(800);
});
