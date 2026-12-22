import type { Motion } from "./ResearchMotion";
import { compileFormula } from "./ResearchSimulation";

export type FieldModel = Pick<
    Motion,
    "title" | "inputs" | "duration" | "url" | "evidence" | "limits"
> & { mask: string } & (
        | {
              mode: "coupled";
              du: string;
              dv: string;
              initialU: string;
              initialV: string;
              reactionU: string;
              reactionV: string;
              unit: string;
          }
        | {
              mode: "flow";
              volume3d?: boolean;
              lid: string;
              viscosity: string;
              forceX: string;
              forceY: string;
          }
    );
type Plan = {
    resolution: number;
    volume: boolean;
    flow: boolean;
    duration: number;
    programs: string[][];
};
export function fieldPlan(m: FieldModel): Plan | undefined {
    if (
        !m ||
        !Array.isArray(m.inputs) ||
        !m.inputs.length ||
        m.inputs.length > 5 ||
        !Number.isFinite(m.duration) ||
        m.duration <= 0 ||
        m.duration > (m.mode === "coupled" ? 1000 : 30) ||
        ![m.title, m.evidence, m.url, m.limits].every(
            (x) => typeof x === "string" && x.length > 0 && x.length < 2200,
        ) ||
        (m.url !== "#question" && !/^https?:\/\//i.test(m.url))
    )
        return;
    const names = m.inputs.map((p) => p?.symbol ?? "");
    const volume = m.mode === "flow" && m.volume3d === true;
    const reserved = [
        ...(volume ? ["z"] : []),
        "x",
        "y",
        "u",
        "v",
        "t",
        "sin",
        "cos",
        "sqrt",
        "exp",
        "pi",
        "π",
    ];
    if (
        new Set(names).size !== names.length ||
        m.inputs.some(
            (p, i) =>
                !p ||
                typeof p.unit !== "string" ||
                typeof p.label !== "string" ||
                !/^[a-zA-Z][a-zA-Z_0-9]*$/.test(names[i]) ||
                reserved.includes(names[i]) ||
                ![p.min, p.max, p.value].every(Number.isFinite) ||
                p.min >= p.max ||
                p.value < p.min ||
                p.value > p.max,
        )
    )
        return;
    const flow = m.mode === "flow";
    const fields = flow
        ? [m.mask, m.viscosity, m.lid, m.forceX, m.forceY]
        : [
              m.mask,
              m.du,
              m.dv,
              m.initialU,
              m.initialV,
              m.reactionU,
              m.reactionV,
          ];
    const programs: string[][] = [];
    for (const [j, raw] of fields.entries()) {
        if (typeof raw !== "string" || raw.length > 140) return;
        const expr = raw
            .trim()
            .replace(/^\+\s*/, "")
            .replace(/[\p{L}_][\p{L}_0-9]*/gu, (w) =>
                /^(pi|π)$/i.test(w)
                    ? "pi"
                    : reserved.includes(w)
                      ? w
                      : ("abcde"[names.indexOf(w)] ?? "?"),
            );
        const code = compileFormula(
            expr,
            names.length,
            j === 1 || j === 2
                ? "initial"
                : j >= 5
                  ? "force"
                  : volume
                    ? "volume"
                    : "surface",
        );
        if (!code) return;
        if ((j === 1 || j === 2) && names.includes(raw.trim())) {
            const unit = m.inputs[names.indexOf(raw.trim())].unit
                .replace(/[ ^]/g, "")
                .replace("²", "2");
            if (
                unit !== (flow && j === 2 ? "m/s" : "m2/s") &&
                !(!flow && ["1", "-", "", "sansunité"].includes(unit))
            )
                return;
        }
        programs.push(code);
    }
    if (names.some((_, i) => !programs.flat().includes("abcde"[i]))) return;
    if (!flow && !programs[5].includes("v") && !programs[6].includes("u"))
        return;
    return {
        flow,
        volume,
        resolution: volume ? 20 : flow ? 24 : 40,
        duration: m.duration,
        programs,
    };
}

// Offline exports call the same bounded solver. Expressions are postfix data.
export function solveFields(
    plan: Plan,
    params: number[],
    override?: Int8Array,
) {
    const { flow, duration, programs } = plan;
    const n = plan.resolution,
        w = n + 2,
        plane = w * w,
        N = plane * (plan.volume ? w : 1),
        h = 1 / n;
    if (
        plan.volume
            ? !flow || ![12, 20, 28].includes(n)
            : n !== (flow ? 24 : 40)
    )
        throw Error("grid");
    const array = () => new Float64Array(N);
    const env: Record<string, number> = {
        pi: Math.PI,
        x: 0,
        y: 0,
        t: 0,
        u: 0,
        v: 0,
    };
    params.forEach((v, i) => (env["abcde"[i]] = v));
    const stack = new Float64Array(144);
    function calc(index: number) {
        let k = 0;
        for (const op of programs[index]) {
            if (Object.prototype.hasOwnProperty.call(env, op))
                stack[k++] = env[op];
            else if (op === "neg") stack[k - 1] *= -1;
            else if (
                op === "sin" ||
                op === "cos" ||
                op === "sqrt" ||
                op === "exp"
            )
                stack[k - 1] = Math[op](stack[k - 1]);
            else if ("+-*/^".includes(op)) {
                const b = stack[--k],
                    a = stack[k - 1];
                stack[k - 1] =
                    op === "+"
                        ? a + b
                        : op === "-"
                          ? a - b
                          : op === "*"
                            ? a * b
                            : op === "/"
                              ? a / b
                              : a ** b;
            } else stack[k++] = Number(op);
            if (!Number.isFinite(stack[k - 1])) throw Error("formula");
        }
        return stack[0];
    }
    const d = calc(1),
        e = calc(2);
    if (!(d > 0) || (!flow && e < 0)) throw Error("diffusion");
    let u = array(),
        v = array(),
        a = array(),
        b = array();
    const active = new Uint8Array(N),
        cells: number[] = [],
        fx = array(),
        fy = array();
    function locate(i: number) {
        env.x = ((i % w) - 0.5) * h;
        env.z = (Math.floor(i / plane) - 0.5) * h;
        env.y = ((Math.floor(i / w) % w) - 0.5) * h;
    }
    for (let z = plan.volume ? 1 : 0; z <= (plan.volume ? n : 0); z++)
        for (let y = 1; y <= n; y++)
            for (let x = 1; x <= n; x++) {
                const i = z * plane + y * w + x;
                locate(i);
                if (override?.[i] ? override[i] < 0 : calc(0) <= 0) continue;
                active[i] = 1;
                cells.push(i);
                if (flow) {
                    fx[i] = calc(3);
                    fy[i] = calc(4);
                } else {
                    u[i] = calc(3);
                    v[i] = calc(4);
                }
            }
    if (cells.length < 4) throw Error("domain");
    let vz = array(),
        c = array();
    const dirs = [-1, 1, -w, w, ...(plan.volume ? [-plane, plane] : [])];
    const frames: { u: Float64Array; v: Float64Array; z: Float64Array }[] = [];
    let peak = 0,
        residual = 0;
    function save() {
        const first = array(),
            second = array(),
            third = array();
        for (const i of cells) {
            first[i] = flow ? (u[i] + u[i - 1]) / 2 : u[i];
            second[i] = flow ? (v[i] + v[i - w]) / 2 : v[i];
            if (plan.volume) third[i] = (vz[i] + vz[i - plane]) / 2;
            peak = Math.max(
                peak,
                flow
                    ? Math.hypot(first[i], second[i], third[i])
                    : Math.max(Math.abs(first[i]), Math.abs(second[i])),
            );
        }
        frames.push({ u: first, v: second, z: third });
    }
    // Separate the local reaction from the diffusive contribution at t=0.
    const mid = cells.reduce((best, i) => {
        const distance = (j: number) =>
            ((j % w) - (n + 1) / 2) ** 2 +
            (Math.floor(j / w) - (n + 1) / 2) ** 2;
        return distance(i) < distance(best) ? i : best;
    });
    let rates: number[] = [];
    if (!flow) {
        locate(mid);
        env.u = u[mid];
        env.v = v[mid];
        rates = [calc(5), calc(6)];
    }
    save();
    const sub = Math.max(
        1,
        Math.ceil(
            ((duration / 100) *
                (flow
                    ? (plan.volume ? 6 : 4) * d * n * n + 2 * Math.abs(e) * n
                    : duration > 30
                      ? 1.44
                      : 12)) /
                (plan.volume ? 0.48 : 0.72),
        ),
    );
    if (
        sub > (plan.volume ? 18 : flow ? 12 : 20) ||
        (!flow &&
            cells.length * sub * (programs[5].length + programs[6].length) >
                1800000)
    )
        throw Error("budget");
    const dt = duration / (100 * sub);
    // MAC grid: u and v are right and top face velocities. Disabled
    // faces carry zero normal flux; reflected tangential ghosts impose no slip.
    const axes = plan.volume ? [1, w, plane] : [1, w];
    const faces = axes.map((axis) => cells.filter((i) => active[i + axis]));
    const degree = active.map((_, i) =>
        dirs.reduce((s, j) => s + (active[i + j] || 0), 0),
    );
    function flowStep() {
        // Each component lives on its own faces. Interpolate transverse
        // velocities from the four adjacent faces before upwinding.
        const current = [u, v, vz],
            next = [a, b, c],
            loads = [fx, fy];
        for (let k = 0; k < axes.length; k++) {
            const axis = axes[k],
                f = current[k],
                force = loads[k];
            for (const i of faces[k]) {
                const center = f[i];
                let rate = force ? (force[i] + force[i + axis]) / 2 : 0;
                let courant = 0;
                for (let j = 0; j < axes.length; j++) {
                    const offset = axes[j],
                        g = current[j];
                    const speed =
                        k === j
                            ? center
                            : (g[i] +
                                  g[i + axis] +
                                  g[i - offset] +
                                  g[i - offset + axis]) /
                              4;
                    const wall =
                        k === 0 && j === 1 && Math.floor(i / w) % w === n
                            ? e
                            : 0;
                    const lo =
                        k === j ||
                        (active[i - offset] && active[i - offset + axis])
                            ? f[i - offset]
                            : -center;
                    const hi =
                        k === j ||
                        (active[i + offset] && active[i + offset + axis])
                            ? f[i + offset]
                            : 2 * wall - center;
                    rate +=
                        d * n * n * (lo + hi - 2 * center) -
                        n * speed * (speed >= 0 ? center - lo : hi - center);
                    courant += Math.abs(speed) * n + 2 * d * n * n;
                }
                if (dt * courant > 0.96) throw Error("cfl");
                next[k][i] = center + dt * rate;
            }
        }
        // In-place pressure projection with successive over-relaxation.
        let err = 0;
        for (let iter = 0; iter < (plan.volume ? 400 : 220); iter++) {
            err = 0;
            for (const i of cells) {
                if (!degree[i]) continue;
                const div =
                    a[i] -
                    a[i - 1] +
                    b[i] -
                    b[i - w] +
                    (plan.volume ? c[i] - c[i - plane] : 0);
                err = Math.max(err, Math.abs(div) * n);
                const delta = ((plan.volume ? 1.78 : 1.65) * div) / degree[i];
                if (active[i + 1]) a[i] -= delta;
                if (active[i - 1]) a[i - 1] += delta;
                if (active[i + w]) b[i] -= delta;
                if (active[i - w]) b[i - w] += delta;
                if (plan.volume) {
                    if (active[i + plane]) c[i] -= delta;
                    if (active[i - plane]) c[i - plane] += delta;
                }
            }
            if (err < (plan.volume ? 1e-6 : 1e-5)) break;
        }
        let actual = 0;
        for (const i of cells)
            actual = Math.max(
                actual,
                Math.abs(
                    a[i] -
                        a[i - 1] +
                        b[i] -
                        b[i - w] +
                        (plan.volume ? c[i] - c[i - plane] : 0),
                ) * n,
            );
        if (!Number.isFinite(actual) || actual > (plan.volume ? 1e-5 : 0.002))
            throw Error("divergence");
        residual = Math.max(residual, actual);
    }
    // Implicit line solves split at walls. Missing neighbours contribute
    // zero flux, including at the edges of a hole or disconnected region.
    const upper = array();
    function diffuse(f: Float64Array, rate: number, stride: number) {
        if (!rate) return;
        const r = rate * n * n * dt;
        for (const i of cells) {
            const left = active[i - stride] ? r : 0,
                right = active[i + stride] ? r : 0;
            const pivot = 1 + left + right - left * upper[i - stride];
            upper[i] = right / pivot;
            f[i] = (f[i] + left * f[i - stride]) / pivot;
        }
        for (let j = cells.length - 1; j >= 0; j--) {
            const i = cells[j];
            f[i] += upper[i] * f[i + stride];
        }
    }
    for (let step = 0; step < 100 * sub; step++) {
        env.t = step * dt;
        if (flow) flowStep();
        else {
            for (const i of cells) {
                locate(i);
                env.u = u[i];
                env.v = v[i];
                a[i] = u[i] + dt * calc(5);
                b[i] = v[i] + dt * calc(6);
                if (
                    !Number.isFinite(a[i] + b[i]) ||
                    Math.max(Math.abs(a[i]), Math.abs(b[i])) > 1e7
                )
                    throw Error("unstable");
            }
            diffuse(a, d, 1);
            diffuse(a, d, w);
            diffuse(b, e, 1);
            diffuse(b, e, w);
        }
        [a, u] = [u, a];
        [b, v] = [v, b];
        if (plan.volume) [c, vz] = [vz, c];
        if ((step + 1) % sub === 0) save();
    }
    if (!peak || !Number.isFinite(peak)) throw Error("flat");
    return { n, w, active, frames, peak, residual, d, e, mid, rates };
}

// Read a pair of explicit LaTeX evolution laws. Only a constant
// diffusivity followed by a Laplacian and a polynomial RHS is supported.
function sourcedReactions(m: Extract<FieldModel, { mode: "coupled" }>) {
    if (
        typeof m.evidence !== "string" ||
        !Array.isArray(m.inputs) ||
        m.inputs.some((p) => !p?.symbol)
    )
        return;
    const text = m.evidence
        .replace(/\\(?:begin|end)\{align\*?\}/g, "")
        .replace(/[\s&$]/g, "");
    const rows = text.split(/\\{2,}(?=\\frac)/);
    if (rows.length !== 2) return;
    const names = new Map(
        m.inputs.map((p) => [
            p.symbol!.toLowerCase().replace(/_/g, ""),
            p.symbol,
        ]),
    );
    if (names.size !== m.inputs.length) return;
    const laws = rows.map((row, i) => {
        const parsed = row.match(
            /^\\frac\{\\partial([a-z])\}\{\\partial[tT]\}=([a-z](?:_[a-z])?)\\nabla\^2([a-z])([+-][a-z0-9.+*/()^-]+)$/i,
        );
        if (
            !parsed ||
            parsed[1] !== parsed[3] ||
            parsed[1].toLowerCase() !== "uv"[i]
        )
            return;
        const diffusion = names.get(parsed[2].replace("_", "").toLowerCase());
        if (!diffusion) return;
        const reaction = parsed[4]
            .replace(/([a-z0-9)])(?=[a-z(])/gi, "$1*")
            .replace(/[a-z]/gi, (c) => {
                const name = c.toLowerCase();
                return name === "u" || name === "v"
                    ? name
                    : (names.get(name) ?? "?");
            });
        return { diffusion, reaction };
    });
    const [u, v] = laws;
    if (!u || !v) return;
    return {
        du: u.diffusion,
        dv: v.diffusion,
        reactionU: u.reaction,
        reactionV: v.reaction,
    };
}

export function prepareFields(m: FieldModel, question = ""): FieldModel {
    if (m.mode !== "coupled") return initialConditions(m, question);
    const source = sourcedReactions(m);
    if (!source) return initialConditions(m, question);
    const dimensionless = /adimension|dimensionless/i.test(m.unit);
    const diffusivities = [source.du, source.dv];
    const inputs = m.inputs.map((p) => {
        const isDiffusion = diffusivities.includes(p.symbol ?? "");
        // For dimensionless, cell-scale coefficients, x spans one unit
        // over N cells. D_grid becomes D_grid/N² in that coordinate.
        const scale =
            isDiffusion &&
            dimensionless &&
            p.value >= 0.01 &&
            !question.includes("=")
                ? 40 ** 2
                : 1;
        return {
            ...p,
            unit: dimensionless ? "1" : p.unit,
            min: Math.min(p.min, p.value / 2) / scale,
            max: Math.max(p.max, p.value * 1.5) / scale,
            value: p.value / scale,
        };
    });
    const rescaled = inputs.some((p, i) => p.value !== m.inputs[i].value);
    let candidate = {
        ...m,
        ...source,
        inputs,
        limits:
            "Les termes de réaction sont lus dans les équations citées. Les réglages sont illustratifs." +
            (rescaled
                ? " Le domaine est ramené à une unité. Les diffusivités par maille sont divisées par le carré de la résolution."
                : ""),
    };
    if (
        rescaled &&
        /perturbation centrale/i.test(question) &&
        !/[xy]/.test(m.initialV)
    ) {
        // A localized exchange between fields gives a nonuniform starting
        // point while leaving their sum unchanged at initialization.
        const blob = "exp(-100*((x-0.5)^2+(y-0.5)^2))";
        candidate = {
            ...candidate,
            initialU: "1-0.5*" + blob,
            initialV: "0.5*" + blob,
            limits:
                candidate.limits +
                " La perturbation centrale transfère localement une partie de U vers V.",
        };
    }
    return initialConditions(candidate, question);
}

// Reconstruct a centered Gaussian only when its radius, both asymptotes
// and both central values are explicitly specified in the question.
export function initialConditions(m: FieldModel, question = ""): FieldModel {
    // A model may emit a 2D inequality for a 3D solid. Only override it
    // for an unambiguous single centred obstacle in the unit domain.
    if (m.mode === "flow" && m.volume3d) {
        const centered =
            /(?:obstacle sphérique|sphère) (?:centré[e]?|au centre)|cent(?:er|re)ed (?:spherical obstacle|sphere)/i.test(
                question,
            );
        const shape = question.match(
            /\bobstacle sphérique de rayon (0[.,]\d+)\s*m\s+au centre\b/i,
        );
        if (
            (!shape && !centered) ||
            /sans (?:un )?obstacle sphérique/i.test(question) ||
            (
                question
                    .replace(/\bsans obstacle\b/gi, "")
                    .match(/\b(?:obstacles?|sphères?)\b/gi) ?? []
            ).length > 1 ||
            /\b(?:et|ou) (?:un |une |des |deux )?(?:cylindre|sphère|paroi interne|cube|solide)/i.test(
                question,
            )
        )
            return m;
        if (shape && !/cube de 1\s*m\b/i.test(question)) return m;
        const radial = m.inputs.find(
            (p) => p.unit === "m" && /rayon|radius/i.test(p.label),
        );
        const radius = shape
            ? Number(shape[1].replace(",", "."))
            : radial?.value;
        if (!radius || radius <= 0 || radius >= 0.5) return m;
        const symbol = shape ? String(radius) : radial?.symbol;
        if (!symbol) return m;
        const mask = "(x-0.5)^2+(y-0.5)^2+(z-0.5)^2-(" + symbol + ")^2";
        // Drop controls for displaced centres. Keep pressure/velocity controls
        // and expose the model's radius only inside the unit cube.
        const used = new Set(
            [mask, m.forceX, m.forceY, m.viscosity, m.lid]
                .join(" ")
                .match(/[a-z_][a-z_0-9]*/gi),
        );
        const inputs = m.inputs
            .filter((p) => p.symbol && used.has(p.symbol))
            .map((p) =>
                p.symbol === symbol
                    ? {
                          ...p,
                          min: Math.max(p.min, Math.sqrt(3) / 40),
                          max: Math.min(p.max, 0.499),
                      }
                    : p,
            );
        return { ...m, mask, inputs };
    }
    if (m.mode !== "coupled" || !/gaussien|gaussian/i.test(question)) return m;
    const text = question.replace(/(\d),(?=\d)/g, "$1.");
    const radius = text.match(
        /(?:rayon|radius)\s+(\d+(?:\.\d+)?)\s*(?:\(|,|;)/i,
    );
    const center = text.match(
        /\bu\s*=\s*(\d+(?:\.\d+)?)\s*(?:et|and|,)\s*v\s*=\s*(\d+(?:\.\d+)?)\s+(?:au centre|at the cent(?:er|re))\b/i,
    );
    const far = text.match(
        /\bu\s*=\s*(\d+(?:\.\d+)?)\s*(?:et|and|,)\s*v\s*=\s*(\d+(?:\.\d+)?)\s+(?:loin du centre|far from the cent(?:er|re))\b/i,
    );
    if (
        !radius ||
        !center ||
        !far ||
        Number(radius[1]) <= 0 ||
        Number(radius[1]) > 1 ||
        /\b(?:x|y)\s*=/i.test(text)
    )
        return m;
    const field = (i: number) =>
        far[i] +
        "+(" +
        center[i] +
        "-" +
        far[i] +
        ")*exp(-1*((x-0.5)^2+(y-0.5)^2)/" +
        radius[1] +
        "^2)";
    const candidate = { ...m, initialU: field(1), initialV: field(2) };
    return fieldPlan(candidate) ? candidate : m;
}

// No inferred equations or default coefficients. Only accept two explicit
// local terms, named numeric parameters, an explicit duration and a fully
// specified centred Gaussian. Use the same bounded compiler as the solver.
export function requestedFields(
    question: string,
    en = false,
): FieldModel | undefined {
    if (
        !/EDP couplées/i.test(question) ||
        !/carré unité/i.test(question) ||
        !/sans flux/i.test(question) ||
        !/adimensionn/i.test(question)
    )
        return;
    const text = question.replace(/(\d),(?=\d)/g, "$1.");
    const terms = text.match(
        /(?:termes|réactions)\s+([a-z0-9_+*/^(). -]{1,140}?)\s+et\s+([a-z0-9_+*/^(). -]{1,140}?)(?:\.(?=\s|$)|[;,])/i,
    );
    const duration = text.match(/durée\s+(\d+(?:\.\d+)?)\s+unités/i);
    if (!terms || !duration) return;
    const inputs = [];
    for (const [, symbol, num] of text.matchAll(
        /\b([A-Za-z][A-Za-z0-9_]*)\s*=\s*(\d+(?:\.\d+)?)(?=[\s,;)])/g,
    )) {
        if (symbol === "u" || symbol === "v") continue;
        const value = Number(num);
        if (!(value > 0) || !Number.isFinite(value)) return;
        inputs.push({
            label: symbol,
            symbol,
            unit: "1",
            min: value / 2,
            value,
            max: value * 1.5,
        });
    }
    const du = inputs.find((p) => p.symbol.toLowerCase() === "du");
    const dv = inputs.find((p) => p.symbol.toLowerCase() === "dv");
    if (!du || !dv) return;
    const m: FieldModel = {
        mode: "coupled",
        title: en
            ? "Exploring the specified equations"
            : "Explorer les équations de la question",
        inputs,
        mask: "1",
        duration: Number(duration[1]),
        unit: "1",
        du: du.symbol,
        dv: dv.symbol,
        initialU: "",
        initialV: "",
        reactionU: terms[1],
        reactionV: terms[2],
        url: "#question",
        evidence: terms[0],
        limits: en
            ? "Dimensionless example with no boundary flux."
            : "Exemple adimensionné à flux nul aux bords. Les curseurs permettent de faire varier chaque valeur de moitié dans les deux sens.",
    };
    const result = initialConditions(m, question);
    return result !== m && fieldPlan(result) ? result : undefined;
}

export function FieldLab({ model: m, en }: { model: FieldModel; en: boolean }) {
    const plan = fieldPlan(m);
    if (!plan)
        return (
            <p>
                {en
                    ? "Invalid field model"
                    : "Modèle non affiché. Les équations ou les unités sont incompatibles."}
            </p>
        );
    return (
        <section
            className="rr-lab rr-fields"
            lang={en ? "en" : "fr"}
            data-plan={JSON.stringify(plan)}
        >
            <small>
                {plan.volume
                    ? "Navier–Stokes · 3D"
                    : plan.flow
                      ? "Navier–Stokes · 2D"
                      : "EDP × 2 · 2D"}
            </small>
            <h3>{m.title}</h3>
            {m.url === "#question" && (
                <p>
                    {en
                        ? "Calculated from the question. These results have not been independently validated."
                        : "Ce calcul utilise les équations et les valeurs fournies dans la question. Il illustre leurs conséquences numériques et ne constitue pas une validation expérimentale."}
                </p>
            )}
            {plan.volume && (
                <label>
                    {en
                        ? "Depth · edit one slice at a time"
                        : "Profondeur · dessinez les obstacles coupe par coupe"}{" "}
                    <input
                        type="range"
                        min="1"
                        max={plan.resolution}
                        defaultValue={plan.resolution / 2}
                        data-depth=""
                    />
                </label>
            )}
            <canvas
                aria-label={m.title}
                width="640"
                height="640"
                style={{
                    width: "100%",
                    maxWidth: 540,
                    display: "block",
                    margin: "auto",
                    borderRadius: 12,
                    touchAction: "none",
                }}
            />
            <output aria-live="off" />
            {plan.volume && (
                <figure style={{ margin: "1em 0" }}>
                    <canvas
                        data-cube=""
                        width="620"
                        height="470"
                        style={{ width: "100%", borderRadius: 12 }}
                        aria-label={
                            en ? "Velocity in the cube" : "Vitesse dans le cube"
                        }
                    />
                    <figcaption>
                        {en
                            ? "Orange marks walls. Blue marks the selected slice. Brighter dots mean faster flow."
                            : "Les obstacles sont en orange et la coupe sélectionnée en bleu. Les points les plus lumineux indiquent les vitesses les plus fortes."}
                    </figcaption>
                    <label>
                        {en ? "Rotation" : "Angle de vue"}{" "}
                        <input
                            data-angle=""
                            type="range"
                            min="-180"
                            max="180"
                            defaultValue="32"
                        />
                    </label>
                </figure>
            )}
            <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
                <button type="button" data-play="">
                    {en ? "Play" : "Lire"}
                </button>
                <button type="button" data-reset="">
                    {en ? "Reset" : "Réinitialiser"}
                </button>
                <select aria-label={en ? "Display" : "Affichage"} data-view="">
                    {plan.flow ? (
                        <>
                            <option value="speed">
                                {en ? "Speed" : "Norme de la vitesse"}
                            </option>
                            <option value="u">Vx</option>
                            <option value="v">Vy</option>
                            {plan.volume && <option value="z">Vz</option>}
                        </>
                    ) : (
                        <>
                            <option value="u">U</option>
                            <option value="v">V</option>
                        </>
                    )}
                </select>
                <select aria-label={en ? "Tool" : "Outil"} data-tool="">
                    <option value="probe">{en ? "Measure" : "Sonde"}</option>
                    <option value="solid">
                        {en ? "Draw a wall" : "Tracer un obstacle"}
                    </option>
                    <option value="open">
                        {en ? "Erase a wall" : "Effacer un obstacle"}
                    </option>
                </select>
            </div>
            <input
                data-seek=""
                aria-label={en ? "Time" : "Temps"}
                type="range"
                min="0"
                max="100"
                step="1"
                defaultValue="50"
                style={{ width: "100%" }}
            />
            <p>
                {en
                    ? "Click to sample or drag to edit the geometry."
                    : "Cliquez pour mesurer une valeur. Avec l’outil de dessin, faites glisser le pointeur pour modifier le domaine."}
            </p>
            {m.inputs.map((p) => (
                <label key={p.symbol}>
                    {p.label} · <span /> {p.unit}
                    <input
                        data-param=""
                        type="range"
                        min={p.min}
                        max={p.max}
                        step="any"
                        defaultValue={p.value}
                        style={{ width: "100%" }}
                    />
                </label>
            ))}
            <h4>{en ? "Reading the curves" : "Comment lire les courbes"}</h4>
            <p data-mechanism="" />
            <p data-observation="" />
            <figure style={{ margin: "1.2em 0" }}>
                <canvas
                    data-series=""
                    width="720"
                    height="215"
                    style={{
                        width: "100%",
                        background: "#101e30",
                        borderRadius: 12,
                    }}
                    role="img"
                    aria-label={en ? "Time series" : "Évolution temporelle"}
                />
                <figcaption>
                    {plan.flow
                        ? en
                            ? "Mean and maximum speed inside the fluid (m/s)."
                            : "Vitesse moyenne et vitesse maximale dans le fluide (m/s)."
                        : en
                          ? "Mean values of U and V in the domain."
                          : "Valeurs moyennes de U et V dans le domaine."}
                </figcaption>
            </figure>
            {m.mode === "flow" ? (
                <p>
                    {en
                        ? "Incompressible flow with no-slip walls."
                        : "Écoulement incompressible, avec adhérence aux parois."}
                </p>
            ) : (
                <p>{m.limits}</p>
            )}
            <p>
                {plan.volume
                    ? en
                        ? "Unit cube. Voxel walls."
                        : "Cube unité. Les parois suivent les voxels."
                    : en
                      ? "Illustrative calculation on a unit square. Grid approximation of the walls."
                      : "Calcul illustratif sur un carré unité. Les parois suivent les cellules de la grille."}{" "}
                {plan.volume
                    ? [plan.resolution, plan.resolution, plan.resolution].join(
                          " × ",
                      ) + " · MAC"
                    : plan.flow
                      ? "24 × 24 · MAC"
                      : "40 × 40"}
            </p>
            <details>
                <summary>
                    {en ? "Equations and evidence" : "Équations et source"}
                </summary>
                <p>
                    {m.mode === "flow" ? (
                        <>
                            ∂ₜV + (V·∇)V = −∇p + {m.viscosity} ΔV + ({m.forceX},{" "}
                            {m.forceY}
                            {plan.volume ? ", 0" : ""})<br />
                            ∇·V = 0 · {en ? "Lid" : "Couvercle"} = {m.lid}
                        </>
                    ) : (
                        <>
                            ∂ₜu = {m.du} Δu + ({m.reactionU})<br />
                            ∂ₜv = {m.dv} Δv + ({m.reactionV})<br />
                            u₀ = {m.initialU} · v₀ = {m.initialV}
                        </>
                    )}
                </p>
                <p>
                    {m.inputs
                        .map((p) => p.symbol + " = " + p.label)
                        .join(" · ")}
                </p>
                <p>
                    {en ? "Initial domain" : "Domaine initial"} · {m.mask} &gt;
                    0
                </p>
                <blockquote>{m.evidence}</blockquote>
                {m.url !== "#question" && (
                    <a href={m.url} target="_blank" rel="noreferrer">
                        Source ↗
                    </a>
                )}
            </details>
        </section>
    );
}

export function activateFields(root: HTMLElement, solve: typeof solveFields) {
    const ctrl = new AbortController(),
        opt = { signal: ctrl.signal };
    root.querySelectorAll<HTMLElement>(".rr-fields").forEach((box) => {
        const plan = JSON.parse(box.dataset.plan!) as Plan,
            en = box.lang === "en",
            flow = plan.flow;
        const canvas = box.querySelector("canvas")!,
            out = box.querySelector("output")!;
        const query = (name: string) =>
            box.querySelector<HTMLInputElement>("[data-" + name + "]")!;
        const play = query("play"),
            seek = query("seek"),
            tool = query("tool"),
            view = query("view");
        const inputs = Array.from(
            box.querySelectorAll<HTMLInputElement>("[data-param]"),
        );
        const n = plan.resolution,
            w = n + 2,
            edit = new Int8Array(w * w * (plan.volume ? w : 1));
        const depth = query("depth");
        const slice = () => (depth ? depth.valueAsNumber * w * w : 0);
        const format = (v: number) =>
            v.toLocaleString(en ? "en-US" : "fr-FR", {
                maximumSignificantDigits: 4,
            });
        let result: ReturnType<typeof solve> | undefined,
            raf = 0,
            start = 0,
            probe = slice() + Math.floor(n * 0.7) * w + n / 2;
        function pause() {
            cancelAnimationFrame(raf);
            raf = 0;
            play.textContent = en ? "Play" : "Lire";
        }
        ctrl.signal.addEventListener("abort", pause);
        function paint(el: HTMLCanvasElement, index: number, mode: string) {
            const ctx = el.getContext("2d");
            if (!ctx || !result) return;
            const { frames, active, peak } = result,
                f = frames[index];
            const value = (i: number) =>
                mode === "speed"
                    ? Math.hypot(f.u[i], f.v[i], f.z[i])
                    : mode === "z"
                      ? f.z[i]
                      : mode === "v"
                        ? f.v[i]
                        : f.u[i];
            const size = el.width / n,
                H = el.height;
            ctx.fillStyle = "#101e30";
            ctx.fillRect(0, 0, el.width, H);
            for (let y = 1; y <= n; y++)
                for (let x = 1; x <= n; x++) {
                    const i = slice() + y * w + x,
                        X = (x - 1) * size,
                        Y = ((n - y) * H) / n;
                    if (!active[i] || edit[i] === -1) continue;
                    const q = value(i) / peak;
                    ctx.fillStyle =
                        "hsl(" +
                        (210 - 168 * q) +
                        " 76% " +
                        (18 + 47 * Math.abs(q)) +
                        "%)";
                    ctx.fillRect(X, Y, Math.ceil(size), Math.ceil(H / n));
                }
            if (flow) {
                ctx.strokeStyle = "#f1fafae0";
                ctx.lineWidth = 1.6;
                for (let y = 1; y <= n; y += 2)
                    for (let x = 1; x <= n; x += 2) {
                        const i = slice() + y * w + x,
                            X = (x - 0.5) * size,
                            Y = ((n - y + 0.5) * H) / n;
                        if (!active[i]) continue;
                        const mag = Math.hypot(f.u[i], f.v[i], f.z[i]);
                        if (mag < peak * 0.002) continue;
                        const len =
                            size * Math.min(1.65, 3 * Math.sqrt(mag / peak));
                        ctx.save();
                        ctx.translate(X, Y);
                        ctx.rotate(
                            Math.atan2((-f.v[i] * H) / el.width, f.u[i]),
                        );
                        ctx.beginPath();
                        ctx.moveTo(-len / 2, 0);
                        ctx.lineTo(len / 2, 0);
                        ctx.lineTo(len * 0.18, -len * 0.18);
                        ctx.moveTo(len / 2, 0);
                        ctx.lineTo(len * 0.18, len * 0.18);
                        ctx.stroke();
                        ctx.restore();
                    }
            }
            if (el === canvas) {
                const px = ((probe % w) - 0.5) * size,
                    py = ((n - (Math.floor(probe / w) % w) + 0.5) * H) / n;
                ctx.strokeStyle = "white";
                ctx.lineWidth = 3;
                ctx.beginPath();
                ctx.arc(px, py, 7, 0, Math.PI * 2);
                ctx.stroke();
                out.textContent =
                    format((index * plan.duration) / 100) +
                    (flow ? " s · " : " · ") +
                    (depth ? "z " + depth.value + "/" + n + " · " : "") +
                    (active[probe]
                        ? (flow ? "Vx" : "u") +
                          " = " +
                          format(f.u[probe]) +
                          " · " +
                          (flow ? "Vy" : "v") +
                          " = " +
                          format(f.v[probe]) +
                          (depth ? " · Vz = " + format(f.z[probe]) : "")
                        : en
                          ? "Wall"
                          : "Paroi") +
                    (flow
                        ? " · max |∇·V| = " + format(result.residual) + " s⁻¹"
                        : "");
            }
        }
        const mechanism = box.querySelector<HTMLElement>("[data-mechanism]")!;
        const observation =
            box.querySelector<HTMLElement>("[data-observation]")!;
        const chart = box.querySelector<HTMLCanvasElement>(
            "canvas[data-series]",
        )!;
        function plot() {
            const ctx = chart.getContext("2d");
            if (!ctx || !result) return;
            chart.hidden = false;
            const cells = result.active.reduce((s, v) => s + v, 0);
            const points = result.frames.map(({ u, v, z }) => {
                let a = 0,
                    b = 0;
                for (let i = 0; i < u.length; i++) {
                    if (flow) {
                        const speed = Math.hypot(u[i], v[i], z[i]);
                        a += speed;
                        b = Math.max(b, speed);
                    } else {
                        a += u[i];
                        b += v[i];
                    }
                }
                return [a / cells, flow ? b : b / cells];
            });
            const [a, b] = points[points.length - 1].map(format);
            if (flow) {
                const reynolds = format(Math.abs(result.e) / result.d);
                mechanism.textContent = en
                    ? `For the 1 m cavity, the Reynolds number based on the lid speed is ${reynolds}. Compare two runs at the same time. Change only the viscosity and observe how far the lid motion reaches into the fluid. Arrows show the in-plane components.`
                    : `À l’échelle de la cavité de 1 m, le nombre de Reynolds vaut ${reynolds}. On le calcule en multipliant la vitesse du couvercle par la longueur de la cavité, puis en divisant par la viscosité cinématique. Pour isoler le rôle de la viscosité, gardez la même vitesse et comparez deux essais au même instant. Jusqu’où le mouvement du couvercle se transmet-il dans le fluide ? Les flèches montrent la composante du mouvement dans le plan de coupe.`;
                const lid = format(result.e),
                    nu = format(result.d);
                observation.textContent = en
                    ? `This example uses a lid velocity of ${lid} m/s and a kinematic viscosity of ${nu} m²/s. Published cases may use different settings. At the end, mean speed is ${a} m/s and the fastest cell reaches ${b} m/s. Divergence measures the numerical volume imbalance, not the accuracy of the entire flow.`
                    : `Ici, le couvercle se déplace à ${lid} m/s et la viscosité cinématique vaut ${nu} m²/s. Ces réglages peuvent différer de ceux des études citées. À la fin, la vitesse moyenne atteint ${a} m/s, contre ${b} m/s dans la cellule la plus rapide. La divergence mesure le défaut local de conservation du volume. Même faible, elle ne garantit pas la précision du tourbillon.`;
            } else {
                const start = result.frames[0],
                    mid = result.mid;
                const [du, dv] = result.rates.map(format);
                mechanism.textContent = en
                    ? `Initially, near the centre, U is ${format(start.u[mid])} and V is ${format(start.v[mid])}. Reaction alone gives rates of ${du} and ${dv} respectively. Diffusion exchanges material between adjacent cells, so the complete evolution can differ.`
                    : `Au départ, dans la cellule active la plus proche du centre, U vaut ${format(start.u[mid])} et V vaut ${format(start.v[mid])}. En appliquant uniquement les termes de réaction, on obtient des variations instantanées de ${du} pour U et de ${dv} pour V par unité de temps. Un signe négatif indique une diminution locale. La diffusion s’ajoute à cette réaction en redistribuant chaque champ entre cellules voisines. Pour distinguer ces effets, suivez le centre puis un point en périphérie.`;
                const spread = (v: Float64Array) => {
                    const values = v.filter((_, i) => !!result!.active[i]);
                    return format(Math.max(...values) - Math.min(...values));
                };
                const last = result.frames[result.frames.length - 1];
                observation.textContent = en
                    ? `Mean U changes from ${format(points[0][0])} to ${a}, and mean V from ${format(points[0][1])} to ${b}. Compare the maps too. The final spatial ranges (maximum minus minimum) are ${spread(last.u)} for U and ${spread(last.v)} for V. Nearly zero ranges indicate uniform fields.`
                    : `En moyenne, U passe de ${format(points[0][0])} à ${a} et V de ${format(points[0][1])} à ${b}. Deux cartes très différentes peuvent avoir la même moyenne. Pour repérer les contrastes, comparez le maximum au minimum sur la carte finale. Leur écart vaut ${spread(last.u)} pour U et ${spread(last.v)} pour V. Un écart proche de zéro indique un champ presque uniforme.`;
            }
            const max = Math.max(1e-10, ...points.flat()),
                min = Math.min(0, ...points.flat());
            ctx.clearRect(0, 0, 720, 215);
            ctx.font = "20px system-ui";
            ctx.fillStyle = "#e0e8fa";
            ctx.fillText(format(max), 12, 57);
            ctx.fillText(format(min), 12, 172);
            ctx.fillText("0 s", 105, 201);
            ctx.fillText(format(plan.duration) + (flow ? " s" : ""), 630, 201);
            ctx.strokeStyle = "#53708a";
            ctx.strokeRect(110, 45, 576, 124);
            for (let j = 0; j < 2; j++) {
                ctx.fillStyle = ctx.strokeStyle = j ? "#ffbb6c" : "#46e5c4";
                ctx.fillText(
                    (flow
                        ? j
                            ? "Max"
                            : en
                              ? "Mean"
                              : "Moyenne"
                        : j
                          ? "V"
                          : "U") +
                        " · " +
                        format(points[100][j]),
                    110 + 300 * j,
                    28,
                );
                ctx.lineWidth = 3;
                ctx.beginPath();
                points.forEach((v, i) =>
                    ctx.lineTo(
                        110 + 5.76 * i,
                        45 + (124 * (max - v[j])) / (max - min),
                    ),
                );
                ctx.stroke();
            }
        }
        const cube = box.querySelector<HTMLCanvasElement>("[data-cube]");
        const angle = query("angle");
        function draw() {
            paint(canvas, seek.valueAsNumber, view.value);
            if (!cube || !result) return;
            const ctx = cube.getContext("2d");
            if (!ctx) return;
            cube.hidden = false;
            const r = (angle.valueAsNumber * Math.PI) / 180,
                cos = Math.cos(r),
                sin = Math.sin(r);
            const project = (
                x: number,
                y: number,
                z: number,
            ): [number, number] => [
                310 + 21 * (x * cos - z * sin),
                235 - 19 * y + 9 * (x * sin + z * cos),
            ];
            ctx.fillStyle = "#101e30";
            ctx.fillRect(0, 0, 620, 470);
            for (const z of [
                -6,
                6,
                ((depth.valueAsNumber - 0.5) * 12) / n - 6,
            ]) {
                ctx.strokeStyle = Math.abs(z) === 6 ? "#69859b" : "#36c4ff";
                ctx.beginPath();
                ctx.moveTo(...project(-6, -6, z));
                ctx.lineTo(...project(6, -6, z));
                ctx.lineTo(...project(6, 6, z));
                ctx.lineTo(...project(-6, 6, z));
                ctx.closePath();
                ctx.stroke();
            }
            for (const x of [-6, 6])
                for (const y of [-6, 6]) {
                    ctx.strokeStyle = "#69859b";
                    ctx.beginPath();
                    ctx.moveTo(...project(x, y, -6));
                    ctx.lineTo(...project(x, y, 6));
                    ctx.stroke();
                }
            const frame = result.frames[seek.valueAsNumber];
            const columns = [];
            for (let z = 1; z <= n; z++)
                for (let x = 1; x <= n; x++)
                    columns.push({ x, z, d: x * sin + z * cos });
            for (const { x, z } of columns.sort((a, b) => a.d - b.d))
                for (let y = 1; y <= n; y++) {
                    const i = (z * w + y) * w + x,
                        solid = !result.active[i];
                    const speed =
                        Math.hypot(frame.u[i], frame.v[i], frame.z[i]) /
                        result.peak;
                    const [px, py] = project(
                        ((x - 0.5) * 12) / n - 6,
                        ((y - 0.5) * 12) / n - 6,
                        ((z - 0.5) * 12) / n - 6,
                    );
                    ctx.fillStyle = solid
                        ? "#ff9441"
                        : "rgba(102,238,244," +
                          (0.055 + 0.94 * Math.sqrt(speed)) +
                          ")";
                    ctx.beginPath();
                    ctx.arc(
                        px,
                        py,
                        ((solid ? 9 : 1.6 + 5 * speed) * 12) / n,
                        0,
                        2 * Math.PI,
                    );
                    ctx.fill();
                }
        }
        angle?.addEventListener("input", draw, opt);
        let worker: Worker | undefined;
        let cached: ReturnType<typeof solve> | undefined;
        let workerUrl: string | undefined;
        function stopWorker() {
            worker?.terminate();
            worker = undefined;
            if (workerUrl) URL.revokeObjectURL(workerUrl);
            workerUrl = undefined;
        }
        ctrl.signal.addEventListener("abort", stopWorker);
        function refresh() {
            pause();
            stopWorker();
            const params = inputs.map((i) => {
                i.parentElement!.querySelector("span")!.textContent = format(
                    i.valueAsNumber,
                );
                return i.valueAsNumber;
            });
            const defaults =
                inputs.every(
                    (i) => i.valueAsNumber === Number(i.defaultValue),
                ) && !edit.some(Boolean);
            if (defaults && cached) {
                display(cached);
                return;
            }
            const sync = () => {
                try {
                    display(solve(plan, params, edit));
                } catch {
                    display(undefined);
                }
            };
            if (
                typeof Worker === "undefined" ||
                (!plan.volume && plan.duration <= 30)
            ) {
                sync();
                return;
            }
            // Only ship the trusted solver code. Expressions stay data, including
            // when the article is reopened from a standalone HTML file.
            const source =
                "self.onmessage=({data})=>{try{self.postMessage((" +
                solve.toString() +
                ")(...data))}catch{self.postMessage(null)}}";
            try {
                workerUrl = URL.createObjectURL(
                    new Blob([source], { type: "text/javascript" }),
                );
                const task = new Worker(workerUrl);
                worker = task;
                result = undefined;
                out.textContent = en ? "Computing…" : "Calcul en cours…";
                play.disabled = seek.disabled = true;
                chart.hidden = true;
                mechanism.textContent = observation.textContent = "";
                task.onmessage = (event) => {
                    if (worker !== task || ctrl.signal.aborted) return;
                    stopWorker();
                    if (defaults && event.data) cached = event.data;
                    display(event.data);
                };
                task.onerror = () => {
                    if (worker === task && !ctrl.signal.aborted) {
                        stopWorker();
                        sync();
                    }
                };
                task.postMessage([plan, params, edit]);
            } catch {
                stopWorker();
                sync();
            }
        }
        function display(value: ReturnType<typeof solve> | undefined) {
            result = value;
            if (result) {
                canvas.hidden = false;
                plot();
                play.disabled = seek.disabled = false;
                draw();
                root.querySelectorAll<HTMLCanvasElement>(
                    "canvas[data-field-frame]",
                ).forEach((el) => {
                    el.hidden = false;
                    paint(
                        el,
                        Number(el.dataset.fieldFrame),
                        flow ? "speed" : el.dataset.layer || "u",
                    );
                });
            } else {
                result = undefined;
                if (cube) cube.hidden = true;
                chart.hidden = true;
                mechanism.textContent = "";
                observation.textContent = "";
                play.disabled = seek.disabled = true;
                root.querySelectorAll<HTMLCanvasElement>(
                    "canvas[data-field-frame]",
                ).forEach((el) => (el.hidden = true));
                const ctx = canvas.getContext("2d");
                ctx?.clearRect(0, 0, 640, 640);
                out.textContent = en
                    ? "Unstable or invalid calculation. Reset or adjust the parameters."
                    : "Calcul incompatible ou instable. Modifiez le domaine, ajustez les paramètres ou réinitialisez.";
            }
        }
        function tick(now: number) {
            seek.value = String(Math.min(100, Math.floor((now - start) / 50)));
            draw();
            if (seek.valueAsNumber >= 100) pause();
            else raf = requestAnimationFrame(tick);
        }
        play.addEventListener(
            "click",
            () => {
                if (raf) return pause();
                if (seek.valueAsNumber === 100) seek.value = "0";
                start = performance.now() - 50 * seek.valueAsNumber;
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
        depth?.addEventListener(
            "input",
            () => {
                probe = (probe % (w * w)) + slice();
                draw();
            },
            opt,
        );
        view.addEventListener("change", draw, opt);
        for (const i of inputs) i.addEventListener("change", refresh, opt);
        function pointer(e: PointerEvent) {
            const r = canvas.getBoundingClientRect();
            const cell = (x: number) =>
                Math.max(1, Math.min(n, Math.floor(n * x) + 1));
            const x = cell((e.clientX - r.left) / r.width),
                y = cell(1 - (e.clientY - r.top) / r.height);
            probe = slice() + y * w + x;
            if (tool.value === "probe") draw();
            else {
                edit[probe] = tool.value === "solid" ? -1 : 1;
                const ctx = canvas.getContext("2d")!;
                ctx.fillStyle = edit[probe] < 0 ? "#101e30" : "#85f6eb";
                ctx.fillRect(
                    ((x - 1) * 640) / n,
                    ((n - y) * 640) / n,
                    640 / n,
                    640 / n,
                );
            }
        }
        canvas.addEventListener(
            "pointerdown",
            (e) => {
                pause();
                canvas.setPointerCapture(e.pointerId);
                pointer(e);
            },
            opt,
        );
        canvas.addEventListener(
            "pointermove",
            (e) => {
                if (canvas.hasPointerCapture(e.pointerId)) pointer(e);
            },
            opt,
        );
        canvas.addEventListener(
            "lostpointercapture",
            () => {
                if (tool.value !== "probe") refresh();
            },
            opt,
        );
        query("reset").addEventListener(
            "click",
            () => {
                for (const i of inputs) i.value = i.defaultValue;
                if (angle) angle.value = "32";
                if (depth) depth.value = String(n / 2);
                edit.fill(0);
                tool.value = "probe";
                view.value = flow ? "speed" : "u";
                probe = slice() + Math.floor(n * 0.7) * w + n / 2;
                seek.value = "50";
                refresh();
            },
            opt,
        );
        refresh();
    });
    return () => ctrl.abort();
}
