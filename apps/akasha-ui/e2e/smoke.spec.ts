import { expect, test } from "@playwright/test";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

function workspaceRoot(): string {
  return path.join(__dirname, "..", "..", "..");
}

function screenshotsDir(): string {
  const dir = path.join(workspaceRoot(), "docs", "screenshots");
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

test.describe("Akasha UI (E2E build)", () => {
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      try {
        localStorage.setItem("akasha_onboarding_dismissed", "1");
        localStorage.setItem("akasha_setup_wizard_done", "1");
      } catch {
        /* ignore */
      }
    });
  });

  test("daemon health and chat shell", async ({ page }) => {
    await page.goto("/");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator(".status-dot.connected")).toBeVisible();
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-chat.png"),
      fullPage: true,
    });
  });

  test("documentation tab loads markdown from daemon", async ({ page }) => {
    await page.goto("/#/docs");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator('[aria-labelledby="tab-docs"]')).toBeVisible();
    await expect(page.locator(".doc-markdown")).toBeVisible({ timeout: 120_000 });
    const navCount = await page.locator(".doc-nav").count();
    if (navCount > 0) {
      await expect(page.locator(".doc-nav")).toBeVisible();
    }
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-docs.png"),
      fullPage: true,
    });
  });

  test("compare panel screenshot", async ({ page }) => {
    await page.goto("/#/compare");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-compare")).toBeVisible({ timeout: 60_000 });
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-compare.png"),
      fullPage: true,
    });
  });

  for (const gpu of [false, true]) {
    test(`cookbook starts Rbitnet ${gpu ? "CUDA" : "CPU"} and distinguishes model readiness`, async ({ page }) => {
      let starts = 0;
      await page.route("**/__e2e_daemon/api/cookbook/recommendations", route =>
        route.fulfill({ json: { local_runtimes: {
          rbitnet: { running: starts > 0, can_start: true, cuda_selected: gpu, cli_installed: starts > 0, ready: false },
        } } }),
      );
      await page.route("**/__e2e_daemon/api/cookbook/local/rbitnet/start", route => {
        expect(route.request().method()).toBe("POST");
        starts++;
        return route.fulfill({ json: { ok: true } });
      });
      await page.goto("/#/cookbook");
      const status = page.locator(".cookbook-runtime-status");
      await status.getByRole("button", { name: gpu ? /Rbitnet .*CUDA/ : /Rbitnet \(CPU\)/ }).click();
      await expect(status).toContainText(/modèle indisponible|model unavailable/);
      await expect(status.getByRole("button")).toHaveCount(0);
      expect(starts).toBe(1);
    });
  }

  for (const size of ["1B", "3B", "35B-A3B"]) {
    test(`cookbook installs Rbitnet ${size} before enabling chat`, async ({ page }) => {
      const qwen = size === "35B-A3B";
      const model = qwen ? "rbitnet-qwen4exp" : "rbitnet-llama";
      let started = false;
      const routed: string[] = [];
      await page.route("**/__e2e_daemon/api/cookbook/recommendations", route =>
        route.fulfill({ json: { local_runtimes: { rbitnet: {
          running: started, ready: started, can_start: true, cuda_selected: true, default_system: true,
          auto_model: { size: qwen ? size : "3B", cuda: true, cached: false, remaining: { "35B-A3B": 23410087642 } },
          models: started ? [model] : [],
        } } } }),
      );
      await page.route("**/__e2e_daemon/api/cookbook/local/rbitnet/start", route => {
        expect(route.request().postDataJSON()).toEqual({ auto_model: size });
        started = true;
        return route.fulfill({ json: { ok: true } });
      });
      await page.route("**/__e2e_daemon/api/router/route", route => {
        expect(started).toBe(true);
        expect(route.request().postDataJSON()).toEqual({
          category: expect.stringMatching(/^(conversation|system)$/), role: "primary", provider: "bitnet", model,
        });
        routed.push(route.request().postDataJSON().category);
        return route.fulfill({ json: { ok: true } });
      });
      await page.goto("/#/cookbook");
      const status = page.locator(".cookbook-runtime-status");
      await expect(status.getByRole("combobox")).toHaveValue(qwen ? size : "3B");
      if (qwen) {
        await expect(status).toContainText(/Qwen4 35B A3B · 23[.,]41/);
        await expect(status).toContainText(/Hybrid CUDA|CUDA hybride/);
      }
      if (size === "1B") await status.getByRole("combobox").selectOption(size);
      if (!qwen) await expect(status).toContainText(`Llama 3.2 ${size}`);
      await status.getByRole("button", { name: /Rbitnet .*CUDA/ }).click();
      await page.getByRole("button", { name: /Ouvrir le chat|Open chat/ }).click();
      expect(routed).toEqual(["conversation", "system"]);
      await expect(page.locator("#panel-chat")).toBeVisible();
    });
  }

  for (const sameProfile of [true, false]) {
    test(`cookbook resumes Rbitnet only on matching profile (${sameProfile})`, async ({ page }) => {
      await page.addInitScript(() => localStorage.setItem("akasha.rbitnet.pending.v1",
        JSON.stringify({ profile: "original", size: "1B", useSystem: false })));
      let starts = 0;
      const routes: string[] = [];
      await page.route("**/__e2e_daemon/", route => route.fulfill({ json: { status: "ok" } }));
      await page.route("**/__e2e_daemon/api/cookbook/recommendations", route =>
        route.fulfill({ json: { local_runtimes: { rbitnet: {
          profile_id: sameProfile ? "original" : "other", default_system: true, can_start: true,
          auto_model: { size: "3B", cuda: true, cached: false },
          ready: starts > 0, running: starts > 0, models: starts ? ["rbitnet-llama"] : [],
        } } } }));
      await page.route("**/__e2e_daemon/api/cookbook/local/rbitnet/start", route => {
        expect(route.request().postDataJSON()).toEqual({ auto_model: "1B" });
        starts++;
        return route.fulfill({ json: { ok: true } });
      });
      await page.route("**/__e2e_daemon/api/router/route", route => {
        routes.push(route.request().postDataJSON().category);
        return route.fulfill({ json: { ok: true } });
      });
      await page.goto("/");
      if (sameProfile) {
        await expect(page.getByRole("button", { name: /Ouvrir le chat|Open chat/ })).toBeVisible();
        await expect.poll(() => page.evaluate(() => localStorage.getItem("akasha.rbitnet.pending.v1"))).toBeNull();
        expect(starts).toBe(1);
        expect(routes).toEqual(["conversation"]);
      } else {
        await expect(page.locator(".cookbook-runtime-status select")).toHaveValue("3B");
        expect(starts).toBe(0);
        expect(routes).toEqual([]);
      }
    });
  }

  test("cookbook models screenshot", async ({ page }) => {
    await page.goto("/#/cookbook");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-cookbook")).toBeVisible({ timeout: 60_000 });
    await expect(page.locator(".cookbook-panel-tabs button").first()).toHaveClass(/active/);
    await expect(page.locator(".cookbook-panel")).toBeVisible();
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-cookbook-models.png"),
      fullPage: true,
    });
  });

  test("cookbook recipes screenshot", async ({ page }) => {
    await page.goto("/#/cookbook");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-cookbook")).toBeVisible({ timeout: 60_000 });
    await page.locator(".cookbook-panel-tabs button").nth(1).click({ force: true });
    await expect(page.locator(".cookbook-panel")).toBeVisible();
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-cookbook-recipes.png"),
      fullPage: true,
    });
  });

  test("cookbook panel screenshot", async ({ page }) => {
    await page.goto("/#/cookbook");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-cookbook")).toBeVisible({ timeout: 60_000 });
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-cookbook.png"),
      fullPage: true,
    });
  });

  test("research panel screenshot", async ({ page }) => {
    await page.goto("/#/research");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-research")).toBeVisible({ timeout: 60_000 });
    await expect(page.locator("#panel-research")).not.toHaveAttribute("hidden");
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-research.png"),
      fullPage: true,
    });
  });

  test("mission panel screenshot", async ({ page }) => {
    await page.goto("/#/mission");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator('[aria-labelledby="tab-mission"]')).toBeVisible({ timeout: 60_000 });
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-mission.png"),
      fullPage: true,
    });
  });

  test("notes panel screenshot", async ({ page }) => {
    await page.goto("/#/notes");
    await expect(page.locator(".daemon-status-ok")).toBeVisible({ timeout: 120_000 });
    await expect(page.locator("#panel-notes")).toBeVisible({ timeout: 60_000 });
    await page.screenshot({
      path: path.join(screenshotsDir(), "ui-notes.png"),
      fullPage: true,
    });
  });
});
