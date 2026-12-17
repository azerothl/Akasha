// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { NAV_ITEMS } from "../navigation/types";
import { I18nProvider } from "../useI18n";
import { AppNavigation } from "./AppNavigation";
import { FusionThreads } from "./FusionThreads";

afterEach(cleanup);

it("keeps all tab destinations available in simple, expert and collapsed navigation", () => {
  const setTab = vi.fn();
  const props = { tab: "chat" as const, setTab, t: (key: string) => key };
  const { rerender } = render(<AppNavigation {...props} simple />);
  const primary = screen.getByRole("tablist", { name: "nav.main" });
  expect(within(primary).getAllByRole("tab")).toHaveLength(7);
  const more = screen.getByText("nav.more_tools");
  expect(more.closest("details")?.open).toBe(false);
  fireEvent.click(more);
  expect(more.closest("details")?.open).toBe(true);
  for (const { id, labelKey } of NAV_ITEMS) {
    const target = screen.getByRole("tab", { name: labelKey });
    expect(target.id).toBe(`tab-${id}`);
    expect(target.getAttribute("aria-controls")).toBe(`panel-${id}`);
    fireEvent.click(target);
    expect(setTab).toHaveBeenLastCalledWith(id);
  }
  rerender(<AppNavigation {...props} tab="memory" collapsed />);
  expect(screen.getAllByRole("tab")).toHaveLength(NAV_ITEMS.length);
  expect(screen.getByRole("tab", { selected: true }).id).toBe("tab-memory");
});

it("groups pinned and recent threads once and keeps the selected older thread reachable", () => {
  const onSelect = vi.fn();
  const onHistory = vi.fn();
  const threads = Array.from({ length: 10 }, (_, index) => ({
    id: String(index),
    title: `Épisode ${index}`,
    createdAt: "2026-01-01",
    updatedAt: `2026-01-${String(10 - index).padStart(2, "0")}`,
    pinned: index === 0,
    folder: index === 9 || index === 0 ? "SANDBOX" : undefined,
  }));
  render(
    <I18nProvider>
      <FusionThreads threads={threads} locale="fr" activeId="9" onSelect={onSelect} onHistory={onHistory} />
    </I18nProvider>,
  );
  expect(screen.getAllByRole("button", { name: /Épisode 0/ })).toHaveLength(1);
  expect(screen.queryByText("Épisode 8")).toBeNull();
  expect(screen.getByRole("button", { name: "Épisode 9" }).getAttribute("aria-current")).toBe("page");
  fireEvent.click(screen.getByRole("button", { name: "Épisode 1" }));
  expect(onSelect).toHaveBeenCalledWith("1");
  fireEvent.click(screen.getByText("Toutes les discussions"));
  expect(onHistory).toHaveBeenCalledOnce();
});
