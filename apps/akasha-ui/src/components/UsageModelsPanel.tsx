import { useCallback, useEffect, useRef, useState } from "react";
import { useI18n } from "../useI18n";
import { FusionIcon } from "./FusionMark";
import type { PrivacyFetch } from "./RemotePrivacy";
import "./usageModels.css";

const endpoint = "/api/router/usage-models";
const usages = ["quick", "conversation", "code_generation", "research", "document", "creative_writing", "studio"] as const;
type Usage = typeof usages[number];
type Choice = { provider: string; model: string };
type Preferences = {
  selections: Partial<Record<Usage, Choice>>;
  providers: Record<string, string[]>;
};
type Change = { usage: Usage; choice: Choice | null };

const providerNames = new Map([
  ["ollama", "Ollama"], ["openrouter", "OpenRouter"], ["huggingface", "Hugging Face"],
  ["openai", "OpenAI"], ["anthropic", "Anthropic"], ["akasha_embedded", "Akasha"],
]);

function providerLabel(provider: string) {
  return providerNames.get(provider) ?? provider;
}

function readPreferences(text: string): Preferences {
  const value = JSON.parse(text);
  const record = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
  if (!record(value?.providers) || !record(value?.selections)
    || !Object.values(value.providers).every(models => Array.isArray(models) && models.every(m => typeof m === "string" && m))
    || !Object.values(value.selections).every(item => record(item) && typeof item.provider === "string" && typeof item.model === "string")) {
    throw new Error("invalid_usage_models");
  }
  return value;
}

// A model name may occur under several providers and can itself contain colons or slashes.
function key(choice?: Choice | null) {
  return choice ? JSON.stringify([choice.provider, choice.model]) : "";
}

export function UsageModelsPanel({ fetchEndpoint }: { fetchEndpoint: PrivacyFetch }) {
  const { t } = useI18n();
  const [preferences, setPreferences] = useState<Preferences | null>(null);
  const [pending, setPending] = useState<Change | "load" | null>("load");
  const [saved, setSaved] = useState<Usage | null>(null);
  const [error, setError] = useState<Usage | "load_error" | null>(null);
  const request = useRef(0);
  const focusAfterSave = useRef<HTMLSelectElement | null>(null);

  const update = useCallback(async (change?: Change) => {
    const id = ++request.current;
    setPending(change ?? "load");
    setSaved(null);
    setError(null);
    try {
      const result = await fetchEndpoint(endpoint, change ? {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          usage: change.usage,
          provider: change.choice?.provider ?? null,
          model: change.choice?.model ?? null,
        }),
      } : undefined);
      if (id !== request.current) return;
      if (!result.ok) throw new Error("usage_models_unavailable");
      const next = readPreferences(result.text);
      setPreferences(next);
      if (change) {
        if (key(next.selections[change.usage]) !== key(change.choice)) setError(change.usage);
        else setSaved(change.usage);
      }
    } catch {
      if (id === request.current) setError(change?.usage ?? "load_error");
    } finally {
      if (id === request.current) setPending(null);
    }
  }, [fetchEndpoint]);

  useEffect(() => {
    void update();
    return () => { request.current += 1; };
  }, [update]);

  // Chromium drops focus when the pending request temporarily disables the select.
  useEffect(() => {
    if (pending) return;
    if (document.activeElement === document.body) focusAfterSave.current?.focus({ preventScroll: true });
    focusAfterSave.current = null;
  }, [pending]);

  const groups = Object.entries(preferences?.providers ?? {}).filter(([, models]) => models.length);
  const status = pending === "load" ? t("common.loading")
    : pending ? t("settings.usage_models.saving")
    : saved ? t("settings.usage_models.saved").replace("{usage}", t("settings.usage_models." + saved)) : "";

  return (
    <section className="usage-models" aria-labelledby="usage-models-title">
      <div className="usage-models-heading">
        <h2 id="usage-models-title"><FusionIcon name="model" />{t("settings.usage_models.title")}</h2>
        <button type="button" className="btn-secondary" disabled={!!pending} onClick={() => void update()}>
          {t("settings.usage_models.refresh")}
        </button>
      </div>
      <p className="usage-models-intro">{t("settings.usage_models.hint")}</p>
      <div role="status" className="usage-models-status">{status}</div>
      {error === "load_error" && <p role="alert">{t("settings.usage_models.load_error")}</p>}
      {preferences && !groups.length && <p className="usage-models-empty">{t("settings.usage_models.empty")}</p>}
      {preferences && (
        <div className="usage-models-list" aria-busy={!!pending}>
          {usages.map(usage => {
            const id = "usage-model-" + usage;
            const current = preferences.selections[usage];
            const selected = pending && pending !== "load" && pending.usage === usage ? pending.choice : current;
            const missing = selected && !groups.some(([provider, models]) =>
              provider === selected.provider && models.includes(selected.model));
            return (
              <div key={usage} className="usage-models-row">
                <div>
                  <label htmlFor={id}>{t("settings.usage_models." + usage)}</label>
                  <p id={id + "-hint"}>{t("settings.usage_models." + usage + "_hint")}</p>
                </div>
                <div>
                  <select
                    className="settings-theme-select"
                    id={id}
                    value={key(selected)}
                    aria-describedby={id + "-hint" + (missing ? " " + id + "-warning" : "") + (error === usage ? " " + id + "-error" : "")}
                    disabled={!!pending || (!groups.length && !current)}
                    title={selected ? selected.model + " · " + providerLabel(selected.provider) : undefined}
                    onChange={event => {
                      if (pending) return;
                      if (event.currentTarget === document.activeElement) focusAfterSave.current = event.currentTarget;
                      const value = event.currentTarget.value;
                      if (!value) return void update({ usage, choice: null });
                      const [provider, model] = JSON.parse(value) as [string, string];
                      void update({ usage, choice: { provider, model } });
                    }}
                  >
                    <option value="">{t("settings.usage_models.auto")}</option>
                    {missing && <option disabled value={key(selected)}>{selected.model} · {providerLabel(selected.provider)}</option>}
                    {groups.map(([provider, models]) => (
                      <optgroup key={provider} label={providerLabel(provider)}>
                        {models.map(model => (
                          <option key={model} value={key({ provider, model })}>{model} · {providerLabel(provider)}</option>
                        ))}
                      </optgroup>
                    ))}
                  </select>
                  {missing && <p className="usage-models-warning" id={id + "-warning"}>{t("settings.usage_models.unavailable")}</p>}
                  {error === usage && <p role="alert" id={id + "-error"}>{t("settings.usage_models.save_error")}</p>}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
