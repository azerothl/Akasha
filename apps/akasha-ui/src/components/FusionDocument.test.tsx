// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
// Load the real renderer before the assertion timeout starts on busy CI workers.
import "../MarkdownContent";
import { I18nProvider } from "../useI18n";
import { FusionDocument } from "./FusionDocument";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const button = (name: string) => screen.getByRole("button", { name });

function documentView(markdown: string, onChange = vi.fn(), locale: "fr" | "en" = "fr") {
  return (
    <I18nProvider>
      <FusionDocument title="Épisode 12" source="Notes" locale={locale} markdown={markdown}
        onChange={onChange} onClose={vi.fn()} onAttach={vi.fn()} />
    </I18nProvider>
  );
}

it("renders the real Markdown heading once, without scripts or embedded requests", async () => {
  const { container } = render(documentView(
    "# Épisode 12\n\n**Introduction** <script>alert(1)</script> ![Exemple](https://example.test/a.png)",
  ));
  await screen.findByText("Introduction", {}, { timeout: 4000 });
  expect(container.querySelectorAll("h1")).toHaveLength(1);
  expect(container.querySelector("script,img")).toBeNull();
  expect(button("Joindre à la discussion")).toBeDefined();
});

it("keeps edits private until applied and rejects stale changes", () => {
  const changed = vi.fn();
  const { container, rerender } = render(documentView("Préparation", changed));
  // jsdom does not implement native modal dialogs.
  const dialog = container.querySelector("dialog")!;
  dialog.showModal = () => { dialog.open = true; };
  dialog.close = () => { dialog.open = false; fireEvent(dialog, new Event("close")); };
  const edit = () => {
    fireEvent.click(button("Modifier"));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "Brouillon modifié" } });
  };
  edit();
  fireEvent.click(button("Annuler"));
  expect(changed).not.toHaveBeenCalled();
  edit();
  fireEvent.click(button("Appliquer"));
  expect(changed.mock.calls).toEqual([["Brouillon modifié"]]);
  edit();
  rerender(documentView("Une autre version", changed));
  expect(screen.getByRole("alert").textContent).toContain("Le document a changé");
  fireEvent.click(button("Appliquer"));
  expect(changed).toHaveBeenCalledTimes(1);
});

it("exports the original Markdown as a named file and hides Attach for empty drafts", async () => {
  const create = vi.fn<(blob: Blob) => string>().mockReturnValue("blob:fusion-document");
  vi.stubGlobal("URL", class extends URL {
    static createObjectURL = create;
    static revokeObjectURL = vi.fn();
  });
  let filename = "";
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    filename = this.download;
  });
  const markdown = "# Épisode 12\n\n1. **First**\n2. Last\n";
  const { rerender } = render(documentView(markdown, vi.fn(), "en"));
  fireEvent.click(button("Export as Markdown"));
  expect(filename).toBe("akasha-episode-12.md");
  expect(await create.mock.calls[0][0].text()).toBe(markdown);
  rerender(documentView(" ", vi.fn(), "en"));
  expect(screen.queryByRole("button", { name: "Attach to chat" })).toBeNull();
});
