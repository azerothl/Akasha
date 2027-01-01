import { expect, test, type Page } from "@playwright/test";

type Options = { desktop?: boolean; auto?: boolean; updateChanged?: boolean; active?: boolean;
  archive?: string; notice?: boolean; noAuto?: boolean; disabled?: boolean; optedIn?: boolean;
  installed?: string; remote?: string; previousFailure?: boolean;
  mismatch?: boolean; recovery?: boolean; portable?: boolean; failOnce?: boolean; stale?: boolean };
type Fixture = {
  catalogue: boolean[]; transfers: boolean[];
  state: string; installCalls: number; automatic: boolean; checks: boolean[]; version: string; opens: string[]; polls: number;
  preferences: { auto_check: boolean; auto_download: boolean; auto_install: boolean; channel: string };
};
declare global {
  interface Window { __runtimeUpdateFixture: Fixture }
}
const fixture = (page: Page) => page.evaluate(() => window.__runtimeUpdateFixture);

async function setup(page: Page, initialState = "ready", options: Options = {}) {
  // The standalone suite uses the HTTP transport. The CI privacy build uses
  // native IPC for health and tasks. Both must see the same daemon activity.
  const tasks = options.active ? [{ id: "busy", status: "running" }] : [];
  await page.addInitScript(({ state, options, tasks }) => {
    localStorage.setItem("akasha_setup_wizard_done", "1");
    localStorage.setItem("akasha_onboarding_dismissed", "1");
    localStorage.setItem("akasha_locale", "fr");
    if (options.optedIn) localStorage.setItem("akasha_portable_background_download", "true");
    const checkedAt = new Date(options.stale ? 0 : Date.now()).toISOString();
    const fixture: Fixture = { catalogue: [], transfers: [], state, installCalls: 0, automatic: false, checks: [], version: options.remote ?? "1.1.0", opens: [], polls: 0,
      preferences: { auto_check: !options.disabled, auto_download: true, auto_install: !!options.auto, channel: "stable" } };
    Object.assign(window, {
      __runtimeUpdateFixture: fixture,
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        invoke: async (command: string, args?: { confirmed?: boolean; automatic?: boolean; download?: boolean;
          preferences?: Fixture["preferences"]; version?: string; port?: number; url?: string; path?: string; fingerprint?: string }) => {
          if (command === "get_daemon_launch_config") return { port: 3876 };
          if (command === "check_health") return { ok: true, port: 3876 };
          if (command === "get_tasks") return { tasks };
          if (command === "get_app_version") return options.installed ?? "1.0.0";
          if (command === "open_url" && args?.url) { fixture.opens.push(args.url); return; }
          if (command === "check_portable_release") {
            fixture.catalogue.push(!!args?.automatic);
            return { kind: options.notice ? "notice" : "download", version: fixture.version, channel: "stable",
              releaseUrl: "https://github.com/azerothl/Akasha_app/releases/tag/v" + fixture.version,
              package: options.archive, size: 2097152, fingerprint: "a".repeat(64) };
          }
          if (command === "download_portable_update") {
            fixture.transfers.push(!!args?.automatic);
            if (args?.version !== fixture.version || args?.fingerprint !== "a".repeat(64) || args?.port !== 3876)
              throw new Error("Missing or stale archive confirmation");
            if (options.failOnce && fixture.transfers.length === 1) throw new Error("SHA-256 mismatch");
            return { directory: "/cache/verified-desktop-updates", filename: "verified-" + options.archive };
          }
          if (command === "open_path" && args?.path) { fixture.opens.push(args.path); return; }
          if (command === "get_update_status") fixture.polls++;
          if (command === "get_update_status" && options.portable) return {
            portable_package: options.archive, portable_automatic: !options.noAuto,
            remote_version: fixture.version, download_url: "https://example.invalid/untrusted.exe",
            runtime_update: { supported: false, preferences: fixture.preferences },
          };
          if (command === "get_update_status") return {
            remote_version: "1.0.0", runtime_update: {
              supported: true, installed_version: "1.0.0", remote_version: fixture.version, state: fixture.state,
              updated_at: checkedAt,
              error: options.previousFailure && fixture.state === "ready" ? "Previous installation failed. Retry manually. Timeout" : "",
              preferences: fixture.preferences, desktop: options.desktop, progress: 42, notes: "Notes de test",
              channel: options.mismatch ? "preview" : fixture.preferences.channel, recovery_required: options.recovery,
            },
          };
          if (command === "set_update_preferences" && args?.preferences) {
            fixture.preferences = args.preferences;
            return fixture.preferences;
          }
          if (command === "check_runtime_update") {
            fixture.checks.push(!!args?.download);
            fixture.state = args?.download ? "ready" : "available";
            if (options.updateChanged) fixture.version = "1.2.0";
            return fixture.state;
          }
          if (command === "install_runtime_update") {
            if (args?.confirmed !== true || args.version !== fixture.version || args.port !== 3876)
              throw new Error("Missing or stale confirmation");
            fixture.installCalls++;
            fixture.automatic = !!args.automatic;
            if (fixture.installCalls === 1 && options.failOnce) throw new Error("Installation refusée");
            fixture.state = "applying";
            return "Scheduled";
          }
          throw new Error(`Unmocked IPC: ${command}`);
        },
      },
    });
  }, { state: initialState, options, tasks });
  await page.route("**/__e2e_daemon/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    const json = path.endsWith("/api/tasks") ? { tasks }
      : path.endsWith("/api/notes") ? { notes: [] } : { status: "ok" };
    await route.fulfill({ json });
  });
  await page.goto("/");
}

