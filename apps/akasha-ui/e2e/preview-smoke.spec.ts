import { expect, test } from "@playwright/test";

test("the lazy preview consumes the local report only after the iframe loads", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("akasha_research_preview_test", "<h2>Fiche synthétique</h2>");
  });
  await page.goto("/#/research-preview?key=test");
  await expect(page.frameLocator("iframe").getByRole("heading")).toHaveText("Fiche synthétique");
  await expect.poll(() => page.evaluate(() => localStorage.getItem("akasha_research_preview_test"))).toBeNull();
});
