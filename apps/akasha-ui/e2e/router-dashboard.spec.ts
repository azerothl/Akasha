import { expect, test } from "@playwright/test";

for (const width of [1280, 390]) {
  test(`router activity and period filters at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await page.addInitScript(() => {
      localStorage.setItem("akasha_setup_wizard_done", "1");
      localStorage.setItem("akasha_onboarding_dismissed", "1");
      localStorage.setItem("akasha_locale", "fr");
      localStorage.setItem("akasha_ui_mode", "expert");
      Object.assign(window, { __TAURI_INTERNALS__: {
        invoke: async (command: string, args: { period?: string; dashboard?: boolean }) => {
          if (command === "check_health") return { ok: true, port: 3876 };
          if (command === "get_tasks") return { tasks: [] };
          if (command === "get_sessions") return { sessions: [] };
          if (command === "free_models_control") return { enabled: false, catalog: { openrouter: { models: [] }, huggingface: { models: [] } } };
          if (command === "get_router_metrics" && args.dashboard) {
            const counts = args.period === "week" ? [10, 4, 8, 24, 20, 32, 14] : Array(24).fill(2);
            const total = counts.reduce((a, b) => a + b, 0);
            const successes = total - counts.length;
            const history = counts.map(n => [n, n - 1, (n - 1) * 150]);
            const other = { total_requests: 1, successful_requests: 0, failed_requests: 1,
              total_tokens: 0, total_latency_ms: 0, fallback_triggered: 0, fallback_success: 0 };
            const failures = counts.map((_, i) => [i === 0 ? 1 : 0, 0, 0]);
            if (args.period === "month") {
              return { live_only: true, history: [], start: null, step: 86400, end: 1797800000,
                models: { "local::demo": other } };
            }
            return {
              end: 1797800000, step: counts.length === 7 ? 86400 : 3600, start: null,
              history: history.map(([n,s,t], i) => [n + 2 * failures[i][0], s, t]),
              history_by_model: { "local::demo": history, "local::small": failures, "cloud::demo": failures },
              models: { "local::demo": {
                total_requests: total, successful_requests: successes, failed_requests: counts.length,
                total_tokens: successes * 150, total_latency_ms: successes * 340,
                fallback_triggered: 0, fallback_success: 0,
              }, "local::small": other, "cloud::demo": other },
            };
          }
          return {};
        },
        transformCallback: () => 1, unregisterCallback: () => {},
      } });
    });
    await page.goto("/#/router");
    const panel = page.locator("#panel-router");
    const provider = panel.getByRole("combobox", { name: "Fournisseur" });
    const model = panel.getByRole("combobox", { name: "Modèle" });
    const requests = panel.locator(".router-cards strong").first();
    await expect(requests).toHaveText("114");
    await provider.selectOption("local");
    await expect(requests).toHaveText("113");
    await expect(model.locator("option")).toHaveCount(3);
    await panel.getByRole("slider").press("Home");
    await expect(panel.locator(".router-legend b").first()).toHaveText("11");
    await model.selectOption("local::demo");
    await expect(requests).toHaveText("112");
    await expect(panel.locator(".router-legend b").first()).toHaveText("10");
    await provider.selectOption("cloud");
    await expect(model).toHaveValue("");
    await expect(requests).toHaveText("1");
    await expect(panel.locator(".router-legend b").first()).toHaveText("1");
    await panel.getByText("Effacer les filtres").click();
    await expect(requests).toHaveText("114");
    await model.selectOption("local::demo");
    await panel.getByRole("slider").press("End");
    await expect(panel.locator(".router-cards")).toContainText("340 ms");
    await expect.poll(() => panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    await expect(panel.locator(".free-models-settings")).toBeVisible();
    await page.screenshot({ path: `test-results/router-${width}.png` });
    await panel.getByRole("slider").press("ArrowLeft");
    await expect(panel.locator(".router-legend")).toContainText("32");
    await panel.locator("select#router-metrics-period").selectOption("day");
    await expect(panel.locator(".router-cards")).toContainText("48");
    await panel.locator(".router-breakdown summary").click();
    await expect(panel.locator(".metrics-table")).toContainText("local::demo");
    await panel.locator("#router-metrics-period").selectOption("month");
    await expect(panel.getByText(/Historique indisponible/)).toBeVisible();
    await expect(requests).toHaveText("1");
    await expect(panel.locator(".router-dashboard svg")).toHaveCount(0);
    await panel.locator("#router-metrics-period").selectOption("week");
    await expect(requests).toHaveText("112");
    await expect(panel.getByText(/Historique indisponible/)).toHaveCount(0);
    await expect(panel.getByRole("slider")).toBeVisible();
  });
}
