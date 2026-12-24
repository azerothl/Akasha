import { expect, test, type Page } from "@playwright/test";

type DesktopMode = "off" | "manual" | "automatic" | "notice";

async function setup(page: Page, initialState = "ready", desktop: DesktopMode = "off") {
  await page.addInitScript(({ state, desktop }) => {
    localStorage.setItem("akasha_setup_wizard_done", "1");
    localStorage.setItem("akasha_onboarding_dismissed", "1");
    localStorage.setItem("akasha_locale", "fr");
    const fixture = { state, installCalls: 0, checks: 0, downloads: 0, opens: 0 };
    if (desktop === "automatic" || desktop === "notice") {
      localStorage.setItem("akasha_desktop_update_preferences", JSON.stringify({ check: true, download: true }));
    }
    const release = {
      version: "1.2.0", channel: "stable", releaseUrl: "https://github.com/azerothl/Akasha_app/releases/tag/v1.2.0",
    };
    const desktopOffer = desktop === "off" ? null : desktop === "notice"
      ? { ...release, kind: "notice" }
      : { ...release, kind: "download", package: "akasha-full-windows-x86_64-cuda.zip", size: 12_345_678 };
    Object.assign(window, {
      __runtimeUpdateFixture: fixture,
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        invoke: async (command: string, args?: { confirmed?: boolean; version?: string; path?: string }) => {
          if (command === "check_desktop_release") {
            fixture.checks++;
            return desktopOffer;
          }
          if (command === "download_desktop_update") {
            if (args?.version !== desktopOffer?.version) throw new Error("Unexpected Desktop release");
            fixture.downloads++;
            return { directory: "/verified", filename: "verified-desktop.zip" };
          }
          if (command === "open_path_in_explorer" && args?.path === "/verified") {
            fixture.opens++;
            return null;
          }
          if (command === "get_daemon_launch_config") return { port: 3876 };
          if (command === "get_app_version") return "1.0.0";
          if (command === "get_update_status") return {
            remote_version: "1.0.0", runtime_update: {
              supported: true, installed_version: "1.0.0", remote_version: "1.1.0", state: fixture.state,
            },
          };
          if (command === "install_runtime_update") {
            if (args?.confirmed !== true) throw new Error("Missing confirmation");
            fixture.installCalls++;
            fixture.state = "applying";
            return "Scheduled";
          }
          throw new Error(`Unmocked IPC: ${command}`);
        },
      },
    });
  }, { state: initialState, desktop });
  await page.route("**/__e2e_daemon/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    const json = path.endsWith("/api/tasks") ? { tasks: [] }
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
  expect(await page.evaluate(() => (window as unknown as { __runtimeUpdateFixture: { installCalls: number } }).__runtimeUpdateFixture.installCalls)).toBe(0);
  page.once("dialog", (dialog) => dialog.accept());
  await button.click();
  await expect(button).toBeDisabled();
  expect(await page.evaluate(() => (window as unknown as { __runtimeUpdateFixture: { installCalls: number } }).__runtimeUpdateFixture.installCalls)).toBe(1);
});

test("background downloads cannot be installed until ready", async ({ page }) => {
  await setup(page, "downloading");
  const button = page.getByRole("button", { name: "Installer et redémarrer le moteur" });
  await expect(button).toBeDisabled();
  await expect(page.getByText("Téléchargement des fichiers modifiés en arrière-plan…")).toBeVisible();
  await page.evaluate(() => { (window as unknown as { __runtimeUpdateFixture: { state: string } }).__runtimeUpdateFixture.state = "ready"; });
  await expect(button).toBeEnabled({ timeout: 10000 });
});

async function updateCounts(page: Page) {
  return page.evaluate(() => {
    const { checks, downloads, opens, installCalls } = (window as unknown as {
      __runtimeUpdateFixture: { checks: number; downloads: number; opens: number; installCalls: number };
    }).__runtimeUpdateFixture;
    return { checks, downloads, opens, installCalls };
  });
}

test("Desktop announces the exact edition and downloads only after consent", async ({ page }) => {
  await setup(page, "ready", "manual");
  const banner = page.getByRole("region", { name: "Mise à jour Akasha disponible" });
  await expect(banner.getByText("akasha-full-windows-x86_64-cuda.zip")).toBeVisible();
  expect((await updateCounts(page)).downloads).toBe(0);
  await banner.getByRole("button", { name: "Télécharger la mise à jour" }).click();
  await expect(banner.getByText(/Archive vérifiée. Elle n’a pas été installée/)).toBeVisible();
  await banner.getByRole("button", { name: "Afficher l’archive vérifiée" }).click();
  expect(await updateCounts(page)).toMatchObject({ downloads: 1, opens: 1, installCalls: 0 });
  await banner.getByRole("button", { name: "Plus tard" }).click();
  await expect(banner).toHaveCount(0);
});

test("opt-in Desktop download never installs, and disabling startup check leaves manual check available", async ({ page }) => {
  await setup(page, "ready", "automatic");
  const banner = page.getByRole("region", { name: "Mise à jour Akasha disponible" });
  await expect(banner.getByText(/Archive vérifiée. Elle n’a pas été installée/)).toBeVisible();
  expect(await updateCounts(page)).toMatchObject({ downloads: 1, opens: 0, installCalls: 0 });
  await page.getByRole("tab", { name: "Paramètres", exact: true }).click();
  await page.getByRole("tab", { name: "Système", exact: true }).click();
  const settings = page.getByRole("group", { name: "Mises à jour d’Akasha" });
  await settings.getByRole("checkbox", { name: "Vérifier automatiquement" }).uncheck();
  await expect(settings.getByRole("checkbox", { name: /Télécharger automatiquement/ })).toBeChecked();
  const before = (await updateCounts(page)).checks;
  await settings.getByRole("button", { name: "Rechercher des mises à jour" }).click();
  await expect.poll(async () => (await updateCounts(page)).checks).toBe(before + 1);
  expect(await updateCounts(page)).toMatchObject({ downloads: 1, installCalls: 0 });
});

test("an unknown Desktop edition still announces the release and never downloads", async ({ page }) => {
  await setup(page, "up_to_date", "notice");
  const banner = page.getByRole("region", { name: "Mise à jour Akasha disponible" });
  await expect(banner.getByText("1.2.0", { exact: true })).toBeVisible();
  await expect(banner.getByText(/n’a pas pu vérifier le paquet compatible/)).toBeVisible();
  await expect(banner.getByRole("button", { name: "Version et instructions d’installation" })).toBeVisible();
  await expect(banner.getByRole("button", { name: "Télécharger la mise à jour" })).toHaveCount(0);
  expect(await updateCounts(page)).toMatchObject({ downloads: 0, installCalls: 0 });
});
