import { defineConfig } from "@playwright/test";
import base from "./playwright.human-replies.config";

// Production UI with isolated IPC fixtures; no live daemon, model or account.
export default defineConfig({
  ...base,
  testMatch: [
    "chat-history.spec.ts",
    "human-replies.spec.ts",
    "preview-smoke.spec.ts",
    "consumer-home.ui.ts",
    "free-models.spec.ts",
  ],
});
