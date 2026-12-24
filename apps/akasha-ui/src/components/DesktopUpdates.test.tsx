// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import { DesktopUpdateBanner, DesktopUpdateSettings, useDesktopUpdates } from "./DesktopUpdates";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class { onmessage = vi.fn(); },
}));

const mockedInvoke = vi.mocked(invoke);
const offer = {
  kind: "download", version: "0.13.3", package: "akasha-full-windows-x86_64-cuda.zip", channel: "stable",
  releaseUrl: "https://github.com/azerothl/Akasha_app/releases/tag/v0.13.3", size: 12_345_678,
};
const prefs = "akasha_desktop_update_preferences";

function Harness() {
  const update = useDesktopUpdates(3876, true);
  return <><DesktopUpdateBanner update={update} en /><DesktopUpdateSettings update={update} en /></>;
}

function fakeIPC(log: string[]) {
  mockedInvoke.mockImplementation(async (command, args) => {
    log.push(command);
    if (command === "check_desktop_release") return offer as never;
    if (command === "download_desktop_update") {
      expect(args).toMatchObject({ version: offer.version, port: 3876 });
      expect(args).not.toHaveProperty("url");
      return { directory: "/verified", filename: "verified-update.zip" } as never;
    }
    if (command === "open_path_in_explorer") {
      expect(args).toEqual({ path: "/verified" });
      return null as never;
    }
    throw new Error(`Unexpected IPC: ${command}`);
  });
}

afterEach(() => {
  cleanup();
  localStorage.clear();
  mockedInvoke.mockReset();
  vi.useRealTimers();
});

it("checks at startup and periodically, and requires an explicit download by default", async () => {
  vi.useFakeTimers();
  const log: string[] = [];
  fakeIPC(log);
  render(<Harness />);
  await act(() => vi.advanceTimersByTimeAsync(1000));
  const banner = within(screen.getByRole("region", { name: "Akasha Desktop update available" }));
  expect(banner.getByText(offer.package)).toBeDefined();
  expect(log).toEqual(["check_desktop_release"]);
  await act(() => vi.advanceTimersByTimeAsync(6 * 60 * 60 * 1000));
  expect(log).toEqual(["check_desktop_release", "check_desktop_release"]);
  await act(async () => { fireEvent.click(banner.getByRole("button", { name: "Download update" })); });
  expect(banner.getByText(/Archive verified. It has not been installed/)).toBeDefined();
  await act(async () => { fireEvent.click(banner.getByRole("button", { name: "Show verified archive" })); });
  expect(log).toEqual(["check_desktop_release", "check_desktop_release", "download_desktop_update", "open_path_in_explorer"]);
  fireEvent.click(banner.getByRole("button", { name: "Later" }));
  expect(screen.queryByRole("region", { name: "Akasha Desktop update available" })).toBeNull();
});

it("persists preferences, checks manually when disabled, and only downloads once with opt-in", async () => {
  vi.useFakeTimers();
  localStorage.setItem(prefs, JSON.stringify({ check: false, download: false }));
  const log: string[] = [];
  fakeIPC(log);
  render(<Harness />);
  await act(() => vi.advanceTimersByTimeAsync(6 * 60 * 60 * 1000 + 1000));
  expect(log).toEqual([]);
  const settings = within(screen.getByRole("group", { name: "Akasha Desktop updates" }));
  fireEvent.click(settings.getByRole("checkbox", { name: /Download verified updates automatically/ }));
  expect(JSON.parse(localStorage.getItem(prefs)!)).toEqual({ check: false, download: true });
  const button = settings.getByRole("button", { name: "Check for updates" });
  await act(async () => { fireEvent.click(button); });
  await act(async () => { fireEvent.click(button); });
  expect(log).toEqual(["check_desktop_release", "download_desktop_update", "check_desktop_release"]);
  expect(settings.getByText(/Archive verified. It has not been installed/)).toBeDefined();
});

it("notifies without guessing a CPU or CUDA archive when the daemon cannot provide its variant", async () => {
  vi.useFakeTimers();
  localStorage.setItem(prefs, JSON.stringify({ check: true, download: true }));
  const log: string[] = [];
  mockedInvoke.mockImplementation(async (command, args) => {
    log.push(command);
    if (command === "check_desktop_release") return {
      kind: "notice", version: offer.version, releaseUrl: offer.releaseUrl, channel: offer.channel,
    } as never;
    if (command === "open_url") {
      expect(args).toEqual({ url: offer.releaseUrl });
      return null as never;
    }
    throw new Error(`Unexpected IPC: ${command}`);
  });
  render(<Harness />);
  await act(() => vi.advanceTimersByTimeAsync(1000));
  const banner = within(screen.getByRole("region", { name: "Akasha Desktop update available" }));
  expect(banner.getByText(offer.version)).toBeDefined();
  expect(banner.getByText(/could not verify a compatible package/)).toBeDefined();
  expect(banner.queryByRole("button", { name: "Download update" })).toBeNull();
  expect(banner.queryByText(offer.package)).toBeNull();
  await act(async () => { fireEvent.click(banner.getByRole("button", { name: "Release and installation notes" })); });
  expect(log).toEqual(["check_desktop_release", "open_url"]);
});
