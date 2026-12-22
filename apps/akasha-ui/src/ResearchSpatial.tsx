import type { Motion } from "./ResearchMotion";
import { compileFormula } from "./ResearchSimulation";

type Boundary = "periodic" | "insulated" | "fixed";
type PDE = {
    nonnegative?: boolean;
    domain: "cube" | "square";
    boundary: Boundary;
    source: string;
    profile: string;
    unit: string;
    coefficient: string;
} & (
    | { mode: "transport"; vx: string; vy: string; vz: string }
    | { mode: "propagation"; damping: string; velocity: string }
);
export type Spatial = Pick<
    Motion,
    "title" | "duration" | "inputs" | "limits" | "url" | "evidence"
> &
    (
        | PDE
        | {
              mode: "space";
              uniformSpeed?: boolean;
              horizontal: string;
              vertical: string;
              depth: string;
          }
        | {
              mode: "wave" | "diffusion";
              profile: string;
              coefficient: string;
              unit: string;
          }
    );
type Plan = {
    nonnegative?: boolean;
    mode: Spatial["mode"];
    duration: number;
    programs: string[][];
    uniformSpeed?: boolean;
    boundary?: Boundary;
    volume?: boolean;
    coefficient: number;
    unit: string;
};

function expression(raw: string, axis: number) {
    // Only the matching coordinate may prefix an expression.
    const label = raw.match(/^\s*([xyz])\s*\(\s*t\s*\)\s*=\s*/);
    return label && label[1] === "xyz"[axis] ? raw.slice(label[0].length) : raw;
}

export function spatialPlan(m: Spatial): Plan | undefined {
    if (
        !["space", "wave", "diffusion", "transport", "propagation"].includes(
            m.mode,
        ) ||
        !Array.isArray(m.inputs) ||
        m.inputs.length < 1 ||
        m.inputs.length > 5 ||
        ![m.title, m.limits, m.evidence, m.url].every(
            (s) => typeof s === "string" && s.trim() && s.length <= 2000,
        ) ||
        !/^https?:\/\//i.test(m.url) ||
        !Number.isFinite(m.duration) ||
        m.duration < 1 ||
        m.duration > 30 ||
        !m.inputs.every(
            (p) =>
                p &&
                typeof p.label === "string" &&
                typeof p.unit === "string" &&
                [p.min, p.max, p.value].every(
                    (v) => Number.isFinite(v) && Math.abs(v) < 1e8,
                ) &&
                p.min < p.max &&
                p.min <= p.value &&
                p.value <= p.max,
        )
    )
        return;
    const names = m.inputs.map((p) => p.symbol ?? "");
    const general = m.mode === "transport" || m.mode === "propagation";
    const volume = general && m.domain === "cube";
    const reserved = [
        "sin",
        "cos",
        "exp",
        "sqrt",
        "pi",
        ...(m.mode === "space"
            ? ["t"]
            : general
              ? ["x", "y", "z", "t", "u"]
              : ["x", "y"]),
    ];
    if (
        new Set(names).size !== names.length ||
        names.some(
            (n) =>
                typeof n !== "string" ||
                !/^\p{L}[\p{L}0-9_]{0,30}$/u.test(n) ||
                reserved.includes(n) ||
                /^(pi|π)$/i.test(n),
        )
    )
        return;
    const programs: string[][] = [];
    const coefficient = m.mode === "space" ? -1 : names.indexOf(m.coefficient);
    if (general) {
        if (
            !["cube", "square"].includes(m.domain) ||
            !["fixed", "periodic", "insulated"].includes(m.boundary) ||
            typeof m.unit !== "string" ||
            m.unit.length > 40
        )
            return;
        const wave = m.mode === "propagation";
        const index = (name: string, unit: string) => {
            if (name === "0") return -1;
            const i = names.indexOf(name);
            const u = m.inputs[i]?.unit
                .replace(/[ ^]/g, "")
                .replace("²", "2")
                .replace("s-1", "1/s");
            return u === unit ? i : -2;
        };
        const indices = [
            index(m.coefficient, wave ? "m/s" : "m2/s"),
            ...(wave
                ? [index(m.damping, "1/s")]
                : [index(m.vx, "m/s"), index(m.vy, "m/s"), index(m.vz, "m/s")]),
        ];
        if (
            indices.includes(-2) ||
            (wave && coefficient < 0) ||
            (!volume && !wave && indices[3] !== -1)
        )
            return;
        for (const [j, raw] of [
            m.profile,
            m.source,
            wave ? m.velocity : "0",
        ].entries()) {
            if (typeof raw !== "string" || raw.length > 140) return;
            const expr = raw.replace(/[\p{L}_][\p{L}_0-9]*/gu, (w) =>
                /^(pi|π)$/i.test(w)
                    ? "pi"
                    : reserved.includes(w)
                      ? w
                      : ("abcde"[names.indexOf(w)] ?? "?"),
            );
            const code = compileFormula(
                expr,
                names.length,
                j === 1 ? "source" : volume ? "volume" : "surface",
            );
            if (!code || (!volume && code.includes("z"))) return;
            programs.push(code);
        }
        if (
            names.some(
                (_, i) =>
                    !indices.includes(i) &&
                    !programs.flat().includes("abcde"[i]),
            )
        )
            return;
        programs.push(indices.map(String));
        return {
            programs,
            coefficient,
            // Resolve fast waves over two crossings of the unit domain.
            duration: wave
                ? Math.min(m.duration, 2 / m.inputs[coefficient].max)
                : m.duration,
            mode: m.mode,
            unit: m.unit,
            volume,
            boundary: m.boundary,
            nonnegative: m.nonnegative,
        };
    }
    if (
        m.mode !== "space" &&
        (coefficient < 0 || typeof m.unit !== "string" || m.unit.length > 40)
    )
        return;
    for (const raw of m.mode === "space"
        ? [m.horizontal, m.vertical, m.depth]
        : [m.profile]) {
        if (typeof raw !== "string" || raw.length > 140) return;
        const expr = (
            m.mode === "space" ? expression(raw, programs.length) : raw
        ).replace(/[\p{L}_][\p{L}_0-9]*/gu, (w) =>
            /^(pi|π)$/i.test(w)
                ? "pi"
                : reserved.includes(w)
                  ? w
                  : ("abcde"[names.indexOf(w)] ?? "?"),
        );
        const code = compileFormula(
            expr,
            names.length,
            m.mode === "space" ? "path" : "surface",
        );
        if (
            !code ||
            !(m.mode === "space" ? ["t"] : ["x", "y"]).every((w) =>
                code.includes(w),
            )
        )
            return;
        programs.push(code);
    }
    if (
        names.some(
            (_, i) =>
                i !== coefficient && !programs.flat().includes("abcde"[i]),
        )
    )
        return;
    return {
        programs,
        uniformSpeed: m.mode === "space" && m.uniformSpeed,
        coefficient,
        duration: m.duration,
        mode: m.mode,
        unit: m.mode === "space" ? "m" : m.unit,
    };
}

