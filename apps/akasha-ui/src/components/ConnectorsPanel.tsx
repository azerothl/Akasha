import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { InfoTip } from "./Tooltip";
import { CalDavAccountsPanel } from "./CalDavAccountsPanel";

import { DAEMON_PORT } from "../daemonPort";

type ConnectorRow = {
  id: string;
  env_key: string;
  enabled_in_file: boolean;
  active_in_process: boolean;
};

type ConnectorsConfigView = {
  telegram_notify_chat_id?: string | null;
  telegram_token_configured?: boolean;
  slack_signing_secret_configured?: boolean;
  discord_token_configured?: boolean;
  ha_base_url?: string | null;
  ha_token_configured?: boolean;
};

type DiscoveryInstance = {
  base_url: string;
  scope: string;
};

type Props = {
  t: (key: string) => string;
  locale?: "fr" | "en";
  showComposio?: boolean;
  fetchEndpoint?: (path: string, init?: RequestInit) => Promise<{ ok: boolean; status: number; text: string }>;
};

function SecretInput({
  id,
  label,
  hint,
  configured,
  value,
  onChange,
  placeholder,
  disabled,
}: {
  id: string;
  label: string;
  hint: string;
  configured: boolean;
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  disabled?: boolean;
}) {
  return (
    <label className="connectors-secret-field" htmlFor={id}>
      <span className="connectors-field-label">
        {label}
        <InfoTip label={label} content={hint} />
      </span>
      <input
        id={id}
        type="password"
        className="settings-input"
        value={value}
        autoComplete="off"
        disabled={disabled}
        placeholder={configured ? placeholder : ""}
        onChange={(e) => onChange(e.target.value)}
      />
      {configured ? (
        <span className="settings-doc muted">{placeholder}</span>
      ) : null}
    </label>
  );
}

type ComposioRelayView = {
  enabled: boolean;
  ready: boolean;
  repository: string | null;
  session_configured: boolean;
  key_configured: boolean;
};

const COMPOSIO_RELAY_PATH = "/api/mcp/composio";

