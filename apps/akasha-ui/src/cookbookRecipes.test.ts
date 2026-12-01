import { describe, expect, it } from "vitest";
import compareDocuments from "../../../spec/cookbook/recipes/rag/compare-documents.json";
import extractDeadlines from "../../../spec/cookbook/recipes/prompts/extract-deadlines.json";
import meetingNotes from "../../../spec/cookbook/recipes/prompts/meeting-notes-summary.json";
import {
  buildRecipePrompt,
  categoryLabel,
  defaultVariableValues,
  filterRecipeSummaries,
  exportRecipe,
  substitutePromptTemplate,
  type CookbookRecipe,
  type RecipeSummary,
} from "./cookbookRecipes";

describe("cookbookRecipes", () => {
  it("substitutes prompt template variables", () => {
    const out = substitutePromptTemplate("Hello {name}, task: {task}", { name: "Ada", task: "test" });
    expect(out).toBe("Hello Ada, task: test");
  });

  it("builds recipe prompt from template and defaults", () => {
    const prompt = buildRecipePrompt(
      {
        id: "x",
        category: "prompts",
        tags: [],
        difficulty: "beginner",
        last_reviewed: "2026-06-08",
        locales: { en: { title: "T", summary: "S", steps_md: "" }, fr: { title: "T", summary: "S", steps_md: "" } },
        prompt_template: "Do {task}",
        variables: [{ key: "task", label_en: "Task", label_fr: "Tâche", default: "something" }],
      },
      defaultVariableValues({
        id: "x",
        category: "prompts",
        tags: [],
        difficulty: "beginner",
        last_reviewed: "2026-06-08",
        locales: { en: { title: "T", summary: "S", steps_md: "" }, fr: { title: "T", summary: "S", steps_md: "" } },
        prompt_template: "Do {task}",
        variables: [{ key: "task", label_en: "Task", label_fr: "Tâche", default: "something" }],
      }),
    );
    expect(prompt).toBe("Do something");
  });

  it("exports the template and format without filled private values", () => {
    const recipe = extractDeadlines as CookbookRecipe;
    const values = { source: "secret line one\nsecret line two", reference_date: "" };
    expect(buildRecipePrompt(recipe, values)).toContain(values.source);
    const shared = exportRecipe(recipe);
    expect(shared).not.toContain("secret line");
    expect(JSON.parse(shared).prompt_template).toContain("{source}");
    expect(JSON.parse(shared).output_format).toBe("json");
  });

  it("filters summaries by category and search", () => {
    const items: RecipeSummary[] = [
      {
        id: "a",
        category: "rag",
        tags: ["memory"],
        difficulty: "beginner",
        last_reviewed: "2026-06-08",
        title: "User RAG",
        summary: "Index documents",
      },
      {
        id: "b",
        category: "evaluation",
        tags: ["compare"],
        difficulty: "beginner",
        last_reviewed: "2026-06-08",
        title: "Blind compare",
        summary: "Compare models",
      },
    ];
    expect(filterRecipeSummaries(items, "rag", "").length).toBe(1);
    expect(filterRecipeSummaries(items, "all", "blind").length).toBe(1);
  });

  it("localizes category labels", () => {
    expect(categoryLabel("fine_tuning", "en")).toBe("Fine-tuning");
    expect(categoryLabel("fine_tuning", "fr")).toBe("Fine-tuning");
  });

  it.each([
    [compareDocuments, { document_a: "Prix\n42 €", document_b: "Prix\n55 €" }, "differences", "Prix\n55 €"],
    [extractDeadlines, { source: "Contrat le 7 juin 2027", reference_date: "2026-12-01" }, "echeances", "7 juin 2027"],
    [meetingNotes, { notes: "Décision : démarrer.\nAction : Ana prépare le dossier." }, "questions_ouvertes", "Ana prépare"],
  ] as const)("builds the shareable workflow $id", (recipe, values, field, content) => {
    const prompt = buildRecipePrompt(recipe as CookbookRecipe, values);
    expect(prompt).toContain(field);
    expect(prompt).toContain(content);
    for (const variable of recipe.variables) {
      expect(prompt).not.toContain(`{${variable.key}}`);
    }
    expect(recipe.actions[0].type).toBe("try_in_chat");
  });
});
