import { createRequire } from 'node:module';
import fs from 'node:fs/promises';
import path from 'node:path';
const { chromium } = createRequire(path.join(process.cwd(), 'package.json'))('playwright');

const { Q74_CDP_PORT: cdp, Q74_EVIDENCE: evidence } = process.env;
if (!/^\d+$/.test(cdp ?? '') || Number(cdp) < 1024 || Number(cdp) > 65535 || !evidence) {
  throw new Error('Missing local qualification parameters');
}
const endpoint = `http://127.0.0.1:${cdp}`;
const browser = await chromium.connectOverCDP(endpoint, { timeout: 20_000 });
try {
  const localPages = browser.contexts().flatMap(c => c.pages()).filter(page => {
    const url = new URL(page.url());
    return (['http:', 'https:'].includes(url.protocol) && url.hostname === 'tauri.localhost') ||
      (url.protocol === 'tauri:' && url.hostname === 'localhost');
  });
  if (localPages.length !== 1) throw new Error('Expected exactly one installed Tauri WebView page');
  const [page] = localPages;
  const dialog = page.locator('.onboarding-stepped[role=dialog], [role=dialog]:has(.onboarding-stepped)');
  await dialog.waitFor({ state: 'visible', timeout: 45_000 });
  await page.screenshot({ path: path.join(evidence, 'wizard-start.png') });
  const button = dialog.getByRole('button', { name: /^(send test message|send the test message|envoyer le message test)$/i });
  const next = dialog.getByRole('button', { name: /^(next|suivant)$/i });
  for (let count = 0; count <= 4 && !(await button.isVisible()); count++) {
    await next.click({ timeout: 20_000 });
  }
  await button.waitFor({ state: 'visible', timeout: 10_000 });
  const reply = dialog.locator('pre[role=status].onboarding-doctor-output');
  if (await reply.isVisible()) throw new Error('Refusing to count an existing reply');
  await button.click({ timeout: 20_000 });
  await reply.waitFor({ state: 'visible', timeout: 330_000 });
  const answer = (await reply.innerText()).trim();
  if (!answer || answer.length > 500 || !/\b(hello|hi|bonjour|salut)\b/i.test(answer)) {
    throw new Error('First message did not render a plausible greeting');
  }
  await page.screenshot({ path: path.join(evidence, 'wizard-first-reply.png') });
  await fs.writeFile(path.join(evidence, 'rendered-reply.json'), JSON.stringify({ answer, realWizardClick: true, source: page.url() }) + '\n');
} finally {
  await browser.close();
}
