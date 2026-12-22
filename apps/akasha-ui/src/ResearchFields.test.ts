import { prepareFields } from "./ResearchFields";
import { requestedFields } from "./ResearchFields";
import { initialConditions } from "./ResearchFields";
import { it, expect } from "vitest";
import { type FieldModel, fieldPlan, solveFields } from "./ResearchFields";
const base = {
    title: "Champs",
    duration: 1,
    url: "https://example.org",
    evidence: "Loi",
    limits: "Exemple",
    mask: "1",
    inputs: [
        {
            symbol: "D",
            unit: "m²/s",
            min: 0.001,
            max: 0.02,
            value: 0.01,
            label: "Diffusivité",
        },
    ],
};
const fluid: FieldModel = {
    ...base,
    mode: "flow",
    viscosity: "D",
    lid: "0.5",
    forceX: "0",
    forceY: "0",
};
const pair: FieldModel = {
    ...base,
    mode: "coupled",
    unit: "K",
    du: "D",
    dv: "D",
    initialU: "1",
    initialV: "0",
    reactionU: "v-u",
    reactionV: "u-v",
};
it("conserves the sum and reproduces the exchange solution", () => {
    const f = solveFields(fieldPlan(pair)!, [0.01]).frames[100];
    expect(f.u[43] + f.v[43]).toBeCloseTo(1, 10);
    expect(Math.abs(f.u[43] - (1 + Math.exp(-2)) / 2)).toBeLessThan(0.002);
});
it("projects the flow and excludes an off-centre obstacle", () => {
    const result = solveFields(
        fieldPlan({ ...fluid, mask: "(x-0.4)^2+(y-0.5)^2-0.01" })!,
        [0.01],
    );
    expect(result.residual).toBeLessThan(0.002);
    expect(result.active[result.w * 12 + 10]).toBe(0);
    expect(result.frames[100].u[24 * result.w + 12]).toBeGreaterThan(0);
    expect(result.frames[100].u[10 * result.w + 12]).toBeLessThan(0);
});
it("honors brush edits and rejects unsafe expressions", () => {
    const mask = new Int8Array(42 ** 2);
    mask[50] = -1;
    expect(solveFields(fieldPlan(pair)!, [0.01], mask).frames[100].u[50]).toBe(
        0,
    );
    expect(fieldPlan({ ...fluid, mask: "window.open()" })).toBeUndefined();
    expect(() => solveFields(fieldPlan(fluid)!, [-1])).toThrow();
});
it("projects all three directions around a voxelized sphere", () => {
    const plan = fieldPlan({
        ...fluid,
        volume3d: true,
        mask: "(x-0.5)^2+(y-0.5)^2+(z-0.5)^2-0.12^2",
    })!;
    const r = solveFields(plan, [0.01]);
    expect(r.n).toBe(20);
    const center = r.n / 2;
    expect(r.active[center * r.w * r.w + center * r.w + center]).toBe(0);
    const volume = 1 - r.active.reduce((sum, v) => sum + v, 0) / r.n ** 3;
    expect(Math.abs(volume / ((4 * Math.PI * 0.12 ** 3) / 3) - 1)).toBeLessThan(
        0.04,
    );
    expect(r.active[2 * r.w * r.w + center * r.w + center]).toBe(1);
    expect(r.residual).toBeLessThan(1e-5);
    expect(Math.max(...r.frames[100].z)).toBeGreaterThan(0.0001);
}, 30000);
it("resolves slow dimensionless kinetics with spatial contrast", () => {
    const plan = fieldPlan({
        ...pair,
        duration: 800,
        inputs: [{ ...base.inputs[0], value: 0.0001, min: 0.00001 }],
        dv: "D/2",
        initialU: "1-0.5*exp(-156*((x-0.5)^2+(y-0.5)^2))",
        initialV: "0.25*exp(-156*((x-0.5)^2+(y-0.5)^2))",
        reactionU: "0.035*(1-u)-u*v^2",
        reactionV: "u*v^2-0.097*v",
    })!;
    const r = solveFields(plan, [0.0001]);
    const vs = r.frames[100].v.filter((_, i) => !!r.active[i]);
    expect(Math.max(...vs) - Math.min(...vs)).toBeGreaterThan(0.05);
}, 15000);

