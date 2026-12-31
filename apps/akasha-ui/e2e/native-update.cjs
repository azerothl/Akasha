// Drives the packaged WebView2 window. There are no IPC overrides or network mocks.
const { chromium } = require("playwright");
const path = require("node:path");
const [endpoint, phase, version, output] = process.argv.slice(2);

async function run() {
  const browser = await chromium.connectOverCDP(endpoint, { timeout: 15000 });
  try {
    const page = browser.contexts().flatMap(c => c.pages()).find(p => p.url().includes("tauri.localhost"));
    if (!page) throw new Error("Missing packaged Tauri window");
    const actual = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_app_version"));
    if (actual !== version) throw new Error("Unexpected desktop version " + actual);
    if (phase === "optin" || phase === "manual-settings") {
      // Start from an existing, onboarded profile. Set consent via the actual UI.
      await page.evaluate(() => {
        localStorage.setItem("akasha_setup_wizard_done", "1");
        localStorage.setItem("akasha_onboarding_dismissed", "1");
        localStorage.setItem("akasha_locale", "fr");
      });
      await page.reload();
      await page.locator("#tab-settings").click();
      await page.getByRole("tab", { name: "Système", exact: true }).click();
      const settings = page.locator(".update-settings");
      const optIn = settings.getByRole("checkbox", { name: /Installer/ });
      if (await optIn.isChecked()) throw new Error("Auto-install must default to off");
      // The controlled checkbox reflects the persisted daemon response, asynchronously.
      const auto = phase === "optin";
      await (auto ? optIn : settings.getByRole("checkbox", { name: /Télécharger/ })).click();
      await page.waitForFunction(count => document.querySelectorAll(".update-settings input:checked").length === count,
        auto ? 3 : 1);
      if (await optIn.isChecked() !== auto) throw new Error(await settings.innerText());
      await settings.screenshot({path: path.join(output, "preferences.png")});
      await page.locator("#tab-chat").click();
    } else if (phase === "manual" || phase === "retry") {
      if (phase === "retry") {
        await page.locator(".update-banner [role=alert]").waitFor();
        await page.screenshot({path: path.join(output, "interrupted.png")});
        await page.getByRole("button", {name: "Réessayer", exact: true}).click();
      }
      const button = page.getByRole("button", {name: "Télécharger et installer", exact: true});
      await button.waitFor();
      await page.locator(".update-banner summary").click();
      await page.getByText("Qualification locale Desktop", {exact: true}).waitFor();
      page.once("dialog", dialog => dialog.accept());
      await button.click();
    } else if (phase === "offer") {
      const banner = page.locator(".update-banner");
      await banner.waitFor({ timeout: 60000 });
      console.log(await banner.innerText());
    } else if (phase === "rollback") {
      await page.locator("#tab-chat").waitFor();
      await page.locator(".update-banner [role=alert]").waitFor();
    } else {
      await page.locator("#tab-chat").waitFor();
      await page.waitForFunction(() => !document.querySelector(".update-banner"));
      await page.locator("#tab-settings").click();
      await page.getByRole("tab", { name: "Système", exact: true }).click();
      await page.locator(".update-settings").getByText("Akasha " + version, {exact: false}).first().waitFor();
      await page.locator(".update-settings").scrollIntoViewIfNeeded();
    }
    await page.screenshot({path: path.join(output, phase + ".png"),timeout: 5000});
    console.log("Native client", phase, actual);
  } catch (error) {
    const page = browser.contexts().flatMap(c => c.pages()).find(p => p.url().includes("tauri.localhost"));
    if (page) {
      console.error(await page.locator(".update-settings, .update-banner").allTextContents());
      await page.screenshot({path: path.join(output, phase + "-failure.png"), timeout: 3000}).catch(() => {});
    }
    throw error;
  } finally {
    await browser.close();
  }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