// Both functions are serialized into the offline report. Only parsed tokens
// enter the evaluator, never JavaScript from the report or the model.
export function solveSpatial(plan: Plan, params: number[]) {
    const env: Record<string, number> = { pi: Math.PI };
    params.forEach((v, i) => (env["abcde"[i]] = v));
    function evaluate(tokens: string[]) {
        const stack: number[] = [];
        for (const token of tokens) {
            if (Object.prototype.hasOwnProperty.call(env, token))
                stack.push(env[token]);
            else if (token === "neg") stack.push(-stack.pop()!);
            else if (
                token === "sin" ||
                token === "cos" ||
                token === "sqrt" ||
                token === "exp"
            )
                stack.push(Math[token](stack.pop()!));
            else if ("+-*/^".includes(token)) {
                const b = stack.pop()!,
                    a = stack.pop()!;
                stack.push(
                    token === "+"
                        ? a + b
                        : token === "-"
                          ? a - b
                          : token === "*"
                            ? a * b
                            : token === "/"
                              ? a / b
                              : a ** b,
                );
            } else stack.push(Number(token));
            if (!Number.isFinite(stack.at(-1))) throw Error();
        }
        return stack[0];
    }
    const { mode, programs, duration } = plan;
    const n = plan.volume ? 16 : 32,
        width = n + 1,
        frames: Float64Array[] = [];
    let scale = 0;
    if (mode === "space") {
        for (let i = 0; i <= 720; i++) {
            env.t = (duration * i) / 720;
            const point = Float64Array.from(programs.map(evaluate));
            frames.push(point);
            scale = Math.max(scale, ...point.map(Math.abs));
        }
        if (!frames.some((q) => q.some((v, i) => v !== frames[0][i])))
            throw Error();
        if (plan.uniformSpeed) {
            const speeds = frames
                .slice(1)
                .map((p, i) =>
                    Math.hypot(...p.map((v, j) => v - frames[i][j])),
                );
            const avg = speeds.reduce((a, b) => a + b) / speeds.length;
            if (speeds.some((v) => Math.abs(v - avg) > 0.002 * avg))
                throw Error("speed");
        }
    } else if (mode === "transport" || mode === "propagation") {
        // Explicit conservative upwind transport and centred Laplacian.
        // The extra end plane is only a display copy for periodic grids.
        const wave = mode === "propagation",
            dim = plan.volume ? 3 : 2,
            periodic = plan.boundary === "periodic";
        const [k, vx, vy = 0, vz = 0] = programs[3].map((i) =>
            Number(i) < 0 ? 0 : params[Number(i)],
        );
        const velocities = [vx, vy, vz],
            damping = wave ? vx : 0;
        if (k < 0 || (wave && !(k > 0)) || damping < 0) throw Error();
        const rate = wave
            ? k * n * Math.sqrt(dim) + damping
            : 2 * dim * k * n * n +
              n * (Math.abs(vx) + Math.abs(vy) + Math.abs(vz));
        const sub = Math.max(1, Math.ceil((duration * rate) / (180 * 0.8)));
        const size = width ** dim,
            dt = duration / (180 * sub);
        const forced = programs[1].join("") !== "0";
        if (
            !Number.isFinite(rate) ||
            sub * size * 180 * (forced ? programs[1].length + 1 : 1) > 18000000
        )
            throw Error("budget");
        let cur = new Float64Array(size),
            prev = cur.slice(),
            next = cur.slice();
        const points: number[] = [],
            neighbors: number[] = [],
            copies: number[] = [];
        const coords = (i: number) => [
            i % width,
            Math.floor(i / width) % width,
            Math.floor(i / (width * width)),
        ];
        function position(i: number) {
            const [x, y, z] = coords(i);
            env.x = x / n;
            env.y = y / n;
            env.z = z / n;
        }
        for (let i = 0; i < size; i++) {
            const xyz = coords(i);
            position(i);
            cur[i] = evaluate(programs[0]);
            if (plan.nonnegative && cur[i] < -1e-10) throw Error("negative");
            prev[i] = evaluate(programs[2]);
            scale = Math.max(scale, Math.abs(cur[i]));
            if (periodic && xyz.includes(n)) {
                const j = xyz.reduce((a, x, d) => a + (x % n) * width ** d, 0);
                if (
                    Math.abs(cur[i] - cur[j]) > 1e-6 * (1 + scale) ||
                    Math.abs(prev[i] - prev[j]) > 1e-6 * (1 + Math.abs(prev[j]))
                )
                    throw Error("period");
                copies.push(i, j);
                continue;
            }
            if (
                plan.boundary === "fixed" &&
                xyz.slice(0, dim).some((x) => x === 0 || x === n)
            ) {
                if (Math.abs(cur[i]) + Math.abs(prev[i]) > 1e-7 * (1 + scale))
                    throw Error("boundary");
                cur[i] = prev[i] = 0;
                continue;
            }
            if (plan.boundary === "insulated") {
                // Check the initial normal derivative before applying mirrored ghosts.
                for (let d = 0; d < dim; d++)
                    if (xyz[d] === 0 || xyz[d] === n) {
                        const axis = "xyz"[d],
                            x = env[axis],
                            h = x === 0 ? 1e-5 : -1e-5;
                        env[axis] = x + h;
                        const near = evaluate(programs[0]);
                        env[axis] = x + 2 * h;
                        const far = evaluate(programs[0]);
                        env[axis] = x;
                        if (
                            Math.abs(4 * near - far - 3 * cur[i]) >
                            1e-9 * (1 + Math.abs(cur[i]))
                        )
                            throw Error("boundary");
                    }
            }
            points.push(i);
            for (let d = 0; d < dim; d++) {
                const stride = width ** d,
                    x = xyz[d];
                neighbors.push(
                    x === 0 ? i + stride * (periodic ? n - 1 : 1) : i - stride,
                    x === (periodic ? n - 1 : n)
                        ? i - stride * (periodic ? n - 1 : 1)
                        : i + stride,
                );
            }
        }
        // Reflecting ghost points give half weight to each boundary face.
        const weights = new Float64Array(size).fill(1);
        if (plan.boundary === "insulated") {
            for (const i of points)
                for (const x of coords(i).slice(0, dim))
                    if (x === 0 || x === n) weights[i] *= 0.5;
        }
        const closed =
            !wave &&
            !forced &&
            (periodic ||
                (plan.boundary === "insulated" &&
                    velocities.every((v) => v === 0)));
        const sum = (f: Float64Array) =>
            points.reduce((a, i) => a + weights[i] * f[i], 0);
        let lastEnergy = Infinity;
        const mass = sum(cur),
            lo = Math.min(...cur),
            hi = Math.max(...cur);
        frames.push(cur.slice());
        for (let step = 0; step < 180 * sub; step++) {
            env.t = step * dt;
            let pos = 0,
                energy = 0;
            for (const i of points) {
                const u = cur[i];
                let lap = 0,
                    adv = 0;
                for (let d = 0; d < dim; d++) {
                    const l = cur[neighbors[pos++]],
                        r = cur[neighbors[pos++]],
                        v = velocities[d];
                    lap += l + r - 2 * u;
                    adv += v * (v >= 0 ? u - l : r - u);
                }
                let source = 0;
                if (forced) {
                    position(i);
                    env.u = u;
                    source = evaluate(programs[1]);
                }
                if (wave) {
                    const accel = k * k * n * n * lap + source;
                    const half = (damping * dt) / 2;
                    next[i] =
                        step === 0
                            ? u +
                              dt * prev[i] +
                              (dt * dt * (accel - damping * prev[i])) / 2
                            : (2 * u - (1 - half) * prev[i] + dt * dt * accel) /
                              (1 + half);
                    // Leapfrog energy at half steps. The potential uses both
                    // time levels so numerical phase lag cannot mimic damping.
                    if (!forced)
                        energy +=
                            weights[i] *
                            (((next[i] - u) / dt) ** 2 -
                                k * k * n * n * next[i] * lap);
                } else next[i] = u + dt * (k * n * n * lap - n * adv + source);
                if (plan.nonnegative && next[i] < -1e-10)
                    throw Error("negative");
                if (!Number.isFinite(next[i]) || Math.abs(next[i]) > 1e9)
                    throw Error("unstable");
                if (closed && (next[i] < lo - 1e-8 || next[i] > hi + 1e-8))
                    throw Error("extrema");
                scale = Math.max(scale, Math.abs(next[i]));
            }
            if (wave && !forced) {
                const tolerance = 1e-8 * (1 + lastEnergy);
                if (
                    !Number.isFinite(energy) ||
                    energy > lastEnergy + tolerance ||
                    (step > 0 &&
                        !damping &&
                        Math.abs(energy - lastEnergy) > tolerance)
                )
                    throw Error("energy");
                lastEnergy = energy;
            }
            for (let j = 0; j < copies.length; j += 2)
                next[copies[j]] = next[copies[j + 1]];
            [prev, cur, next] = [cur, next, prev];
            if ((step + 1) % sub === 0) {
                if (
                    closed &&
                    Math.abs(sum(cur) - mass) >
                        1e-9 * points.length * (1 + scale)
                )
                    throw Error("mass");
                frames.push(cur.slice());
            }
        }
    } else {
        const k = params[plan.coefficient],
            wave = mode === "wave";
        // CFL: D dt/h² <= 1/4 or c dt/h <= 1/sqrt(2).
        const perFrame = Math.max(
            1,
            Math.ceil(
                (duration / 180) * (wave ? (k * n) / 0.65 : (k * n * n) / 0.24),
            ),
        );
        if (!(k > 0) || !Number.isFinite(perFrame) || perFrame > 40)
            throw Error();
        const dt = duration / (180 * perFrame),
            r = wave ? (k * n * dt) ** 2 : k * n * n * dt;
        let cur = new Float64Array(width ** 2),
            prev = cur.slice(),
            next = cur.slice();
        let edge = 0;
        for (let j = 0; j <= n; j++)
            for (let i = 0; i <= n; i++) {
                env.x = i / n;
                env.y = j / n;
                const u = evaluate(programs[0]);
                if (i * j === 0 || i === n || j === n)
                    edge = Math.max(edge, Math.abs(u));
                else {
                    cur[j * width + i] = u;
                    scale = Math.max(scale, Math.abs(u));
                }
            }
        if (edge > scale * 1e-6) throw Error();
        frames.push(cur.slice());
        for (let step = 0; step < 180 * perFrame; step++) {
            for (let j = 1; j < n; j++)
                for (let i = 1; i < n; i++) {
                    const a = j * width + i,
                        v = cur[a];
                    const lap =
                        cur[a - 1] +
                        cur[a + 1] +
                        cur[a - width] +
                        cur[a + width] -
                        4 * v;
                    next[a] = wave
                        ? step === 0
                            ? v + (r * lap) / 2
                            : 2 * v - prev[a] + r * lap
                        : v + r * lap;
                    if (!Number.isFinite(next[a])) throw Error();
                }
            [prev, cur, next] = [cur, next, prev];
            if ((step + 1) % perFrame === 0) frames.push(cur.slice());
        }
    }
    if (!(scale > 0 && scale < 1e10)) throw Error();
    const axes =
        mode === "space"
            ? [0, 1, 2].map((i) => {
                  const values = frames.map((q) => q[i]);
                  const min = Math.min(...values),
                      max = Math.max(...values);
                  return { center: (min + max) / 2, radius: (max - min) / 2 };
              })
            : [];
    return { frames, n, scale, axes };
}

