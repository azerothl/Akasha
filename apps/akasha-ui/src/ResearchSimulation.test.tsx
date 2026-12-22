// @vitest-environment jsdom
import { test, expect } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import {
    Experiment,
    activateExperiments,
    compileFormula,
    checkedSimulation,
} from "./ResearchSimulation";
import type { ResearchReportMeta } from "./researchReportExport";

const simulation = {
    title: "Essai",
    inputs: ["Durée", "Débit"].map((label) => ({
        label,
        unit: "",
        min: 1,
        max: 10,
        value: 3,
    })),
    formula: "a*b+2",
    output: "Résultat",
    unit: "L",
    limits: "Débit constant",
    url: "https://example.org",
    evidence: "Extrait",
};
const meta: ResearchReportMeta = {
    category: "howto",
    rounds: 1,
    word_count: 110,
    providers_used: ["Web"],
    duration_secs: 20,
    search_degraded: false,
    sources: [{ url: simulation.url, title: "test" }],
    simulation,
};

test("parse precedence, right associativity, unary minus and parentheses", () => {
    expect(compileFormula("-a^2+b*(2+3)", 2)).toEqual([
        "a",
        "2",
        "^",
        "neg",
        "b",
        "2",
        "3",
        "+",
        "*",
        "+",
    ]);
    expect(compileFormula("a^2^3", 1)).toEqual(["a", "2", "3", "^", "^"]);
});
test("reject non-arithmetic, undeclared and unused variables", () => {
    for (const formula of [
        "a",
        "a+b+c",
        "a/",
        "a(b)",
        "a??b",
        "alert(1)",
        "a.b",
        "a+b;",
        "a+b)",
        "a**b",
        "a+(" + "b".repeat(150),
    ])
        expect(checkedSimulation({ ...simulation, formula })).toBeUndefined();
    expect(
        checkedSimulation({ ...simulation, url: "javascript:void(0)" }),
    ).toBeUndefined();
    expect(
        checkedSimulation({
            ...simulation,
            inputs: [{ ...simulation.inputs[0], value: NaN }],
        }),
    ).toBeUndefined();
    expect(
        renderToStaticMarkup(
            <Experiment meta={{ ...meta, sources: [] }} en={false} />,
        ),
    ).toBe("");
});
test("arbitrary equation, change axis, reset and dispose", () => {
    const root = document.createElement("main");
    root.innerHTML = renderToStaticMarkup(
        <Experiment meta={meta} en={false} />,
    );
    const stop = activateExperiments(root);
    const input = root.querySelector<HTMLInputElement>("input[type=range]")!;
    const out = root.querySelector("output")!;
    const select = root.querySelector("select")!;
    expect(out.textContent).toContain("11");
    input.value = "5";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    expect(out.textContent).toContain("17");
    const curve = root.querySelector("circle")!;
    const d = curve.getAttribute("cx");
    select.selectedIndex = 1;
    select.dispatchEvent(new Event("change"));
    expect(curve.getAttribute("cx")).not.toEqual(d);
    root.querySelector("button")!.click();
    expect(out.textContent).toContain("11");
    const field = root.querySelector<HTMLInputElement>("input[type=number]")!;
    field.value = "11";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    expect(out.textContent).toContain("Plage");
    field.value = "2.5";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    expect(out.textContent).toContain("9,5");
    stop();
});
test("undefined operations are not plotted", () => {
    const root = document.createElement("main");
    root.innerHTML = renderToStaticMarkup(
        <Experiment
            meta={{
                ...meta,
                simulation: { ...simulation, formula: "a/(b-3)" },
            }}
            en={false}
        />,
    );
    activateExperiments(root)();
    expect(root.querySelector("output")!.textContent).toContain("indéfini");
});

test("qualitative fallback exposes only documented alternatives", () => {
    const cases = ["A", "B"].map((condition) => ({
        condition,
        outcome: "Fait",
        url: simulation.url,
        evidence: "Passage",
    }));
    const html = renderToStaticMarkup(
        <Experiment
            meta={{ ...meta, simulation: undefined, scenarios: cases }}
            en={false}
        />,
    );
    expect(html.match(/type="checkbox"/g)).toHaveLength(2);
    expect(html).not.toContain("data-program");
});