function ComposioRelaySection({ t, fetchEndpoint }: {
  t: Props["t"];
  fetchEndpoint: NonNullable<Props["fetchEndpoint"]>;
}) {
  const [view, setView] = useState<ComposioRelayView | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [enabled, setEnabled] = useState(false);
  const [repository, setRepository] = useState("");
  const [sessionUrl, setSessionUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);

  const applyView = useCallback((next: ComposioRelayView) => {
    setView(next);
    setEnabled(next.enabled);
    setRepository(next.repository ?? "");
  }, []);

  useEffect(() => {
    let active = true;
    void fetchEndpoint(COMPOSIO_RELAY_PATH).then((response) => {
      if (!active) return;
      if (response.status === 404) {
        setUnavailable(true);
      } else if (response.ok) {
        applyView(JSON.parse(response.text) as ComposioRelayView);
      } else {
        setError(t("connectors.composio_load_error"));
      }
    }).catch(() => {
      if (active) setError(t("connectors.composio_load_error"));
    });
    return () => { active = false; };
  }, [applyView, fetchEndpoint, t]);

  async function save(clearCredentials = false) {
    if (!view || saving) return;
    setSaving(true);
    setError("");
    setSaved(false);

    const body = clearCredentials ? { enabled: false, clear_credentials: true } : {
      enabled,
      repository: repository.trim() || undefined,
      session_url: sessionUrl.trim() || undefined,
      api_key: apiKey.trim() || undefined,
    };

    try {
      const response = await fetchEndpoint(COMPOSIO_RELAY_PATH, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const payload = JSON.parse(response.text);
      if (!response.ok) {
        setError(typeof payload?.detail === "string" ? payload.detail : t("connectors.composio_save_error"));
        return;
      }
      applyView(payload as ComposioRelayView);
      setSessionUrl("");
      setApiKey("");
      setSaved(true);
    } catch {
      setError(t("connectors.composio_save_error"));
    } finally {
      setSaving(false);
    }
  }

  if (unavailable) return null;

  const status = view?.enabled
    ? t(view.ready ? "connectors.composio_enabled" : "connectors.composio_incomplete")
    : t("connectors.status_inactive");

  return (
    <details className="connectors-section">
      <summary className="connectors-summary">{t("connectors.composio_title")}</summary>
      <p className="settings-doc muted connectors-section-help">{t("connectors.composio_help")}</p>
      <p className="settings-doc connectors-section-help">
        <a href="https://docs.composio.dev/docs/sessions-via-mcp#a-single-url-for-a-fixed-set-of-tools" target="_blank" rel="noopener noreferrer">
          {t("connectors.composio_docs")}
        </a>
      </p>
      {view ? (
        <form className="connectors-section-body" onSubmit={(event) => { event.preventDefault(); void save(); }}>
          <label className="settings-checkbox-label">
            <input type="checkbox" checked={enabled} disabled={saving} onChange={(event) => setEnabled(event.target.checked)} />
            {t("connectors.composio_enable")}
          </label>
          <span className="settings-doc muted" role="status">{status}</span>
          <label className="connectors-field" htmlFor="composio-repository">
            <span className="connectors-field-label">{t("connectors.composio_repository")}</span>
            <input
              id="composio-repository"
              type="text"
              className="settings-input"
              autoComplete="off"
              spellCheck={false}
              placeholder="owner/repository"
              value={repository}
              disabled={saving}
              onChange={(event) => setRepository(event.target.value)}
            />
          </label>
          <SecretInput
            id="composio-session-url"
            label={t("connectors.composio_session_url")}
            hint={t("connectors.composio_session_url_hint")}
            configured={view.session_configured}
            value={sessionUrl}
            onChange={setSessionUrl}
            placeholder={t("connectors.secret_keep_placeholder")}
            disabled={saving}
          />
          <SecretInput
            id="composio-api-key"
            label={t("connectors.composio_api_key")}
            hint={t("connectors.composio_api_key_hint")}
            configured={view.key_configured}
            value={apiKey}
            onChange={setApiKey}
            placeholder={t("connectors.secret_keep_placeholder")}
            disabled={saving}
          />
          <div className="settings-row-actions">
            <button type="submit" className="btn-primary" disabled={saving}>
              {saving ? t("common.loading") : t("connectors.save")}
            </button>
            {view.session_configured || view.key_configured ? (
              <button type="button" className="btn-secondary" disabled={saving} onClick={() => void save(true)}>
                {t("connectors.composio_clear_credentials")}
              </button>
            ) : null}
          </div>
          {saved ? <p className="settings-doc" role="status">{t("connectors.composio_saved")}</p> : null}
        </form>
      ) : !error ? <p className="settings-doc muted" aria-busy="true">{t("common.loading")}</p> : null}
      {error ? <p className="settings-doc" role="alert">{error}</p> : null}
    </details>
  );
}

export function ConnectorsPanel({ t, locale = "fr", showComposio = false, fetchEndpoint }: Props) {
  const [connectors, setConnectors] = useState<ConnectorRow[]>([]);
  const [config, setConfig] = useState<ConnectorsConfigView>({});
  const [telegram, setTelegram] = useState(false);
  const [slack, setSlack] = useState(false);
  const [discord, setDiscord] = useState(false);
  const [homeassistant, setHomeassistant] = useState(false);
  const [telegramNotifyChatId, setTelegramNotifyChatId] = useState("");
  const [telegramToken, setTelegramToken] = useState("");
  const [slackSecret, setSlackSecret] = useState("");
  const [discordToken, setDiscordToken] = useState("");
  const [haBaseUrl, setHaBaseUrl] = useState("");
  const [haToken, setHaToken] = useState("");
  const [haDiscovering, setHaDiscovering] = useState(false);
  const [haDiscovered, setHaDiscovered] = useState<DiscoveryInstance[]>([]);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [restartRequired, setRestartRequired] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setMsg(null);
    try {
      const json = await invoke<{
        connectors?: ConnectorRow[];
        config?: ConnectorsConfigView;
        restart_required?: boolean;
      }>("get_connectors", { port: DAEMON_PORT });
      const rows = Array.isArray(json?.connectors) ? json.connectors : [];
      const cfg = json?.config ?? {};
      setConnectors(rows);
      setConfig(cfg);
      setRestartRequired(Boolean(json?.restart_required));
      setTelegram(rows.find((c) => c.id === "telegram")?.enabled_in_file ?? false);
      setSlack(rows.find((c) => c.id === "slack")?.enabled_in_file ?? false);
      setDiscord(rows.find((c) => c.id === "discord")?.enabled_in_file ?? false);
      setHomeassistant(rows.find((c) => c.id === "homeassistant")?.enabled_in_file ?? false);
      setTelegramNotifyChatId(cfg.telegram_notify_chat_id ?? "");
      setHaBaseUrl(cfg.ha_base_url ?? "");
      setTelegramToken("");
      setSlackSecret("");
      setDiscordToken("");
      setHaToken("");
    } catch (e) {
      setMsg(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const discoverHa = async () => {
    setHaDiscovering(true);
    setMsg(null);
    try {
      const json = await invoke<{ instances?: DiscoveryInstance[]; install_url?: string }>(
        "get_discovery",
        { service: "homeassistant", port: DAEMON_PORT },
      );
      const list = Array.isArray(json?.instances) ? json.instances : [];
      setHaDiscovered(list);
      if (list.length > 0) {
        setHaBaseUrl(list[0].base_url);
        setMsg(t("connectors.ha_discover_found").replace("{n}", String(list.length)));
      } else {
        setMsg(t("connectors.ha_discover_empty"));
      }
    } catch (e) {
      setMsg(String(e));
    } finally {
      setHaDiscovering(false);
    }
  };

  const save = async () => {
    setSaving(true);
    setMsg(null);
    try {
      const body: Record<string, string | boolean> = {
        telegram,
        slack,
        discord,
        homeassistant,
        telegram_notify_chat_id: telegramNotifyChatId.trim(),
        ha_base_url: haBaseUrl.trim(),
      };
      if (telegramToken.trim()) body.telegram_bot_token = telegramToken.trim();
      if (slackSecret.trim()) body.slack_signing_secret = slackSecret.trim();
      if (discordToken.trim()) body.discord_bot_token = discordToken.trim();
      if (haToken.trim()) body.ha_access_token = haToken.trim();
      await invoke("post_connectors", { body, port: DAEMON_PORT });
      setMsg(t("connectors.saved"));
      setRestartRequired(true);
      await load();
    } catch (e) {
      setMsg(String(e));
    } finally {
      setSaving(false);
    }
  };

  const restart = async () => {
    setRestarting(true);
    setMsg(null);
    try {
      await invoke("restart_daemon", { port: DAEMON_PORT });
      setMsg(t("connectors.restart_sent"));
      setRestartRequired(false);
    } catch (e) {
      setMsg(String(e));
    } finally {
      setRestarting(false);
    }
  };

  const statusLabel = (row: ConnectorRow | undefined, enabled: boolean) => {
    if (!row) return null;
    if (row.active_in_process && enabled) return t("connectors.status_active");
    if (enabled && !row.active_in_process) return t("connectors.status_pending_restart");
    return t("connectors.status_inactive");
  };

  if (loading) {
    return <p className="panel-loading" aria-busy="true">{t("common.loading")}</p>;
  }

  return (
    <div className="connectors-panel">
      <p className="settings-doc muted">{t("connectors.desc")}</p>

      <details className="connectors-section" open={telegram}>
        <summary className="connectors-summary">
          Telegram
          <InfoTip label="Telegram" content={t("connectors.telegram_section_help")} />
        </summary>
        <p className="settings-doc muted connectors-section-help">{t("connectors.telegram_section_help")}</p>
        <div className="connectors-section-body">
          <label className="settings-checkbox-label">
            <input type="checkbox" checked={telegram} onChange={(e) => setTelegram(e.target.checked)} />
            {t("connectors.enable")}
          </label>
          <span className="settings-doc muted">{statusLabel(connectors.find((c) => c.id === "telegram"), telegram)}</span>
          <SecretInput
            id="telegram-bot-token"
            label={t("connectors.telegram_token")}
            hint={t("connectors.telegram_token_hint")}
            configured={Boolean(config.telegram_token_configured)}
            value={telegramToken}
            onChange={setTelegramToken}
            placeholder={t("connectors.secret_keep_placeholder")}
          />
          <label className="connectors-field" htmlFor="telegram-notify-chat-id">
            <span className="connectors-field-label">
              {t("connectors.telegram_notify_chat_id")}
              <InfoTip label={t("connectors.telegram_notify_chat_id")} content={t("connectors.telegram_notify_chat_id_hint")} />
            </span>
            <input
              id="telegram-notify-chat-id"
              type="text"
              className="settings-input"
              value={telegramNotifyChatId}
              placeholder="123456789"
              onChange={(e) => setTelegramNotifyChatId(e.target.value)}
            />
          </label>
        </div>
      </details>

      <details className="connectors-section" open={slack}>
        <summary className="connectors-summary">
          Slack
          <InfoTip label="Slack" content={t("connectors.slack_section_help")} />
        </summary>
        <p className="settings-doc muted connectors-section-help">{t("connectors.slack_section_help")}</p>
        <div className="connectors-section-body">
          <label className="settings-checkbox-label">
            <input type="checkbox" checked={slack} onChange={(e) => setSlack(e.target.checked)} />
            {t("connectors.enable")}
          </label>
          <span className="settings-doc muted">{statusLabel(connectors.find((c) => c.id === "slack"), slack)}</span>
          <SecretInput
            id="slack-signing-secret"
            label={t("connectors.slack_signing_secret")}
            hint={t("connectors.slack_signing_secret_hint")}
            configured={Boolean(config.slack_signing_secret_configured)}
            value={slackSecret}
            onChange={setSlackSecret}
            placeholder={t("connectors.secret_keep_placeholder")}
          />
        </div>
      </details>

      <details className="connectors-section" open={discord}>
        <summary className="connectors-summary">
          Discord
          <InfoTip label="Discord" content={t("connectors.discord_section_help")} />
        </summary>
        <p className="settings-doc muted connectors-section-help">{t("connectors.discord_section_help")}</p>
        <div className="connectors-section-body">
          <label className="settings-checkbox-label">
            <input type="checkbox" checked={discord} onChange={(e) => setDiscord(e.target.checked)} />
            {t("connectors.enable")}
          </label>
          <span className="settings-doc muted">{statusLabel(connectors.find((c) => c.id === "discord"), discord)}</span>
          <SecretInput
            id="discord-bot-token"
            label={t("connectors.discord_token")}
            hint={t("connectors.discord_token_hint")}
            configured={Boolean(config.discord_token_configured)}
            value={discordToken}
            onChange={setDiscordToken}
            placeholder={t("connectors.secret_keep_placeholder")}
          />
        </div>
      </details>

      <details className="connectors-section" open={homeassistant}>
        <summary className="connectors-summary">
          Home Assistant
          <InfoTip label="Home Assistant" content={t("connectors.ha_section_help")} />
        </summary>
        <p className="settings-doc muted connectors-section-help">{t("connectors.ha_section_help")}</p>
        <div className="connectors-section-body">
          <label className="settings-checkbox-label">
            <input type="checkbox" checked={homeassistant} onChange={(e) => setHomeassistant(e.target.checked)} />
            {t("connectors.enable")}
          </label>
          <span className="settings-doc muted">{statusLabel(connectors.find((c) => c.id === "homeassistant"), homeassistant)}</span>
          <label className="connectors-field" htmlFor="ha-base-url">
            <span className="connectors-field-label">
              {t("connectors.ha_base_url")}
              <InfoTip label={t("connectors.ha_base_url")} content={t("connectors.ha_base_url_hint")} />
            </span>
            <div className="settings-row-actions">
              <input
                id="ha-base-url"
                type="url"
                className="settings-input"
                value={haBaseUrl}
                placeholder="http://127.0.0.1:8123"
                onChange={(e) => setHaBaseUrl(e.target.value)}
              />
              <button
                type="button"
                className="btn-secondary"
                disabled={haDiscovering}
                onClick={() => void discoverHa()}
              >
                {haDiscovering ? t("common.loading") : t("connectors.ha_discover")}
              </button>
            </div>
          </label>
          {haDiscovered.length > 1 ? (
            <label className="connectors-field" htmlFor="ha-instance-pick">
              <span className="connectors-field-label">{t("connectors.ha_pick_instance")}</span>
              <select
                id="ha-instance-pick"
                className="settings-input"
                value={haBaseUrl}
                onChange={(e) => setHaBaseUrl(e.target.value)}
              >
                {haDiscovered.map((inst) => (
                  <option key={inst.base_url} value={inst.base_url}>
                    {inst.base_url} ({inst.scope})
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          <SecretInput
            id="ha-access-token"
            label={t("connectors.ha_token")}
            hint={t("connectors.ha_token_hint")}
            configured={Boolean(config.ha_token_configured)}
            value={haToken}
            onChange={setHaToken}
            placeholder={t("connectors.secret_keep_placeholder")}
          />
          <p className="settings-doc muted">
            {config.ha_token_configured ? t("connectors.ha_token_ok") : t("connectors.ha_token_missing")}
            {haBaseUrl.trim() ? ` · ${t("connectors.ha_url_set")}` : ` · ${t("connectors.ha_url_missing")}`}
          </p>
        </div>
      </details>

      {restartRequired ? (
        <p className="settings-doc connectors-restart-hint">{t("connectors.restart_required")}</p>
      ) : null}

      <div className="settings-row-actions">
        <button type="button" className="btn-primary" disabled={saving} onClick={() => void save()}>
          {saving ? t("common.loading") : t("connectors.save")}
        </button>
        <button
          type="button"
          className="btn-secondary"
          disabled={restarting}
          onClick={() => void restart()}
        >
          {restarting ? t("common.loading") : t("connectors.restart_daemon")}
        </button>
      </div>

      {showComposio && fetchEndpoint ? <ComposioRelaySection t={t} fetchEndpoint={fetchEndpoint} /> : null}

      <section className="settings-card connectors-oauth-calendar">
        <h4>
          {locale === "en" ? "Calendar OAuth (managed)" : "OAuth calendrier (managé)"}
          <InfoTip
            label="OAuth"
            content={
              locale === "en"
                ? "Connect Google or Microsoft calendar with OAuth. Bot tokens above are not OAuth — they are vault secrets."
                : "Connectez Google ou Microsoft Calendar via OAuth. Les tokens bot ci-dessus ne sont pas de l’OAuth — ce sont des secrets vault."
            }
          />
        </h4>
        <p className="settings-doc muted">
          {locale === "en"
            ? "Same flow as Calendar → External accounts. Secrets stay in the vault; no YAML required."
            : "Même flux que Calendrier → Comptes externes. Secrets dans le vault ; pas de YAML requis."}
        </p>
        {fetchEndpoint ? (
          <CalDavAccountsPanel locale={locale} fetchEndpoint={fetchEndpoint} />
        ) : (
          <p className="settings-doc muted">
            {locale === "en"
              ? "Open Calendar → External to connect OAuth calendars."
              : "Ouvrez Calendrier → Externes pour connecter un calendrier OAuth."}
          </p>
        )}
      </section>

      <section className="settings-card connectors-matrix-note">
        <h4>
          Matrix
          <InfoTip label="Matrix" content={t("connectors.matrix_desc")} />
        </h4>
        <p className="settings-doc muted">{t("connectors.matrix_desc")}</p>
      </section>

      {msg ? <p className="muted">{msg}</p> : null}
    </div>
  );
}