export function SpatialFigure({ m, en }: { m: Spatial; en: boolean }) {
    const plan = spatialPlan(m);
    if (!plan)
        return (
            <p>
                {en
                    ? "Invalid spatial model"
                    : "Modèle spatial invalide. Vérifiez les équations et les paramètres."}
            </p>
        );
    return (
        <section
            className="rr-lab rr-space"
            data-plan={JSON.stringify(plan)}
            lang={en ? "en" : "fr"}
        >
            <small>
                {m.mode === "space"
                    ? "3D · x, y, z"
                    : plan.volume
                      ? "EDP · Volume · 17 × 17 × 17"
                      : "3D · EDP · 33 × 33"}
            </small>
            <h3>{m.title}</h3>
            <canvas
                width={900}
                height={540}
                style={{
                    width: "100%",
                    borderRadius: 14,
                    touchAction: "none",
                    cursor: "grab",
                }}
                role="img"
                aria-label={m.title}
            />
            <p>
                {en
                    ? "Drag to rotate"
                    : "Faites glisser la scène pour la tourner."}
            </p>
            <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
                <button type="button" data-play="">
                    {en ? "Play" : "Lire"}
                </button>
                <button type="button" data-reset="">
                    {en ? "Reset" : "Réinitialiser"}
                </button>
                <select aria-label={en ? "Speed" : "Vitesse"} defaultValue="1">
                    {[0.25, 0.5, 1, 2].map((v) => (
                        <option key={v} value={v}>
                            × {v}
                        </option>
                    ))}
                </select>
            </div>
            <input
                aria-label={en ? "Time" : "Temps"}
                data-seek=""
                style={{ width: "100%" }}
                type="range"
                min="0"
                max={plan.duration}
                step="any"
                defaultValue="0"
            />
            <output aria-live="off" />
            {plan.duration < m.duration && (
                <p>
                    {en
                        ? "Shortened observation interval to resolve fast waves."
                        : "Fenêtre d’observation raccourcie pour résoudre les ondes rapides."}
                </p>
            )}
            {plan.duration < 2 && (
                <p>
                    {en
                        ? "Slow motion · physical time in seconds"
                        : "Lecture au ralenti · temps physique indiqué en secondes"}
                </p>
            )}
            {plan.volume && (
                <>
                    <label>
                        <input type="checkbox" data-cut="" />{" "}
                        {en
                            ? "Isolate a horizontal slice"
                            : "Isoler une coupe horizontale"}
                    </label>
                    <label>
                        {en ? "Probe and slice · z" : "Sonde et coupe · z"}
                        <input
                            data-slice=""
                            type="range"
                            min="0"
                            max="16"
                            step="1"
                            defaultValue="4"
                            style={{ width: "100%" }}
                        />
                    </label>
                    <p>
                        {en
                            ? "Unit cube. The orange probe measures the field along the vertical axis."
                            : "Cube de 1 m de côté. Le point orange indique la mesure à x = y = 0,25 m. La couleur représente le champ, du bleu au jaune."}
                    </p>
                </>
            )}
            {m.mode === "space" && (
                <label>
                    <input type="checkbox" data-fit="" defaultChecked />{" "}
                    {en
                        ? "Fit each axis independently"
                        : "Adapter séparément l’échelle de chaque axe"}
                </label>
            )}
            <div
                style={{
                    display: "grid",
                    gridTemplateColumns:
                        "repeat(auto-fit,minmax(min(100%,190px),1fr))",
                    gap: 12,
                }}
            >
                {m.inputs.map((p) => (
                    <label key={p.symbol}>
                        {p.label} · <span /> {p.unit}
                        <input
                            style={{ width: "100%" }}
                            data-param=""
                            type="range"
                            min={p.min}
                            max={p.max}
                            step="any"
                            defaultValue={p.value}
                        />
                    </label>
                ))}
                <label>
                    Rotation
                    <input
                        style={{ width: "100%" }}
                        data-spin=""
                        type="range"
                        min="-180"
                        max="180"
                        defaultValue="32"
                    />
                </label>
                <label>
                    {en ? "Elevation" : "Inclinaison"}
                    <input
                        style={{ width: "100%" }}
                        data-tilt=""
                        type="range"
                        min="5"
                        max="88"
                        defaultValue="32"
                    />
                </label>
            </div>
            <p>{m.limits}</p>
            {plan.boundary && (
                <p>
                    {en ? "Boundary" : "Conditions aux limites"} ·{" "}
                    {en
                        ? plan.boundary
                        : {
                              fixed: "valeur nulle",
                              insulated: "dérivée normale nulle",
                              periodic: "périodiques",
                          }[plan.boundary]}
                </p>
            )}
            {m.mode !== "space" && !plan.boundary && (
                <p>
                    {en
                        ? "Surface height represents the field. Square side 1 m, zero boundary values."
                        : "La hauteur représente la valeur du champ. Carré de 1 m de côté, bords à zéro."}{" "}
                    {m.mode === "wave" &&
                        (en ? "Initially at rest." : "Vitesse initiale nulle.")}
                </p>
            )}
            <details>
                <summary>
                    {en ? "Model and source" : "Modèle et source"}
                </summary>
                <p>
                    {en
                        ? "Illustrative parameters. Generated equations."
                        : "Paramètres illustratifs et équations proposées par le modèle."}
                </p>
                <code
                    style={{ overflowWrap: "anywhere", whiteSpace: "normal" }}
                >
                    {m.mode === "space" ? (
                        [m.horizontal, m.vertical, m.depth].map((s, i) => (
                            <div key={i}>
                                {"xyz"[i]}(t) = {expression(s, i)}
                            </div>
                        ))
                    ) : (
                        <>
                            {plan.volume ? "u(x,y,z,0)" : "u(x,y,0)"} ={" "}
                            {m.profile}
                            <br />
                            {m.mode === "transport"
                                ? "∂u/∂t = " +
                                  m.coefficient +
                                  " Δu − (" +
                                  [m.vx, m.vy, m.vz].join(", ") +
                                  ") · ∇u + " +
                                  m.source
                                : m.mode === "propagation"
                                  ? "∂²u/∂t² = " +
                                    m.coefficient +
                                    "² Δu − " +
                                    m.damping +
                                    " ∂u/∂t + " +
                                    m.source +
                                    " ; ∂u/∂t(0) = " +
                                    m.velocity
                                  : m.mode === "wave"
                                    ? "∂²u/∂t² = " + m.coefficient + "² Δu"
                                    : "∂u/∂t = " + m.coefficient + " Δu"}
                        </>
                    )}
                </code>
                <p>
                    {m.inputs
                        .map((p) => p.symbol + " = " + p.label)
                        .join(" · ")}
                </p>
                <blockquote>{m.evidence}</blockquote>
                <a href={m.url} target="_blank" rel="noreferrer">
                    Source ↗
                </a>
            </details>
        </section>
    );
}