test("runtime update requires consent and prevents duplicate installs", async ({ page }) => {
  await setup(page);
  const button = page.getByRole("button", { name: "Installer et redémarrer le moteur" });
  await expect(button).toBeEnabled();
  page.once("dialog", (dialog) => dialog.dismiss());
  await button.click();
  expect((await fixture(page)).installCalls).toBe(0);
  page.once("dialog", (dialog) => dialog.accept());
  await button.click();
  await expect(button).toBeDisabled();
  expect((await fixture(page)).installCalls).toBe(1);
});

test("background downloads cannot be installed until ready", async ({ page }) => {
  await setup(page, "downloading");
  const button = page.getByRole("button", { name: "Installer et redémarrer le moteur" });
  await expect(button).toBeDisabled();
  await expect(page.getByText("Téléchargement des fichiers modifiés en arrière-plan…")).toBeVisible();
  await expect(page.getByRole("progressbar", { name: "Télécharger" })).toHaveAttribute("value", "42");
  await page.evaluate(() => { window.__runtimeUpdateFixture.state = "ready"; });
  await expect(button).toBeEnabled({ timeout: 10000 });
});

test("available desktop release stages and installs exactly the version confirmed", async ({ page }) => {
  await setup(page, "available", { desktop: true });
  await page.getByText("Notes de version", { exact: true }).click();
  await expect(page.getByText("Notes de test")).toBeVisible();
  page.once("dialog", dialog => dialog.accept());
  await page.getByRole("button", { name: "Télécharger et installer" }).click();
  await expect.poll(() => fixture(page)).toMatchObject({ checks: [true], installCalls: 1, automatic: false });
});

test("consent does not carry over to another release", async ({ page }) => {
  await setup(page, "available", { desktop: true, updateChanged: true });
  page.once("dialog", dialog => dialog.accept());
  await page.getByRole("button", { name: "Télécharger et installer" }).click();
  await expect(page.locator(".update-banner strong")).toHaveText("1.2.0");
  expect((await fixture(page)).installCalls).toBe(0);
});

test("opt-in is honored at untouched desktop startup", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true });
  await expect.poll(() => fixture(page), { timeout: 10000 }).toMatchObject({ installCalls: 1, automatic: true });
});

test("re-check a stale cache once before allowing an automatic restart", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true, stale: true });
  await expect.poll(async () => (await fixture(page)).polls).toBeGreaterThan(1);
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(2);
  expect(await fixture(page)).toMatchObject({ installCalls: 0, checks: [true] });
});

test("standalone client does not try to replace another installation", async ({page}) => {
  await setup(page, "ready", { desktop: false });
  await expect(page.locator(".update-banner")).toContainText("akasha update install");
  await expect(page.locator(".update-banner-download-btn")).toHaveCount(0);
});

test("a draft blocks restart, even after the initial window of inactivity", async ({ page }) => {
  await setup(page, "downloading", { desktop: true, auto: true });
  await page.locator("#panel-chat textarea").first().fill("Un brouillon");
  await page.evaluate(() => { window.__runtimeUpdateFixture.state = "ready"; });
  await expect(page.getByText("Les fichiers modifiés sont téléchargés et vérifiés.", { exact: false })).toBeVisible({ timeout: 10000 });
  await expect(page.getByRole("button", { name: "Installer et redémarrer Akasha" })).toBeDisabled();
  expect((await fixture(page)).installCalls).toBe(0);
});

