import { describe, it, expect } from "vitest";
import { spatialPlan, solveSpatial, type Spatial } from "./ResearchSpatial";

const field: Spatial = {
    mode: "diffusion",
    title: "Test",
    duration: 1,
    url: "https://example.org",
    limits: "Bords fixes",
    evidence: "Test",
    inputs: [
        {
            symbol: "D",
            label: "Diffusivité",
            min: 0.01,
            max: 0.1,
            value: 0.02,
            unit: "m²/s",
        },
    ],
    coefficient: "D",
    profile: "sin(pi*x)*sin(pi*y)",
    unit: "K",
};
const transport: Spatial = {
    ...field,
    mode: "transport",
    domain: "cube",
    boundary: "periodic",
    vx: "V",
    vy: "0",
    vz: "0",
    source: "0",
    profile: "1+0.5*sin(2*pi*x)",
    inputs: [
        ...field.inputs,
        {
            symbol: "V",
            label: "Vitesse",
            unit: "m/s",
            min: 0,
            max: 1,
            value: 0.1,
        },
    ],
};
describe("PDE validation", () => {
    it("blocks incompatible initial data before integration", () => {
        for (const [boundary, reason] of [
            ["fixed", "boundary"],
            ["insulated", "boundary"],
            ["periodic", "period"],
        ] as const) {
            const plan = spatialPlan({
                ...transport,
                boundary,
                profile: "x+z",
            })!;
            expect(() => solveSpatial(plan, [0.01, 0])).toThrow(reason);
        }
        const negative = spatialPlan({
            ...transport,
            nonnegative: true,
            profile: "sin(2*pi*x)",
        })!;
        expect(() => solveSpatial(negative, [0.01, 0])).toThrow("negative");
    });
    it("resolves fast acoustics over a bounded physical time window", () => {
        const plan = spatialPlan({
            ...field,
            mode: "propagation",
            domain: "cube",
            boundary: "insulated",
            damping: "0",
            source: "0",
            velocity: "0",
            coefficient: "c",
            profile: "cos(pi*x)*cos(pi*y)*cos(pi*z)",
            inputs: [
                {
                    symbol: "c",
                    label: "Vitesse",
                    unit: "m/s",
                    min: 330,
                    max: 345,
                    value: 340,
                },
            ],
        })!;
        expect(plan.duration).toBeCloseTo(2 / 345);
        const { frames } = solveSpatial(plan, [340]);
        expect(
            Math.abs(
                frames[180][0] -
                    Math.cos(Math.sqrt(3) * Math.PI * 340 * plan.duration),
            ),
        ).toBeLessThan(0.02);
    });
    it("preserves mass and bounds on the independent periodic cells", () => {
        const { frames, n } = solveSpatial(
            spatialPlan(transport)!,
            [0.002, 0.1],
        );
        for (const f of [frames[0], frames[90], frames[180]]) {
            let total = 0;
            for (let z = 0; z < n; z++)
                for (let y = 0; y < n; y++)
                    for (let x = 0; x < n; x++)
                        total += f[x + (n + 1) * (y + (n + 1) * z)];
            expect(total / n ** 3).toBeCloseTo(1, 10);
            expect(Math.max(...f)).toBeLessThanOrEqual(1.5);
        }
        expect(frames[180][4]).toBeCloseTo(
            1 +
                0.5 *
                    Math.exp(-4 * Math.PI ** 2 * 0.002) *
                    Math.cos(0.2 * Math.PI),
            1,
        );
    });
    it("resolves all three spatial frequencies of the Neumann mode", () => {
        const wave: Spatial = {
            ...field,
            mode: "propagation",
            domain: "cube",
            boundary: "insulated",
            damping: "0",
            source: "0",
            velocity: "0",
            coefficient: "c",
            profile: "cos(pi*x)*cos(pi*y)*cos(pi*z)",
            inputs: [
                {
                    symbol: "c",
                    label: "Vitesse",
                    unit: "m/s",
                    min: 0.1,
                    max: 2,
                    value: 1,
                },
            ],
        };
        const { frames } = solveSpatial(spatialPlan(wave)!, [1]);
        expect(
            Math.abs(frames[180][0] - Math.cos(Math.sqrt(3) * Math.PI)),
        ).toBeLessThan(0.011);
        expect(frames[180][16]).toBeCloseTo(-frames[180][0], 8);
    });
    it("evaluates nonlinear reactions and rejects wrong velocity units", () => {
        const nonlinear: Spatial = {
            ...transport,
            domain: "square",
            profile: "0.5",
            source: "u*(1-u)",
        };
        expect(
            solveSpatial(spatialPlan(nonlinear)!, [0.02, 0.1]).frames[180][0],
        ).toBeCloseTo(1 / (1 + Math.exp(-1)), 3);
        expect(spatialPlan({ ...transport, vx: "D" })).toBeUndefined();
    });
    it("rejects spurious transverse drift under a uniform-speed constraint", () => {
        const plan = spatialPlan({
            ...field,
            mode: "space",
            uniformSpeed: true,
            horizontal: "cos(t)",
            vertical: "sin(t)+D*t",
            depth: "D*t",
        })!;
        expect(() => solveSpatial(plan, [1])).toThrow("speed");
    });
});
describe("Spatial research", () => {
    it.each(["wave", "diffusion"] as const)(
        "tracks the fundamental eigenmode for %s",
        (mode) => {
            const k = mode === "wave" ? 1 : 0.02;
            const { frames, n } = solveSpatial(
                spatialPlan({ ...field, mode })!,
                [k],
            );
            for (const [i, f] of frames.entries()) {
                const t = i / 180;
                const expected =
                    mode === "wave"
                        ? Math.cos(Math.PI * Math.SQRT2 * k * t)
                        : Math.exp(-2 * Math.PI ** 2 * k * t);
                expect(Math.abs(f[(f.length - 1) / 2] - expected)).toBeLessThan(
                    0.003,
                );
                expect(f.slice(0, n + 1).every((v) => v === 0)).toBe(true);
            }
        },
    );
    it("rejects unsafe profiles and excessive integration work", () => {
        expect(
            spatialPlan({ ...field, profile: "x*y+window.open()" }),
        ).toBeUndefined();
        expect(() =>
            solveSpatial(spatialPlan({ ...field, profile: "x*y" })!, [0.01]),
        ).toThrow();
        for (const k of [-1, 0, 1e6])
            expect(() => solveSpatial(spatialPlan(field)!, [k])).toThrow();
    });
    it("computes independent 3D positions", () => {
        const plan = spatialPlan({
            ...field,
            mode: "space",
            horizontal: "x(t) = D*t",
            vertical: "sin(t)",
            depth: "z(t) = cos(t)",
        })!;
        const last = solveSpatial(plan, [0.02]).frames.at(-1)!;
        expect([...last]).toEqual([0.02, Math.sin(1), Math.cos(1)]);
    });
    it("accepts mathematical pi variants without accepting scripts", () => {
        expect(
            spatialPlan({ ...field, profile: "sin(Pi*x)*sin(π*y)" }),
        ).toEqual(spatialPlan(field));
    });
});
