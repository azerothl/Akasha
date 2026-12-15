// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CreateImagePanel, type ImageParams } from "./CreateImagePanel";
import { I18nProvider } from "../useI18n";

const params: ImageParams = { prompt: "Une tasse", negativePrompt: "", width: 512, height: 512, steps: 20, seed: null };
beforeEach(() => localStorage.setItem("akasha_locale", "fr"));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function setup(available = true, failSnapshots: number[] = [], loseReply = false, failFirstPreview = false, initiallyFinished = false, rejectBeforeStart = false) {
  let previews = 0;
  let snapshots = 0;
  let phase = initiallyFinished ? "finished" : "idle";
  let history: unknown[] = initiallyFinished ? [{ id: "image-1", createdAt: 1, params }] : [];
  let presets: unknown[] = [];
  const calls = vi.fn(async (request: { action: string; params?: ImageParams; name?: string }) => {
    switch (request.action) {
      case "snapshot":
        if (failSnapshots.includes(++snapshots)) throw new Error("temporary status failure");
        return { available, job: { phase, id: "image-1" }, history, presets };
      case "generate":
        if (rejectBeforeStart) throw new Error("transport failed before dispatch");
        phase = "running";
        if (loseReply) throw new Error("reply lost");
        return null;
      case "cancel":
        phase = "cancelled";
        return null;
      case "save_preset":
        presets = [{ name: request.name, params: request.params }];
        return null;
      case "preview":
        if (++previews === 1 && failFirstPreview) throw new Error("preview unavailable");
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

  it("recovers a failed status read without issuing a second generation", async () => {
    const { calls, finish } = setup(true, [2]);
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: params.prompt } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    await waitFor(() => expect(generate.disabled).toBe(false));
    fireEvent.click(generate);
    await screen.findByRole("alert");
    expect(generate.disabled).toBe(true);
    expect(screen.getByText(/État de la génération indisponible/)).toBeTruthy();
    finish();
    await screen.findByRole("img", { name: params.prompt }, { timeout: 2500 });
    expect(screen.queryByText(/État de la génération indisponible/)).toBeNull();
    expect(calls.mock.calls.filter(([request]) => request.action === "generate")).toHaveLength(1);
  });

  it("allows a manual refresh after an initial failed read", async () => {
    const { calls } = setup(true, [1]);
    const retry = await screen.findByRole("button", { name: "Actualiser" });
    fireEvent.click(retry);
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(calls.mock.calls.map(([request]) => request.action)).toEqual(["snapshot", "snapshot"]);
  });

  it("stops automatic status retries after two attempts and allows a later read", async () => {
    vi.useFakeTimers();
    const { calls } = setup(true, [1, 2, 3]);
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(calls.mock.calls.map(([request]) => request.action)).toEqual(["snapshot", "snapshot", "snapshot"]);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Actualiser" })); });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(calls).toHaveBeenCalledTimes(4);
  });

  it("checks the engine after a lost generation reply instead of submitting again", async () => {
    const { calls } = setup(true, [], true);
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: params.prompt } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    await waitFor(() => expect(generate.disabled).toBe(false));
    fireEvent.click(generate);
    await screen.findByRole("progressbar");
    expect(generate.disabled).toBe(true);
    expect(screen.queryByText(/Confirmation non reçue/)).toBeNull();
    fireEvent.click(generate);
    expect(calls.mock.calls.filter(([request]) => request.action === "generate")).toHaveLength(1);
  });

  it("keeps a lost-reply warning when only the previous completed job is observed", async () => {
    const { calls } = setup(true, [], false, false, true, true);
    await screen.findByRole("img", { name: params.prompt });
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: "Un autre prompt" } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    fireEvent.click(generate);
    await waitFor(() => {
      expect(calls.mock.calls.filter(([request]) => request.action === "snapshot")).toHaveLength(2);
      expect(generate.disabled).toBe(false);
    });
    expect(screen.getByText(/Confirmation non reçue/)).toBeTruthy();
    expect(calls.mock.calls.filter(([request]) => request.action === "generate")).toHaveLength(1);
  });

  it("retries a failed preview on reselection and removes its warning", async () => {
    const { calls } = setup(true, [], false, true, true);
    await screen.findByRole("alert");
    expect(screen.queryByRole("img", { name: params.prompt })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^Une tasse/ }));
    await screen.findByRole("img", { name: params.prompt });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(calls.mock.calls.filter(([request]) => request.action === "preview")).toHaveLength(2);
  });

  it("previews a finished image and saves a reusable preset", async () => {
    const { finish } = setup();
    fireEvent.change(screen.getByLabelText("Décrivez l’image"), { target: { value: params.prompt } });
    const generate = screen.getByRole("button", { name: "Générer" }) as HTMLButtonElement;
    await waitFor(() => expect(generate.disabled).toBe(false));
    fireEvent.click(generate);
    await screen.findByRole("progressbar");
    finish();
    const image = await screen.findByRole("img", { name: params.prompt }, { timeout: 2500 });
    expect(image.getAttribute("src")).toBe("data:image/png;base64,fakePreview");
    fireEvent.click(screen.getByText("Préréglages"));
    fireEvent.change(screen.getByLabelText("Nom du préréglage"), { target: { value: "Carré" } });
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer le préréglage" }));
    await waitFor(() => expect(screen.getByText("Carré")).toBeTruthy());
  });
});