test("a running task blocks a restart", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true, active: true });
  await expect(page.getByRole("button", { name: "Installer et redémarrer Akasha" })).toBeDisabled();
  await expect(page.getByText(/attend la fin de l’activité/)).toBeVisible();
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(1);
  expect((await fixture(page)).installCalls).toBe(0);
});

test("later persists across polls and manual check restores the notification", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true });
  await page.getByRole("button", { name: "Plus tard" }).click();
  const first = (await fixture(page)).polls;
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(first);
  await expect(page.locator(".update-banner")).toHaveCount(0);
  await page.locator("#tab-settings").click();
  await page.getByRole("tab", { name: "Système", exact: true }).click();
  const settings = page.getByRole("region", { name: "Mises à jour", exact: true });
  await settings.getByRole("checkbox", { name: /Télécharger/ }).uncheck();
  await expect(settings.getByRole("checkbox", { name: /Installer/ })).toBeDisabled();
  await settings.getByRole("combobox").selectOption("preview");
  await expect.poll(() => fixture(page)).toMatchObject({ preferences: { channel: "preview", auto_install: false } });
  await settings.getByRole("button", { name: "Vérifier maintenant" }).click();
  await expect(page.getByRole("button", { name: "Télécharger et installer" })).toBeEnabled();
  expect(await fixture(page)).toMatchObject({ installCalls: 0, checks: [false] });
});

test("recovery requires manual approval even with automatic installation enabled", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true, recovery: true });
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(1);
  expect((await fixture(page)).installCalls).toBe(0);
  await expect(page.getByRole("button", { name: "Installer et redémarrer Akasha" })).toBeEnabled();
});

test("never offer a cached release from another channel", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true, mismatch: true });
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(1);
  await expect(page.locator(".update-banner")).toHaveCount(0);
  expect((await fixture(page)).installCalls).toBe(0);
});

test("an installation refusal leaves manual retry available", async ({ page }) => {
  await setup(page, "ready", { desktop: true, failOnce: true });
  const install = page.getByRole("button", { name: "Installer et redémarrer Akasha" });
  page.on("dialog", dialog => dialog.accept());
  await install.click();
  await expect(page.getByText(/Installation refusée/)).toBeVisible();
  await expect(install).toBeEnabled();
  await install.click();
  expect((await fixture(page)).installCalls).toBe(2);
});

test("portable updates only open the versioned project page", async ({ page }) => {
  await setup(page, "ready", { portable: true });
  await page.getByRole("button", { name: "Télécharger", exact: true }).click();
  expect(await fixture(page)).toMatchObject({
    installCalls: 0, opens: ["https://github.com/azerothl/Akasha_app/releases/tag/v1.1.0"],
  });
});

for (const remote of ["0.14.0", "v0.13.3"]) {
  test(`portable prerelease can open the newer stable release ${remote}`, async ({ page }) => {
    await setup(page, "ready", { portable: true, installed: "0.13.3-rc.1", remote });
    await expect(page.locator(".update-banner strong")).toHaveText(remote);
    await page.getByRole("button", { name: "Télécharger", exact: true }).click();
    expect((await fixture(page)).opens).toEqual([
      "https://github.com/azerothl/Akasha_app/releases/tag/v" + remote.replace(/^v/, ""),
    ]);
  });
}

for (const [installed, remote] of [
  ["0.13.3-rc.1", "0.13.2"], ["0.13.3", "0.13.3"], ["0.13.3-rc.1", "0.14.0-rc.2"],
  ["0.13.3-rc.1", "0.14.0/foo"], ["0.13.3-rc..1", "0.14.0"], ["0.13.3-rc.01", "0.14.0"],
]) {
  test(`portable feed rejects ${installed} → ${remote}`, async ({ page }) => {
    await setup(page, "ready", { portable: true, installed, remote });
    await page.locator("#tab-settings").click();
    await page.getByRole("tab", { name: "Système", exact: true }).click();
    await expect(page.locator(".update-settings fieldset")).toBeVisible();
    await expect(page.locator(".update-settings [role=status]")).toContainText(installed);
    await expect(page.locator(".update-banner")).toHaveCount(0);
    expect((await fixture(page)).opens).toEqual([]);
  });
}

test("manual retry honors one confirmation when preparation retains an earlier failure", async ({ page }) => {
  await setup(page, "failed", { desktop: true, previousFailure: true });
  await page.getByRole("button", { name: "Réessayer", exact: true }).click();
  page.once("dialog", dialog => dialog.accept());
  await page.getByRole("button", { name: "Télécharger et installer" }).click();
  await expect.poll(() => fixture(page)).toMatchObject({ checks: [false, true], installCalls: 1, automatic: false });
});