it("honors the sign of a specified Gaussian perturbation", () => {
    const fixed = initialConditions(
        pair,
        "Gaussienne de rayon 0,08 (u=0,5 et v=0,25 au centre, u=1 et v=0 loin du centre)",
    );
    const f = solveFields(fieldPlan(fixed)!, [0.01]).frames[0];
    expect(f.u[20 * 42 + 20]).toBeCloseTo(0.524, 2);
    expect(f.v[20 * 42 + 20]).toBeCloseTo(0.238, 2);
    expect(initialConditions(pair, "gaussienne de rayon 0.1")).toBe(pair);
});

it("reconstructs the explicit solid instead of extruding a malformed disk", () => {
    const malformed = {
        ...fluid,
        volume3d: true,
        mask: "(x-0.5)^2+(y-0.5)^2-(0.12)^2 < 0",
    };
    const q =
        "Simule un cube de 1 m avec obstacle sphérique de rayon 0,12 m au centre";
    expect(fieldPlan(malformed)).toBeUndefined();
    const corrected = initialConditions(malformed, q);
    expect(fieldPlan(corrected)?.programs[0]).toContain("z");
    expect(initialConditions(malformed, q + " et un autre obstacle")).toBe(
        malformed,
    );
    expect(
        initialConditions(malformed, q.replace("au centre", "sur le côté")),
    ).toBe(malformed);
});

it("uses complete explicit reaction terms only and rejects unsupported expressions", () => {
    const q =
        "EDP couplées sur un carré unité sans flux avec les termes a*(v-u) et b*(u-v). Du=0.01, Dv=0.02, a=0.5, b=1 et une gaussienne de rayon 0.1 (u=1 et v=0 au centre, u=0 et v=1 loin du centre), durée 3 unités adimensionnées.";
    const model = requestedFields(q);
    expect(model?.url).toBe("#question");
    expect(requestedFields(q.replace("a=0.5,", ""))).toBeUndefined();
    expect(requestedFields(q.replace("v-u", "invalid()"))).toBeUndefined();
    expect(requestedFields(q.replace("au centre", "ailleurs"))).toBeUndefined();
});

it("recovers both reaction terms from the cited derivatives without multiplying by diffusion", () => {
    const inputs = ["du", "dv", "f", "k"].map((symbol) => ({
        ...base.inputs[0],
        symbol,
        value: 0.03,
    }));
    const model = prepareFields({
        ...pair,
        inputs,
        unit: "dimensionless",
        evidence: String.raw`$$\begin{align} \frac{\partial U}{\partial t} &= D_u \nabla^2 U - U V^2 + F (1 - U) \\\ \frac{\partial V}{\partial t} &= D_v \nabla^2 V + U V^2 - (F + k) V \end{align}$$`,
        reactionU: "du*v",
        reactionV: "dv*u",
    });
    if (model.mode !== "coupled") throw Error();
    expect(model.reactionU).toBe("-u*v^2+f*(1-u)");
    expect(model.reactionV).toBe("+u*v^2-(f+k)*v");
    expect(fieldPlan(model)).toBeDefined();
});

it("creates a centered solid from a radius control when the proposed mask leaves the centre open", () => {
    const m = prepareFields(
        {
            ...fluid,
            volume3d: true,
            mask: "1-((x-0.5)^2+(y-0.5)^2+(z-c)^2-r^2)",
            inputs: [
                ...fluid.inputs,
                {
                    symbol: "r",
                    label: "Rayon",
                    unit: "m",
                    value: 0.2,
                    min: 0.1,
                    max: 0.4,
                },
                {
                    symbol: "c",
                    label: "Décalage",
                    unit: "m",
                    value: 0.2,
                    min: 0,
                    max: 1,
                },
            ],
        },
        "Une cavité avec un obstacle sphérique centré",
    );
    expect(m.inputs.map((p) => p.symbol)).toEqual(["D", "r"]);
    const plan = fieldPlan(m)!;
    const r = solveFields({ ...plan, duration: 0.1 }, [0.01, 0.2]);
    const mid = 10 * r.w * r.w + 10 * r.w + 10;
    expect(r.active[mid]).toBe(0);
    expect(r.active[mid + 6]).toBe(1);
    expect(r.active[mid + 6 * r.w * r.w]).toBe(1);
}, 25000);
