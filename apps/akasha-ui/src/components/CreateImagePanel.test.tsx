// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CreateImagePanel, type ImageParams } from "./CreateImagePanel";
import { I18nProvider } from "../useI18n";

const params: ImageParams = { prompt: "Une tasse", negativePrompt: "", width: 512, height: 512, steps: 20, seed: null };
beforeEach(() => localStorage.setItem("akasha_locale", "fr"));
afterEach(cleanup);

function setup(available = true) {
  let phase = "idle";
  let history: unknown[] = [];
  let presets: unknown[] = [];
  const calls = vi.fn(async (request: { action: string; params?: ImageParams; name?: string }) => {
    switch (request.action) {
      case "snapshot":
        return { available, job: { phase, id: "image-1" }, history, presets };
      case "generate":
        phase = "running";
        return null;
      case "cancel":
        phase = "cancelled";
        return null;
      case "save_preset":
        presets = [{ name: request.name, params: request.params }];
        return null;
      case "preview":
        return "fakePreview";
      default: throw new Error("unexpected request");
    }
  });
  const api = <T,>(request: Parameters<typeof calls>[0]) => calls(request) as Promise<T>;
  render(<I18nProvider><CreateImagePanel active api={api} /></I18nProvider>);
  return { calls, finish: () => { phase = "finished"; history = [{ id: "image-1", createdAt: 1, params }]; } };
}

describe("Create Image", () => {
  it("explains missing local configuration and never starts a job", async () => {
    const { calls } = setup(false);
    await screen.findByText(/Moteur local non configuré/);
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    expect(generate.disabled).toBe(true);
    fireEvent.click(generate);
    expect(calls.mock.calls.every(([request]) => request.action === "snapshot")).toBe(true);
  });

  it("starts one generation, displays live state and cancels without a history item", async () => {
    const { calls } = setup();
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: params.prompt } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    await waitFor(() => expect(generate.disabled).toBe(false));
    fireEvent.click(generate);
    await screen.findByRole("progressbar");
    fireEvent.click(screen.getByRole("button", { name: "Annuler la génération" }));
    await screen.findByText("Génération annulée.");
    expect(calls).toHaveBeenCalledWith({ action: "generate", params });
    expect(calls).toHaveBeenCalledWith({ action: "cancel" });
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("previews a finished image and saves a reusable preset", async () => {
    const { finish } = setup();
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: params.prompt } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    await waitFor(() => expect(generate.disabled).toBe(false));
    fireEvent.click(generate);
    await screen.findByRole("progressbar");
    finish();
    const image = await screen.findByRole("img", { name: params.prompt });
    expect(image.getAttribute("src")).toBe("data:image/png;base64,fakePreview");
    fireEvent.click(screen.getByText("Préréglages"));
    fireEvent.change(screen.getByLabelText("Nom du préréglage"), { target: { value: "Carré" } });
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer le préréglage" }));
    await waitFor(() => expect(screen.getByText("Carré")).toBeTruthy());
  });
});