export function activateSpatial(root: HTMLElement, solve: typeof solveSpatial) {
    const ctrl = new AbortController(),
        opt = { signal: ctrl.signal };
    root.querySelectorAll<HTMLElement>(".rr-space").forEach((box) => {
        const plan = JSON.parse(box.dataset.plan!) as Plan;
        const canvas = box.querySelector("canvas")!,
            ctx = canvas.getContext("2d");
        if (!ctx) return;
        const range = (key: string) =>
            box.querySelector<HTMLInputElement>("[data-" + key + "]")!;
        const spin = range("spin"),
            tilt = range("tilt"),
            seek = range("seek");
        const inputs = Array.from(
            box.querySelectorAll<HTMLInputElement>("[data-param]"),
        );
        const play = box.querySelector<HTMLButtonElement>("[data-play]")!,
            out = box.querySelector("output")!,
            speed = box.querySelector("select")!;
        const en = box.lang === "en",
            space = plan.mode === "space";
        const fmt = (v: number) =>
            v.toLocaleString(en ? "en-US" : "fr-FR", {
                maximumFractionDigits: 5,
            });
        let sol: ReturnType<typeof solve> | undefined,
            raf = 0,
            last = 0;
        function pause() {
            cancelAnimationFrame(raf);
            raf = 0;
            play.textContent = en ? "Play" : "Lire";
        }
        ctrl.signal.addEventListener("abort", pause);
        function draw() {
            if (!sol || !ctx) return;
            const { n, scale, frames, axes } = sol;
            const a = (spin.valueAsNumber * Math.PI) / 180,
                b = (tilt.valueAsNumber * Math.PI) / 180;
            const project = (
                x: number,
                y: number,
                z: number,
            ): [number, number] => [
                450 + 155 * (x * Math.cos(a) - y * Math.sin(a)),
                270 +
                    155 *
                        ((x * Math.sin(a) + y * Math.cos(a)) * Math.sin(b) -
                            z * Math.cos(b)),
            ];
            const index = Math.round(
                    (seek.valueAsNumber / plan.duration) * (frames.length - 1),
                ),
                frame = frames[index];
            const time =
                fmt((index * plan.duration) / (frames.length - 1)) + " s";
            ctx.fillStyle = "#0a2035";
            ctx.fillRect(0, 0, 900, 540);
            ctx.lineWidth = 1.5;
            ctx.strokeStyle = "#577288";
            ctx.fillStyle = "#d2e7fb";
            ctx.font = "22px sans-serif";
            for (let j = 0; j <= 10; j++) {
                const u = j / 5 - 1,
                    z = space ? -1 : 0;
                ctx.beginPath();
                ctx.moveTo(...project(u, -1, z));
                ctx.lineTo(...project(u, 1, z));
                ctx.moveTo(...project(-1, u, z));
                ctx.lineTo(...project(1, u, z));
                ctx.stroke();
            }
            let point: [number, number];
            if (space) {
                for (let i = 0; i < 3; i++) {
                    const q = [0, 0, 0];
                    q[i] = 1.25;
                    const end = project(q[0], q[1], q[2]);
                    ctx.beginPath();
                    ctx.moveTo(...project(0, 0, 0));
                    ctx.lineTo(...end);
                    ctx.stroke();
                    ctx.fillText("xyz"[i], ...end);
                }
                const fit = range("fit").checked;
                const equal = Math.max(...axes.map((ax) => ax.radius));
                const pos = (q: Float64Array) => {
                    const v = q.map(
                        (value, i) =>
                            (value - axes[i].center) /
                            ((fit && axes[i].radius) || equal),
                    );
                    return project(v[0], v[1], v[2]);
                };
                ctx.beginPath();
                frames.forEach((q, i) => {
                    ctx.lineTo(...pos(q));
                    if (i === index) {
                        ctx.strokeStyle = "#56e9cd";
                        ctx.lineWidth = 5;
                        ctx.stroke();
                        ctx.beginPath();
                        ctx.moveTo(...pos(q));
                    }
                });
                ctx.strokeStyle = "#63819c";
                ctx.lineWidth = 2;
                ctx.stroke();
                point = pos(frame);
                out.textContent =
                    time +
                    " · " +
                    Array.from(
                        frame,
                        (v, i) => "xyz"[i] + " = " + fmt(v) + " m",
                    ).join(" · ");
            } else if (plan.volume) {
                const slice = range("slice").valueAsNumber,
                    cut = range("cut").checked;
                const w = n + 1;
                const xyz = (i: number) => [
                    i % w,
                    Math.floor(i / w) % w,
                    Math.floor(i / (w * w)),
                ];
                const pos = (x: number, y: number, z: number) =>
                    project(
                        ((2 * x) / n - 1) * 0.84,
                        ((2 * y) / n - 1) * 0.84,
                        ((2 * z) / n - 1) * 0.84,
                    );
                for (let d = 0; d < 3; d++)
                    for (const j of [0, n])
                        for (const k of [0, n]) {
                            const edge = (q: number) =>
                                d === 0
                                    ? pos(q, j, k)
                                    : d === 1
                                      ? pos(j, q, k)
                                      : pos(j, k, q);
                            ctx.beginPath();
                            ctx.moveTo(...edge(0));
                            ctx.lineTo(...edge(n));
                            ctx.stroke();
                        }
                const cells = [];
                for (let i = 0; i < frame.length; i++) {
                    const [x, y, z] = xyz(i);
                    if (cut && z !== slice) continue;
                    cells.push({
                        i,
                        x,
                        y,
                        z,
                        depth:
                            (x * Math.sin(a) + y * Math.cos(a)) * Math.cos(b) +
                            z * Math.sin(b),
                    });
                }
                cells.sort((l, r) => l.depth - r.depth);
                for (const cell of cells) {
                    const { x, y, z, i } = cell;
                    const v = frame[i] / scale;
                    ctx.fillStyle =
                        "hsl(" +
                        (196 - 145 * v) +
                        " 85% " +
                        (42 + 15 * Math.abs(v)) +
                        "%)";
                    ctx.globalAlpha = cut ? 0.95 : 0.04 + 0.32 * Math.abs(v);
                    const [px, py] = pos(x, y, z);
                    ctx.beginPath();
                    ctx.arc(px, py, cut ? 8 : 5, 0, Math.PI * 2);
                    ctx.fill();
                }
                ctx.globalAlpha = 1;
                point = pos(n / 4, n / 4, slice);
                const value = frame[(n / 4) * (1 + w) + slice * w * w];
                out.textContent =
                    time +
                    " · u(¼, ¼, " +
                    fmt(slice / n) +
                    ") = " +
                    fmt(value) +
                    " " +
                    plan.unit;
                const min = Math.min(...frame),
                    max = Math.max(...frame);
                ctx.fillStyle = "#ecf8ff";
                ctx.fillText(
                    "Min " + fmt(min) + "    Max " + fmt(max),
                    430,
                    514,
                );
                for (let i = 0; i < 140; i++) {
                    const v = i / 70 - 1;
                    ctx.fillStyle =
                        "hsl(" +
                        (196 - 145 * v) +
                        " 85% " +
                        (42 + 15 * Math.abs(v)) +
                        "%)";
                    ctx.fillRect(632 + i, 22, 1, 13);
                }
                ctx.fillStyle = "#ecf8ff";
                ctx.fillText("−", 610, 37);
                ctx.fillText("+", 780, 37);
            } else {
                const nodes = Array.from(frame, (v, i) =>
                    project(
                        ((i % (n + 1)) / n) * 2 - 1,
                        (Math.floor(i / (n + 1)) / n) * 2 - 1,
                        (0.8 * v) / scale,
                    ),
                );
                const cells: number[] = [];
                for (let j = 0; j < n; j++)
                    for (let i = 0; i < n; i++) cells.push(j * (n + 1) + i);
                const depth = (i: number) =>
                    (i % (n + 1)) * Math.sin(a) +
                    Math.floor(i / (n + 1)) * Math.cos(a);
                cells.sort((i, j) => depth(i) - depth(j));
                ctx.strokeStyle = "#102e4866";
                ctx.lineWidth = 1;
                for (const i of cells) {
                    const ids = [i, i + 1, i + n + 2, i + n + 1];
                    const v =
                        ids.reduce((sum, k) => sum + frame[k], 0) / (4 * scale);
                    ctx.fillStyle =
                        "hsl(" +
                        (197 - 125 * v) +
                        " 73% " +
                        (41 + 18 * Math.abs(v)) +
                        "%)";
                    ctx.beginPath();
                    for (const id of ids) ctx.lineTo(...nodes[id]);
                    ctx.closePath();
                    ctx.fill();
                    ctx.stroke();
                }
                const center = (frame.length - 1) / 2;
                point = nodes[center];
                out.textContent =
                    time +
                    " · Centre = " +
                    fmt(frame[center]) +
                    " " +
                    plan.unit;
            }
            ctx.fillStyle = "#ffae49";
            ctx.beginPath();
            ctx.arc(...point, 8, 0, 2 * Math.PI);
            ctx.fill();
            ctx.fillStyle = "#ecf8ff";
            ctx.fillText(time, 22, 36);
            ctx.fillText(space ? "x, y, z · m" : "u · " + plan.unit, 22, 514);
        }
        function update() {
            pause();
            const values = inputs.map((i) => {
                i.parentElement!.querySelector("span")!.textContent = fmt(
                    i.valueAsNumber,
                );
                return i.valueAsNumber;
            });
            try {
                sol = solve(plan, values);
                play.disabled = seek.disabled = false;
                canvas.hidden = false;
                draw();
            } catch (error) {
                sol = undefined;
                canvas.hidden = true;
                play.disabled = seek.disabled = true;
                const reason = error instanceof Error ? error.message : "";
                const explanations: Record<string, string> = {
                    energy: "L’énergie calculée est incompatible avec l’amortissement.",
                    mass: "La quantité totale du champ n’est pas conservée.",
                    period: "Les valeurs initiales ne coïncident pas sur les faces périodiques.",
                    boundary:
                        "Le profil initial ne respecte pas les conditions aux limites.",
                    negative:
                        "Le modèle produit une valeur négative pour une grandeur positive.",
                    speed: "La vitesse varie alors que le mouvement demandé est uniforme.",
                    budget: "Le pas de temps stable exige trop de calculs. Réduisez les coefficients.",
                    extrema:
                        "Le calcul introduit un nouvel extrême non physique.",
                };
                out.textContent =
                    !en && explanations[reason]
                        ? explanations[reason]
                        : en
                          ? "Invalid field or excessive computational cost."
                          : "Profil incompatible ou coût de calcul excessif. Vérifiez les bords et les paramètres.";
            }
        }
        function tick(now: number) {
            seek.value = String(
                Math.min(
                    plan.duration,
                    seek.valueAsNumber +
                        ((now - last) *
                            Number(speed.value) *
                            Math.min(1, plan.duration / 2)) /
                            1000,
                ),
            );
            last = now;
            draw();
            if (seek.valueAsNumber >= plan.duration) pause();
            else raf = requestAnimationFrame(tick);
        }
        play.addEventListener(
            "click",
            () => {
                if (raf) return pause();
                if (seek.valueAsNumber >= plan.duration) seek.value = "0";
                last = performance.now();
                play.textContent = "Pause";
                raf = requestAnimationFrame(tick);
            },
            opt,
        );
        seek.addEventListener(
            "input",
            () => {
                pause();
                draw();
            },
            opt,
        );
        for (const i of inputs) i.addEventListener("input", update, opt);
        for (const i of [spin, tilt]) i.addEventListener("input", draw, opt);
        canvas.addEventListener(
            "pointerdown",
            (e) => canvas.setPointerCapture(e.pointerId),
            opt,
        );
        canvas.addEventListener(
            "pointermove",
            (e) => {
                if (canvas.hasPointerCapture(e.pointerId)) {
                    spin.value = String(
                        ((spin.valueAsNumber + e.movementX + 540) % 360) - 180,
                    );
                    tilt.value = String(tilt.valueAsNumber - e.movementY);
                    draw();
                }
            },
            opt,
        );
        range("cut")?.addEventListener("change", draw, opt);
        range("slice")?.addEventListener("input", draw, opt);
        range("fit")?.addEventListener("change", draw, opt);
        range("reset").addEventListener(
            "click",
            () => {
                for (const i of [...inputs, seek, spin, tilt])
                    i.value = i.defaultValue;
                speed.value = "1";
                if (plan.volume) {
                    range("cut").checked = false;
                    range("slice").value = "4";
                }
                if (space) range("fit").checked = true;
                update();
            },
            opt,
        );
        update();
    });
    return () => ctrl.abort();
}
