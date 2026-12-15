// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../useI18n";
import { IllustrationStudioPanel } from "./IllustrationStudioPanel";
import { demoScene } from "./demoScene";

beforeEach(() => localStorage.setItem("akasha_locale", "fr"));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function positionX() {
  return screen.getByRole("spinbutton", { name: "X" }) as HTMLInputElement;
}

describe("Illustration Studio local edits", () => {
  it("still requires consent to replace edits after a cancelled download", () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const revoke = vi.fn();
    vi.stubGlobal("URL", class extends URL {
      static createObjectURL() { return "blob:local-scene"; }
      static revokeObjectURL = revoke;
    });
    render(<I18nProvider><IllustrationStudioPanel /></I18nProvider>);
    const open = screen.getByRole("button", { name: "Ouvrir une scène" }) as HTMLButtonElement;
    fireEvent.change(positionX(), { target: { value: "2.25" } });
    fireEvent.click(screen.getByRole("button", { name: "Appliquer la position" }));
    expect(open.disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(open.disabled).toBe(false);
    vi.useFakeTimers();
    fireEvent.click(screen.getByRole("button", { name: "Exporter la scène YAML" }));
    vi.runOnlyPendingTimers();
    expect(revoke).toHaveBeenCalledWith("blob:local-scene");
    expect(click).toHaveBeenCalledOnce();
    expect(open.disabled).toBe(true);
    expect(screen.getByText(/Export lancé/)).toBeTruthy();
    expect(positionX().value).toBe("2.25");
  });

  it("keeps the previous edits and consumes replacement consent on a failed import", async () => {
    const { container } = render(<I18nProvider><IllustrationStudioPanel /></I18nProvider>);
    const open = screen.getByRole("button", { name: "Ouvrir une scène" }) as HTMLButtonElement;
    fireEvent.change(positionX(), { target: { value: "2.25" } });
    fireEvent.click(screen.getByRole("button", { name: "Appliquer la position" }));
    fireEvent.click(screen.getByRole("checkbox"));
    const scene = { name: "invalid.scene.yaml", size: 2, text: async () => "{}" };
    fireEvent.change(container.querySelector<HTMLInputElement>("input[type=file]")!, { target: { files: [scene] } });
    await screen.findByRole("alert");
    expect(open.disabled).toBe(true);
    expect(positionX().value).toBe("2.25");
    expect(positionX().matches(":disabled")).toBe(false);
  });

  it("locks editing during a read and resets the inputs even for identical scene IDs", async () => {
    const { container } = render(<I18nProvider><IllustrationStudioPanel /></I18nProvider>);
    let complete!: (value: string) => void;
    const pending = new Promise<string>(resolve => { complete = resolve; });
    const scene = { name: "other.scene.yaml", size: demoScene.length, text: () => pending };
    const initial = positionX().value;
    fireEvent.change(positionX(), { target: { value: "42" } });
    fireEvent.change(container.querySelector<HTMLInputElement>("input[type=file]")!, { target: { files: [scene] } });
    expect(positionX().matches(":disabled")).toBe(true);
    await act(async () => { complete(demoScene); });
    expect(screen.getByText("Scène ouverte.")).toBeTruthy();
    expect(positionX().matches(":disabled")).toBe(false);
    expect(positionX().value).toBe(initial);
  });
});