test("a previous failure still blocks unattended retries of the same version", async ({ page }) => {
  await setup(page, "ready", { desktop: true, auto: true, previousFailure: true });
  await expect(page.locator(".update-banner [role=alert]")).toContainText("Previous installation failed");
  const first = (await fixture(page)).polls;
  await expect.poll(async () => (await fixture(page)).polls, { timeout: 8000 }).toBeGreaterThan(first);
  expect((await fixture(page)).installCalls).toBe(0);
});

const linux = "akasha-full-linux-x86_64.zip";
const macArm = "akasha-full-macos-aarch64.zip";
const macIntel = "akasha-full-macos-x86_64.zip";

async function openUpdateSettings(page: Page) {
  await page.locator("#tab-settings").click();
  await page.getByRole("tab", { name: "Système", exact: true }).click();
  return page.locator(".update-settings");
}

test("Linux only downloads on request and opens the verified directory", async ({ page }) => {
  await setup(page, "ready", { portable: true, archive: linux });
  const banner = page.locator(".update-banner");
  await expect(banner).toContainText(linux + " (2 MiB)");
  expect((await fixture(page)).transfers).toEqual([]);
  await banner.getByRole("button", { name: "Télécharger" }).click();
  await expect(banner).toContainText("Archive vérifiée verified-" + linux);
  await banner.getByRole("button", { name: "Ouvrir le dossier" }).click();
  expect(await fixture(page)).toMatchObject({
    transfers: [false], opens: ["/cache/verified-desktop-updates"], installCalls: 0,
  });
});

test("macOS Apple Silicon downloads once after opt-in and never installs", async ({ page }) => {
  await setup(page, "ready", { portable: true, archive: macArm });
  await expect(page.locator(".update-banner")).toContainText(macArm);
  const settings = await openUpdateSettings(page);
  const checkbox = settings.getByRole("checkbox", { name: /Télécharger/ });
  await expect(checkbox).not.toBeChecked();
  await checkbox.check();
  await expect(page.locator(".update-banner")).toContainText("Archive vérifiée verified-" + macArm);
  await settings.getByRole("button", { name: "Vérifier maintenant" }).click();
  await expect.poll(async () => (await fixture(page)).catalogue).toContain(false);
  expect(await fixture(page)).toMatchObject({ transfers: [true], opens: [], installCalls: 0 });
});

for (const flag of ["disabled", "noAuto"] as const) {
  test("macOS Intel manual check remains available with " + flag, async ({ page }) => {
    await setup(page, "ready", { portable: true, archive: macIntel, [flag]: true, optedIn: true });
    const settings = await openUpdateSettings(page);
    await expect(settings.getByRole("checkbox", { name: /Télécharger/ })).toBeDisabled();
    await settings.getByRole("button", { name: "Vérifier maintenant" }).click();
    await expect(page.locator(".update-banner")).toContainText(macIntel);
    expect(await fixture(page)).toMatchObject({ catalogue: [false], transfers: [], installCalls: 0 });
    await page.locator(".update-banner").getByRole("button", { name: "Télécharger" }).click();
    await expect(page.locator(".update-banner")).toContainText("Archive vérifiée");
    expect((await fixture(page)).transfers).toEqual([false]);
  });
}

test("unverified release stays a page link even with background downloads enabled", async ({ page }) => {
  await setup(page, "ready", { portable: true, archive: linux, optedIn: true, notice: true });
  await expect.poll(async () => (await fixture(page)).catalogue).toContain(true);
  await page.locator(".update-banner").getByRole("button", { name: "Télécharger" }).click();
  expect(await fixture(page)).toMatchObject({
    opens: ["https://github.com/azerothl/Akasha_app/releases/tag/v1.1.0"], transfers: [], installCalls: 0,
  });
});

test("failed portable verification requires manual retry", async ({ page }) => {
  await setup(page, "ready", { portable: true, archive: linux, failOnce: true, optedIn: true });
  const banner = page.locator(".update-banner");
  await expect(banner.getByRole("alert")).toContainText("SHA-256");
  await expect(banner.getByRole("button", { name: "Ouvrir le dossier" })).toHaveCount(0);
  await banner.getByRole("button", { name: "Réessayer" }).click();
  await expect(banner).toContainText("Archive vérifiée");
  expect(await fixture(page)).toMatchObject({ transfers: [true, false], installCalls: 0 });
});
