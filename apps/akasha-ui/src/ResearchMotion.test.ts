import { test, expect } from "vitest";
import { type Motion, motionSystem, solveMotion } from "./ResearchMotion";
const m: Motion = {
    title: "test",
    mode: "path",
    inputs: [{ min: 1, value: 2, max: 3, label: "r", unit: "m" }],
    horizontal: "a*cos(t)",
    vertical: "a*sin(t)",
    initial: ["0", "0", "0", "0"],
    duration: Math.PI * 2,
    extent: 10,
    limits: "test",
    url: "https://example.org",
    evidence: "example",
};
test("constant radius and closed path", () => {
    const { path } = solveMotion(motionSystem(m)!, [2]);
    expect(path.every(([x, y]) => Math.abs(x * x + y * y - 4) < 1e-10)).toBe(
        true,
    );
    expect(path.at(-1)![0]).toBeCloseTo(2, 8);
});
test("RK4 tracks a harmonic oscillator and dissipates with damping", () => {
    const run = (horizontal: string) =>
        solveMotion(
            motionSystem({
                ...m,
                mode: "force",
                initial: ["1", "0", "0", "0"],
                horizontal,
                vertical: "0",
            })!,
            [2],
        );
    expect(run("-a^2*x").path.at(-1)![0]).toBeCloseTo(1, 6);
    expect(Math.abs(run("-a^2*x-0.8*u").path.at(-1)![0])).toBeLessThan(0.12);
});
test("field translates spatial phase over time", () => {
    const { profile } = solveMotion(
        motionSystem({
            ...m,
            mode: "field",
            horizontal: "s",
            vertical: "a*sin(pi*(s-t))",
        })!,
        [2],
    );
    expect(profile(0)[10][1]).toBeCloseTo(2);
    expect(profile(1)[10][1]).toBeCloseTo(-2);
});
test("reject unsupported syntax, unavailable state and invalid domains", () => {
    for (const horizontal of [
        "window.alert(t)",
        "x+t",
        "t;1",
        "sin(t)+b",
        "sin(t) + unknown",
    ])
        expect(motionSystem({ ...m, horizontal })).toBeUndefined();
    expect(() =>
        solveMotion(motionSystem({ ...m, horizontal: "sqrt(-a)" })!, [2]),
    ).toThrow();
});
test("resolves exact slider names including an initial phase of zero", () => {
    const spec = {
        ...m,
        inputs: [
            { ...m.inputs[0], label: "rayon" },
            {
                label: "phase_initiale",
                min: 0,
                max: 6.28,
                value: 0,
                unit: "rad",
            },
        ],
        horizontal: "rayon*cos(t+phase_initiale)",
        vertical: "rayon*sin(t+phase_initiale)",
    };
    expect(solveMotion(motionSystem(spec)!, [2, 0]).path[0]).toEqual([2, 0]);
    expect(
        motionSystem({ ...spec, horizontal: "unknown*cos(t)" }),
    ).toBeUndefined();
});
test("rejects unresolved stiff dynamics", () => {
    const model = motionSystem({
        ...m,
        mode: "force",
        initial: ["1", "0", "0", "0"],
        horizontal: "-100000000*a*x",
        vertical: "0",
    })!;
    expect(() => solveMotion(model, [2])).toThrow();
});
test("named force parameters bind independently of source ordering", () => {
    const inputs = ["m", "k", "b", "x0", "u0"].map((symbol) => ({
        ...m.inputs[0],
        symbol,
    }));
    const system = motionSystem({
        ...m,
        mode: "force",
        inputs,
        initial: ["{inputs[3].value}", "0", "u0", "0"],
        horizontal: "-k*x/m-b*u/m",
        vertical: "0",
    })!;
    const { path } = solveMotion(system, [1, 4, 0, 1, 0]);
    expect(path.at(-1)![0]).toBeCloseTo(1, 6);
    expect(
        motionSystem({ ...m, inputs: [{ ...inputs[0], symbol: "t" }] }),
    ).toBeUndefined();
});
