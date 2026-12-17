// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ChatRenderer, type ChatMessage } from "./ChatRenderer";

const renderMarkdown = vi.hoisted(() => vi.fn());
vi.mock("../MarkdownContent", () => ({
  default: ({ children, onPathClick }: { children: string; onPathClick?: (path: string) => void }) => {
    renderMarkdown(children);
    return <span onClick={() => onPathClick?.("/local")}>{children}</span>;
  },
}));

afterEach(() => {
  cleanup();
  renderMarkdown.mockClear();
});

it("renders only changed text while maps, task status, and controls stay live", async () => {
  const messages: ChatMessage[] = Array.from({ length: 80 }, (_, i) => ({
    role: i % 2 ? "assistant" : "user", text: "row " + i,
  }));
  messages[79] = { ...messages[79], taskId: "current", streaming: true };
  const open = vi.fn();
  const view = (map: string) => (
    <ChatRenderer
      messages={messages.map(row => ({ ...row }))}
      parseAskUser={() => null}
      renderMapVisual={m => m.taskId ? <span>{map}</span> : null}
      onOpenTaskDetail={open}
    />
  );
  const { rerender, container } = render(view("Paris"));
  await screen.findByText("row 79");
  expect(renderMarkdown).toHaveBeenCalledTimes(80);
  expect(container.querySelector(".message-streaming-caret")).not.toBeNull();
  expect(screen.queryByText("View task")).toBeNull();

  renderMarkdown.mockClear();
  rerender(view("London"));
  expect(screen.getByText("London")).toBeDefined();
  expect(renderMarkdown).not.toHaveBeenCalled();
  messages[79].text += " complete";
  rerender(view("London"));
  expect(renderMarkdown.mock.calls).toEqual([["row 79 complete"]]);
  messages[79].streaming = false;
  rerender(view("London"));
  fireEvent.click(screen.getByText("View task"));
  expect(open).toHaveBeenCalledWith("current");
  expect(container.querySelector(".message-streaming-caret")).toBeNull();
  expect(renderMarkdown).toHaveBeenCalledTimes(1);
});

it("never keeps old reply targets, choices or busy state for unchanged questions", async () => {
  const submit = vi.fn();
  const view = (target: string, busy: boolean) => (
    <ChatRenderer
      messages={[{ role: "assistant", text: "ask_user" }]}
      parseAskUser={() => ({ question: "Continue?", choices: [target] })}
      renderAskUserChoice={choice => (
        <button key={choice} disabled={busy} onClick={() => submit(target)}>{choice}</button>
      )}
    />
  );
  const { rerender } = render(view("previous", false));
  await screen.findByText("Continue?");
  rerender(view("current", true));
  expect(screen.queryByText("previous")).toBeNull();
  fireEvent.click(screen.getByText("current"));
  expect(submit).not.toHaveBeenCalled();
  rerender(view("current", false));
  fireEvent.click(screen.getByText("current"));
  expect(submit.mock.calls).toEqual([["current"]]);
  expect(renderMarkdown).toHaveBeenCalledTimes(1);
});

it("refreshes path handlers and applies assistant redaction after a role change", async () => {
  const oldPath = vi.fn(), newPath = vi.fn();
  const text = "password=" + "a".repeat(20);
  const view = (role: "user" | "assistant", onPathClick: (path: string) => void) => (
    <ChatRenderer messages={[{ role, text }]} parseAskUser={() => null} onPathClick={onPathClick} />
  );
  const { rerender } = render(view("user", oldPath));
  await screen.findByText(text);
  rerender(view("assistant", oldPath));
  expect(screen.queryByText(text)).toBeNull();
  rerender(view("assistant", newPath));
  fireEvent.click(screen.getByText("password=••••••••"));
  expect(oldPath).not.toHaveBeenCalled();
  expect(newPath).toHaveBeenCalledWith("/local");
});

it("offers the document action only for finished answers and transfers their masked text", async () => {
  const open = vi.fn();
  const text = "password=" + "a".repeat(20) + "\nAKASHA_LOCAL_SECRET";
  const messages: ChatMessage[] = [
    { role: "user", text: "prompt" },
    { role: "system", text: "notification" },
    { role: "assistant", text: "interrupted", error: true },
    { role: "assistant", text: "draft", streaming: true },
    { role: "assistant", text: "ask" },
    { role: "assistant", text: " " },
    { role: "assistant", text, taskId: "answer" },
  ];
  const view = (documentOpen: boolean) => (
    <ChatRenderer
      messages={messages}
      parseAskUser={t => t === "ask" ? { question: "Continue?" } : null}
      onOpenDocument={open}
      documentOpen={documentOpen}
    />
  );
  const { rerender } = render(view(false));
  await screen.findByText("Continue?");
  fireEvent.click(screen.getByRole("button", { name: "Ouvrir dans l’atelier" }));
  expect(open).toHaveBeenCalledWith({
    role: "assistant", taskId: "answer", text: "password=••••••••\nAKASHA_••••",
  });
  rerender(view(true));
  fireEvent.click(screen.getByRole("button", { name: "Appliquer au document" }));
  expect(open).toHaveBeenCalledTimes(2);
  expect(messages[6].text).toBe(text);
});
