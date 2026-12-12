// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { I18nProvider } from "../useI18n";
import { ConnectorsPanel } from "./ConnectorsPanel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("./CalDavAccountsPanel", () => ({ CalDavAccountsPanel: () => null }));

const t = (key: string) => key;
const path = "/api/mcp/composio";
const defaults = { enabled: false, ready: false, repository: null, session_configured: false, key_configured: false };
const configured = { enabled: true, ready: true, repository: "sample/test-repo", session_configured: true, key_configured: true };

function reply(view: typeof defaults | typeof configured) {
  return { ok: true, status: 200, text: JSON.stringify(view) };
}

async function openRelay() {
  const title = await screen.findByText("connectors.composio_title");
  const details = title.closest("details")!;
  details.open = true;
  return within(details);
}

beforeEach(() => vi.mocked(invoke).mockResolvedValue({ connectors: [], config: {} }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it("keeps the relay out of the regular connector settings", async () => {
  const fetchEndpoint = vi.fn();
  render(<ConnectorsPanel t={t} fetchEndpoint={fetchEndpoint} />, { wrapper: I18nProvider });

  await screen.findByText("connectors.desc");
  expect(screen.queryByText("connectors.composio_title")).toBeNull();
  expect(fetchEndpoint).not.toHaveBeenCalled();
});

it("keeps the form unavailable when the daemon rejects the Expert feature", async () => {
  const fetchEndpoint = vi.fn().mockResolvedValue({ ok: false, status: 404, text: "{}" });
  render(<ConnectorsPanel t={t} fetchEndpoint={fetchEndpoint} showComposio />, { wrapper: I18nProvider });

  await waitFor(() => {
    expect(fetchEndpoint).toHaveBeenCalledWith(path);
    expect(screen.queryByText("connectors.composio_title")).toBeNull();
  });
});

it("leaves the Expert relay off until explicitly enabled and masks the credentials", async () => {
  const fetchEndpoint = vi.fn().mockResolvedValueOnce(reply(defaults)).mockResolvedValueOnce(reply(configured));
  render(<ConnectorsPanel t={t} fetchEndpoint={fetchEndpoint} showComposio />, { wrapper: I18nProvider });

  const relay = await openRelay();
  const toggle = await relay.findByRole<HTMLInputElement>("checkbox", { name: "connectors.composio_enable" });
  const apiKey = relay.getByLabelText<HTMLInputElement>(/^connectors\.composio_api_key/, { selector: "input" });
  const url = relay.getByLabelText<HTMLInputElement>(/^connectors\.composio_session_url/, { selector: "input" });
  expect(toggle.checked).toBe(false);
  expect(apiKey.type).toBe("password");
  expect(url.type).toBe("password");

  fireEvent.click(toggle);
  fireEvent.change(relay.getByRole("textbox", { name: "connectors.composio_repository" }), { target: { value: "sample/test-repo" } });
  fireEvent.change(url, { target: { value: "https://backend.composio.dev/tool_router/v3/example/mcp" } });
  fireEvent.change(apiKey, { target: { value: "sample-project-key" } });
  fireEvent.click(relay.getByRole("button", { name: "connectors.save" }));

  expect(fetchEndpoint).toHaveBeenLastCalledWith(path, expect.objectContaining({ method: "POST" }));
  expect(JSON.parse(fetchEndpoint.mock.lastCall?.[1].body)).toEqual({
    enabled: true,
    repository: "sample/test-repo",
    session_url: "https://backend.composio.dev/tool_router/v3/example/mcp",
    api_key: "sample-project-key",
  });
  await relay.findByText("connectors.composio_saved");
  expect(apiKey.value).toBe("");
  expect(url.value).toBe("");
});

it("preserves blank credential inputs on disable and offers an explicit removal action", async () => {
  const fetchEndpoint = vi.fn()
    .mockResolvedValueOnce(reply(configured))
    .mockResolvedValueOnce(reply({ ...configured, enabled: false }))
    .mockResolvedValueOnce(reply(defaults));
  render(<ConnectorsPanel t={t} fetchEndpoint={fetchEndpoint} showComposio />, { wrapper: I18nProvider });

  const relay = await openRelay();
  const toggle = await relay.findByRole<HTMLInputElement>("checkbox", { name: "connectors.composio_enable" });
  fireEvent.click(toggle);
  fireEvent.click(relay.getByRole("button", { name: "connectors.save" }));
  expect(JSON.parse(fetchEndpoint.mock.lastCall?.[1].body)).toEqual({ enabled: false, repository: "sample/test-repo" });

  await relay.findByText("connectors.composio_saved");
  fireEvent.click(relay.getByRole("button", { name: "connectors.composio_clear_credentials" }));
  expect(JSON.parse(fetchEndpoint.mock.lastCall?.[1].body)).toEqual({ enabled: false, clear_credentials: true });
  await waitFor(() => expect(relay.queryByRole("button", { name: "connectors.composio_clear_credentials" })).toBeNull());
});
