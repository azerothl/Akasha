// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../useI18n";
import type { PrivacyFetch } from "./RemotePrivacy";
import { UsageModelsPanel } from "./UsageModelsPanel";

const endpoint = "/api/router/usage-models";
const providers = { ollama: ["qwen3.5:9b", "shared"], openrouter: ["shared", "org/model:free"] };
const reply = (selections = {}, models: Record<string, string[]> = providers) => ({
  ok: true, status: 200, text: JSON.stringify({ selections, providers: models }),
});
const panel = (fetchEndpoint: PrivacyFetch) => (
  <I18nProvider><UsageModelsPanel fetchEndpoint={fetchEndpoint} /></I18nProvider>
);
const select = (name: string) => screen.getByRole<HTMLSelectElement>("combobox", { name });
function choose(input: HTMLSelectElement, option: string) {
  const { value } = within(input).getByRole<HTMLOptionElement>("option", { name: option });
  fireEvent.change(input, { target: { value } });
}

beforeEach(() => localStorage.setItem("akasha_locale", "fr"));
afterEach(() => {
  cleanup();
  localStorage.removeItem("akasha_locale");
});

describe("usage model settings", () => {
  it("uses automatic for every unset usage and publishes the correct key on each change", async () => {
    const selections: Record<string, unknown> = {};
    const fetch = vi.fn<PrivacyFetch>(async (_path, init) => {
      if (init?.body) {
        const { usage, provider, model } = JSON.parse(String(init.body));
        selections[usage] = { provider, model };
      }
      return reply(selections);
    });
    render(panel(fetch));
    expect((await screen.findAllByRole("combobox")).length).toBe(7);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch.mock.calls[0][0]).toBe(endpoint);
    const labels = {
      quick: "Réponses rapides", conversation: "Conversation", code_generation: "Programmation",
      research: "Recherche", document: "Documents", creative_writing: "Écriture créative", studio: "Code Studio",
    };
    for (const [usage, label] of Object.entries(labels)) {
      const field = select(label);
      expect(field.selectedOptions[0].textContent).toBe("Automatique");
      choose(field, "org/model:free · OpenRouter");
      await waitFor(() => expect(field.disabled).toBe(false));
      const [path, init] = fetch.mock.calls[fetch.mock.calls.length - 1];
      expect(path).toBe(endpoint);
      expect(init?.method).toBe("POST");
      expect(JSON.parse(String(init?.body))).toEqual({ usage, provider: "openrouter", model: "org/model:free" });
      expect(field.selectedOptions[0].textContent).toBe("org/model:free · OpenRouter");
    }
    expect(fetch).toHaveBeenCalledTimes(8);
  });

  it("distinguishes providers, reloads the daemon choice and clears it using two nulls", async () => {
    const chosen = { conversation: { provider: "ollama", model: "shared" } };
    const fetch = vi.fn<PrivacyFetch>()
      .mockResolvedValueOnce(reply())
      .mockResolvedValueOnce(reply(chosen))
      .mockResolvedValueOnce(reply(chosen))
      .mockResolvedValueOnce(reply());
    const first = render(panel(fetch));
    await screen.findByRole("combobox", { name: "Conversation" });
    choose(select("Conversation"), "shared · Ollama");
    await screen.findByText("Conversation · Choix enregistré");
    first.unmount();
    render(panel(fetch));
    await screen.findByRole("combobox", { name: "Conversation" });
    expect(select("Conversation").selectedOptions[0].textContent).toBe("shared · Ollama");
    choose(select("Conversation"), "Automatique");
    await screen.findByText("Conversation · Choix enregistré");
    expect(JSON.parse(String(fetch.mock.calls[3][1]?.body))).toEqual({ usage: "conversation", provider: null, model: null });
    expect(select("Conversation").value).toBe("");
  });

  it("retains a missing model until the user resets it, even with no providers", async () => {
    const fetch = vi.fn<PrivacyFetch>()
      .mockResolvedValueOnce(reply({ quick: { provider: "ollama", model: "retired:7b" } }, {}))
      .mockResolvedValueOnce(reply({}, {}));
    render(panel(fetch));
    await screen.findByText(/Modèle indisponible/);
    const quick = select("Réponses rapides");
    expect(quick.selectedOptions[0].textContent).toContain("retired:7b");
    expect(quick.selectedOptions[0].disabled).toBe(true);
    expect(select("Documents").disabled).toBe(true);
    expect(fetch).toHaveBeenCalledTimes(1);
    choose(quick, "Automatique");
    await waitFor(() => expect(screen.queryByText(/Modèle indisponible/)).toBeNull());
    expect(quick.value).toBe("");
  });

  it("surfaces loading errors in English and can retry a malformed response", async () => {
    localStorage.setItem("akasha_locale", "en");
    const fetch = vi.fn<PrivacyFetch>()
      .mockResolvedValueOnce({ ok: true, status: 200, text: '{"providers":{"ollama":false},"selections":{}}' })
      .mockResolvedValueOnce(reply());
    render(panel(fetch));
    expect(screen.getByRole("status").textContent).toMatch(/Loading/);
    expect((await screen.findByRole("alert")).textContent).toContain("Couldn’t load models");
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    await screen.findByRole("combobox", { name: "Quick replies" });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(select("Quick replies").selectedOptions[0].textContent).toBe("Automatic");
  });

  it("blocks overlapping saves and rolls back an unsuccessful write without leaking diagnostics", async () => {
    let finish!: (value: Awaited<ReturnType<PrivacyFetch>>) => void;
    const pending = new Promise<Awaited<ReturnType<PrivacyFetch>>>(resolve => { finish = resolve; });
    const fetch = vi.fn<PrivacyFetch>()
      .mockResolvedValueOnce(reply({ document: { provider: "ollama", model: "shared" } }))
      .mockReturnValueOnce(pending);
    render(panel(fetch));
    await screen.findByRole("combobox", { name: "Documents" });
    const field = select("Documents");
    field.focus();
    choose(field, "shared · OpenRouter");
    field.blur();
    expect(screen.getByRole("status").textContent).toMatch(/Enregistrement en cours/);
    expect(select("Recherche").disabled).toBe(true);
    await act(async () => finish({ ok: false, status: 502, text: "internal_diagnostic" }));
    expect(document.activeElement).toBe(field);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Enregistrement non confirmé");
    expect(field.getAttribute("aria-describedby")).toContain(alert.id);
    expect(screen.queryByText(/internal_diagnostic/)).toBeNull();
    expect(select("Documents").selectedOptions[0].textContent).toBe("shared · Ollama");
    expect(select("Recherche").disabled).toBe(false);
  });

  it("only confirms changes reflected in the daemon response", async () => {
    const fetch = vi.fn<PrivacyFetch>().mockResolvedValue(reply());
    render(panel(fetch));
    const field = await screen.findByRole<HTMLSelectElement>("combobox", { name: "Recherche" });
    choose(field, "shared · OpenRouter");
    await screen.findByRole("alert");
    expect(field.value).toBe("");
    expect(screen.getByRole("status").textContent).toBe("");
  });
});
