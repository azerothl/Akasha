import { expect, it } from "vitest";
import { renderMarkdownStaticHtml } from "./MarkdownContent";

it("renders a source-linked diagram and table without trusting model HTML", () => {
  const html = renderMarkdownStaticHtml(
    "> **Projet** → Lire les notes [S1](<https://example.org/doc>)\n\n" +
    "| Critère | Projet |\n| --- | --- |\n| Usage | Lire |\n\n<script>alert(1)</script>",
  );
  expect(html).toContain("<svg");
  expect(html).toContain('href="https://example.org/doc"');
  expect(html).toContain("<table");
  expect(html).not.toContain("<script");
  expect(renderMarkdownStaticHtml("Une phrase simple.")).not.toContain("<svg");
});
