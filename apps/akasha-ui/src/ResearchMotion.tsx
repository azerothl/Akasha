import { FieldLab, prepareFields } from "./ResearchFields";
import { SpatialFigure, type Spatial } from "./ResearchSpatial";
import type { ResearchReportMeta } from "./researchReportExport";
import { compileFormula, type Simulation } from "./ResearchSimulation";

export type Motion = Pick<
    Simulation,
    "title" | "limits" | "evidence" | "url"
> & {
    inputs: (Simulation["inputs"][number] & { symbol?: string })[];
    mode: "field" | "path" | "force";
    initial: string[];
    horizontal: string;
    vertical: string;
    duration: number;
    extent: number;
};
type System = {
    mode: Motion["mode"];
    programs: string[][];
    duration: number;
    extent: number;
};

export function motionSystem(m: Motion): System | undefined {
    if (
        !m ||
        !["field", "path", "force"].includes(m.mode) ||
        !Array.isArray(m.inputs) ||
        !m.inputs.length ||
        m.inputs.length > 5 ||
        !Number.isFinite(m.duration) ||
        m.duration < 1 ||
        m.duration > 30 ||
        ![m.title, m.evidence, m.limits, m.url].every(
            (v) => typeof v === "string" && v.trim() && v.length <= 2000,
        ) ||
        !/^https?:\/\//i.test(m.url) ||
        !m.inputs.every(
            (c) =>
                c &&
                typeof c.label === "string" &&
                typeof c.unit === "string" &&
                [c.min, c.max, c.value].every(
                    (v) => Number.isFinite(v) && Math.abs(v) <= 1e7,
                ) &&
                c.min < c.max &&
                c.min <= c.value &&
                c.value <= c.max,
        )
    )
        return;
    if (
        m.mode === "field" &&
        (!Number.isFinite(m.extent) || m.extent <= 0 || m.extent > 1e6)
    )
        return;
    if (
        m.mode === "force" &&
        (!Array.isArray(m.initial) || m.initial.length !== 4)
    )
        return;
    const symbols = m.inputs.map((c, i) => c.symbol ?? "abcde"[i]);
    const reserved =
        m.mode === "force" ? "txyuv" : m.mode === "field" ? "ts" : "t";
    if (
        new Set(symbols).size !== symbols.length ||
        symbols.some(
            (name) =>
                typeof name !== "string" ||
                !/^\p{L}[\p{L}_0-9]{0,40}$/u.test(name) ||
                ["pi", "sqrt", "sin", "cos", "exp", ...reserved].includes(name),
        )
    )
        return;
    const aliases = m.inputs.map((c) => c.label.trim().replace(/\s+/gu, "_"));
    const programs: string[][] = [];
    for (const raw of [
        m.horizontal,
        m.vertical,
        ...(m.mode === "force" ? m.initial : []),
    ]) {
        if (typeof raw !== "string" || raw.length > 140) return;
        // Handle a complete structured reference only, never generic property access.
        const ref = raw.match(/^\{?inputs\[([0-4])\]\.value\}?$/);
        const value = ref ? symbols[Number(ref[1])] : raw;
        if (!value) return;
        const expression = value.replace(/[\p{L}_][\p{L}_0-9]*/gu, (word) => {
            if (["pi", "sqrt", "sin", "cos", "exp", ...reserved].includes(word))
                return word;
            let idx = symbols.indexOf(word);
            if (idx < 0 && aliases.indexOf(word) === aliases.lastIndexOf(word))
                idx = aliases.indexOf(word);
            return idx < 0 ? "?" : "abcde"[idx];
        });
        const code = compileFormula(
            expression,
            m.inputs.length,
            programs.length < 2 ? m.mode : "initial",
        );
        if (!code) return;
        programs.push(code);
    }
    const used = programs.flat();
    if (!m.inputs.every((_, i) => used.includes("abcde"[i]))) return;
    if (m.mode !== "force" && !used.includes("t")) return;
    if (
        m.mode === "field" &&
        (programs[0].join("") !== "s" || !programs[1].includes("s"))
    )
        return;
    return {
        programs,
        mode: m.mode,
        duration: m.duration,
        extent: m.mode === "field" ? m.extent : 1,
    };
}

function isSpatial(m: Motion | Spatial): m is Spatial {
    return (
        m.mode === "transport" ||
        m.mode === "propagation" ||
        m.mode === "space" ||
        m.mode === "diffusion" ||
        m.mode === "wave"
    );
}

export function MotionFigure({
    meta,
    en,
}: {
    meta: ResearchReportMeta;
    en: boolean;
}) {
    const m = meta.motion!;
    if (m.mode === "flow" || m.mode === "coupled")
        return meta.sources.some((s) => s.url === m.url) ? (
            <FieldLab model={prepareFields(m, meta.user_question)} en={en} />
        ) : null;
    if (isSpatial(m))
        return meta.sources.some((s) => s.url === m.url) ? (
            <SpatialFigure m={m} en={en} />
        ) : null;
    const system = motionSystem(m);
    if (!system || !meta.sources.some((s) => s.url === m.url))
        return (
            <p>
                {en
                    ? "Motion model unavailable."
                    : "Animation indisponible. Les équations proposées n’ont pas passé les contrôles."}
            </p>
        );
    const force = m.mode === "force",
        field = m.mode === "field";
    const dossier = meta.dossier;
    // Some sources expose both the rendered equation and its accessible copy.
    const half = m.evidence.slice(0, m.evidence.length / 2);
    const excerpt = half + half === m.evidence ? half : m.evidence;
    const context = dossier?.facts.find(
        (fact) =>
            dossier.sources[fact.source]?.url === m.url &&
            fact.excerpt.length >= 120 &&
            !fact.excerpt.includes(excerpt) &&
            !m.evidence.includes(fact.excerpt),
    );
    return (
        <section
            className="rr-lab rr-motion"
            lang={en ? "en" : "fr"}
            data-system={JSON.stringify(system)}
        >
            <small>
                {en ? "Interactive physics" : "Physique interactive"} ·{" "}
                {force
                    ? "Runge–Kutta 4"
                    : field
                      ? en
                          ? "Spatial profile"
                          : "Profil spatial"
                      : en
                        ? "Trajectory"
                        : "Trajectoire"}
            </small>
            <h3>{m.title}</h3>
            <svg role="img" aria-label={m.title} viewBox="0 0 540 310">
                <g stroke="#35516a" strokeWidth="1">
                    {[0, 1, 2, 3, 4, 5, 6, 7, 8].map((i) => (
                        <path key={i} d={`M${30 + i * 60} 20V236`} />
                    ))}
                    {[0, 1, 2, 3, 4].map((i) => (
                        <path key={i} d={`M30 ${20 + i * 54}H510`} />
                    ))}
                </g>
                <path data-axis="" stroke="#7b97ab" fill="none" />
                <path
                    data-trail=""
                    stroke="#7097af"
                    strokeDasharray="4 5"
                    fill="none"
                />
                <path
                    data-line=""
                    stroke="#5fe4c3"
                    strokeWidth="3"
                    fill="none"
                />
                <path
                    data-vector=""
                    stroke="#ffb258"
                    fill="none"
                    strokeWidth="2"
                />
                <circle r="12" fill="#ffb258" opacity=".22" />
                <circle r="6" stroke="#fff" fill="#ffac46" />
                <g fill="#e1eff9" fontSize="13">
                    <text x="30" y="253" />
                    <text x="510" y="253" textAnchor="end" />
                    <text x="30" y="15" />
                </g>
                <path
                    data-time=""
                    stroke="#87cafa"
                    fill="none"
                    strokeWidth="1.7"
                />
                <path data-cursor="" stroke="#ffb258" strokeWidth="2" />
            </svg>
            <div className="rr-transport">
                <button type="button" data-play="">
                    {en ? "Play" : "Lire"}
                </button>
                <button type="button" data-reset="">
                    {en ? "Reset" : "Réinitialiser"}
                </button>
                <select
                    aria-label={en ? "Speed" : "Vitesse de lecture"}
                    defaultValue="1"
                >
                    {[0.25, 0.5, 1, 2].map((n) => (
                        <option key={n} value={n}>
                            × {n}
                        </option>
                    ))}
                </select>
                <span data-clock="" />
            </div>
            <input
                data-seek=""
                type="range"
                min="0"
                max={system.duration}
                defaultValue="0"
                step="any"
                aria-label={en ? "Time" : "Temps"}
            />
            <output />
            <small data-caption="" />
            {m.inputs.map((c, i) => (
                <div key={i} className="rr-knob">
                    <label>
                        {c.symbol ?? "abcde"[i]} · {c.label.replace(/_/g, " ")}
                        <span>
                            <input
                                aria-label={c.label.replace(/_/g, " ")}
                                type="number"
                                step="any"
                                required
                                defaultValue={c.value}
                                min={c.min}
                                max={c.max}
                            />{" "}
                            {c.unit}
                        </span>
                    </label>
                    <input
                        type="range"
                        step="any"
                        aria-label={c.label + " " + c.unit}
                        min={c.min}
                        max={c.max}
                        defaultValue={c.value}
                    />
                </div>
            ))}
            <p>{m.limits}</p>
            <details>
                <summary>
                    {en
                        ? "Equations and evidence"
                        : "Équations et extrait source"}
                </summary>
                <p>
                    <code>
                        {force ? "x″" : field ? "x" : "x(t)"} = {m.horizontal}
                    </code>
                    <br />
                    <code>
                        {force ? "y″" : field ? "y(s,t)" : "y(t)"} ={" "}
                        {m.vertical}
                    </code>
                </p>
                {force && (
                    <p>
                        <code>(x₀, y₀, u₀, v₀) = ({m.initial.join(", ")})</code>
                        <br />u = dx/dt · v = dy/dt
                    </p>
                )}
                <p>
                    {en
                        ? "Model-generated equations with illustrative parameters. Time in seconds and positions in metres. The source may only describe the phenomenon."
                        : "Équations proposées par le modèle avec des paramètres d’exemple. Temps en secondes, positions en mètres. La source peut décrire uniquement le phénomène."}
                </p>
                {context && <blockquote>{context.excerpt}</blockquote>}
                <blockquote>{excerpt}</blockquote>
                <a href={m.url} target="_blank" rel="noreferrer">
                    Source ↗
                </a>
            </details>
        </section>
    );
}

// These two functions are also embedded in the offline HTML. No generated code is run.
export function solveMotion(system: System, params: number[]) {
    const { programs, mode, duration, extent } = system;
    const env: Record<string, number> = { pi: Math.PI, t: 0, s: 0 };
    params.forEach((v, i) => (env["abcde"[i]] = v));
    function calc(k: number) {
        const stack: number[] = [];
        for (const word of programs[k]) {
            if (word in env) stack.push(env[word]);
            else if (word === "neg") stack.push(-stack.pop()!);
            else if (
                word === "sin" ||
                word === "cos" ||
                word === "exp" ||
                word === "sqrt"
            )
                stack.push(Math[word](stack.pop()!));
            else if (word.length === 1 && "+-*/^".includes(word)) {
                const b = stack.pop()!,
                    a = stack.pop()!;
                stack.push(
                    word === "+"
                        ? a + b
                        : word === "-"
                          ? a - b
                          : word === "*"
                            ? a * b
                            : word === "/"
                              ? a / b
                              : Math.pow(a, b),
                );
            } else stack.push(Number(word));
            if (!Number.isFinite(stack[stack.length - 1])) throw Error();
        }
        return stack[0];
    }
    function rhs(q: number[], t: number) {
        [env.x, env.y, env.u, env.v] = q;
        env.t = t;
        return [q[2], q[3], calc(0), calc(1)];
    }
    function step(q: number[], t: number, h: number) {
        const shift = (v: number[], dt: number) =>
            q.map((n, j) => n + v[j] * dt);
        const a = rhs(q, t),
            b = rhs(shift(a, h / 2), t + h / 2),
            c = rhs(shift(b, h / 2), t + h / 2),
            d = rhs(shift(c, h), t + h);
        return q.map(
            (n, j) => n + (h * (a[j] + 2 * b[j] + 2 * c[j] + d[j])) / 6,
        );
    }
    const field = mode === "field";
    function point(t: number, s = 0) {
        env.t = t;
        env.s = s;
        return [calc(0), calc(1)];
    }
    const count = Math.max(600, Math.ceil(duration * 120));
    const h = duration / count;
    const path: number[][] = [];
    let q =
        mode === "force" ? [calc(2), calc(3), calc(4), calc(5)] : [0, 0, 0, 0];
    for (let i = 0; i <= count; i++) {
        const t = h * i;
        if (mode !== "force") {
            path.push(point(t, extent * 0.5));
            continue;
        }
        path.push(q.slice(0, 2));
        if (i === count) break;
        const coarse = step(q, t, h);
        q = step(step(q, t, h / 2), t + h / 2, h / 2);
        if (
            q.some((v, j) => Math.abs(v - coarse[j]) > 1e-5 * (1 + Math.abs(v)))
        )
            throw Error();
        if (q.some((n) => !Number.isFinite(n) || Math.abs(n) > 1e10))
            throw Error();
    }
    const profile = (time: number) =>
        Array.from({ length: 201 }, (_, i) => point(time, (extent * i) / 200));
    let x0 = 0,
        x1 = 0,
        y0 = 0,
        y1 = 0;
    function bounds([x, y]: number[]) {
        if (
            !Number.isFinite(x + y) ||
            Math.max(Math.abs(x), Math.abs(y)) > 1e10
        )
            throw Error();
        x0 = Math.min(x0, x);
        x1 = Math.max(x1, x);
        y0 = Math.min(y0, y);
        y1 = Math.max(y1, y);
    }
    path.forEach(bounds);
    if (field)
        for (let i = 0; i <= 20; i++)
            profile((duration * i) / 20).forEach(bounds);
    if (x0 === x1 && y0 === y1) throw Error();
    return { path, profile, x0, x1, y0, y1 };
}
export function activateMotion(root: HTMLElement, solve: typeof solveMotion) {
    const stop = new AbortController(),
        options = { signal: stop.signal };
    root.querySelectorAll<HTMLElement>(".rr-motion").forEach((box) => {
        const system = JSON.parse(box.dataset.system!) as System;
        const en = box.lang === "en",
            field = system.mode === "field";
        const svg = box.querySelector("svg")!,
            out = box.querySelector("output")!;
        const play = box.querySelector<HTMLButtonElement>("[data-play]")!;
        const seek = box.querySelector<HTMLInputElement>("[data-seek]")!;
        const speed = box.querySelector("select")!;
        const numbers = Array.from(
            box.querySelectorAll<HTMLInputElement>(
                ".rr-knob input[type=number]",
            ),
        );
        const sliders = Array.from(
            box.querySelectorAll<HTMLInputElement>(
                ".rr-knob input[type=range]",
            ),
        );
        const fmt = (n: number) =>
            n.toLocaleString(en ? "en-US" : "fr-FR", {
                maximumFractionDigits: 4,
            });
        const set = (name: string, d: string) =>
            svg.querySelector("[data-" + name + "]")!.setAttribute("d", d);
        let time = 0,
            frame = 0,
            last = 0;
        let draw: ((t: number) => void) | undefined;
        function pause() {
            if (frame) cancelAnimationFrame(frame);
            frame = 0;
            play.textContent = en ? "Play" : "Lire";
        }
        function invalid() {
            pause();
            draw = undefined;
            svg.style.display = "none";
            play.disabled = seek.disabled = true;
            out.textContent = en
                ? "Invalid parameters or unstable calculation."
                : "Paramètres hors plage ou calcul instable.";
        }
        function render() {
            if (!draw) return;
            try {
                draw(time);
                seek.value = String(time);
                box.querySelector("[data-clock]")!.textContent =
                    fmt(time) + " s";
            } catch {
                invalid();
            }
        }
        function tick(now: number) {
            time = Math.min(
                system.duration,
                time + Math.min(0.1, (now - last) / 1000) * Number(speed.value),
            );
            last = now;
            render();
            if (!draw || time >= system.duration) pause();
            else frame = requestAnimationFrame(tick);
        }
        function compute() {
            if (numbers.some((el) => !el.validity.valid)) {
                invalid();
                return;
            }
            try {
                const { path, profile, x0, x1, y0, y1 } = solve(
                    system,
                    numbers.map((el) => el.valueAsNumber),
                );
                const dx = x1 - x0,
                    dy = y1 - y0;
                const scale = Math.min(
                    460 / (dx || 1e-12),
                    195 / (dy || 1e-12),
                );
                const sx = field ? 460 / dx : scale,
                    sy = field ? 195 / (dy || 1) : scale;
                const X = (x: number) => 270 + (x - (x0 + x1) / 2) * sx,
                    Y = (y: number) => 128 - (y - (y0 + y1) / 2) * sy;
                const coord = ([x, y]: number[]) =>
                    X(x).toFixed(2) + " " + Y(y).toFixed(2);
                const line = (points: number[][]) =>
                    "M" + points.map(coord).join("L");
                const axis = field || dy > dx ? 1 : 0;
                const values = path.map((p) => p[axis]),
                    min = Math.min(...values),
                    max = Math.max(...values);
                set("axis", "M30 " + Y(0) + "H510 M" + X(0) + " 20V236");
                set("trail", field ? "" : line(path));
                set(
                    "time",
                    values
                        .map(
                            (v, i) =>
                                (i ? "L" : "M") +
                                (30 + (480 * i) / (values.length - 1)).toFixed(
                                    2,
                                ) +
                                " " +
                                (
                                    300 -
                                    (32 * (v - min)) / (max - min || 1)
                                ).toFixed(2),
                        )
                        .join(""),
                );
                const labels = [
                    "x = " + fmt(x0) + " m",
                    fmt(x1) + " m",
                    "y · " + fmt(y0) + " … " + fmt(y1) + " m",
                ];
                svg.querySelectorAll("text").forEach(
                    (el, i) => (el.textContent = labels[i]),
                );
                box.querySelector("[data-caption]")!.textContent =
                    (field
                        ? en
                            ? "Orange marker at the midpoint. Vertical scale adjusted."
                            : "Point orange au milieu du domaine. Échelle verticale adaptée."
                        : en
                          ? "Dashed line: complete trajectory."
                          : "Pointillés : trajectoire complète.") +
                    " " +
                    (en ? "Bottom chart" : "Courbe inférieure") +
                    " · " +
                    (axis ? "y" : "x") +
                    "(t)";
                const trail = field ? [] : path.map(coord);
                draw = (t) => {
                    const f = t / system.duration;
                    const index = Math.min(
                        path.length - 2,
                        Math.floor(f * (path.length - 1)),
                    );
                    const alpha = f * (path.length - 1) - index;
                    const xy = path[index].map(
                        (v, i) => v + (path[index + 1][i] - v) * alpha,
                    );
                    if (field) {
                        const slice = profile(t);
                        if (slice.some((p) => Y(p[1]) < 16 || Y(p[1]) > 240))
                            throw Error();
                        set("line", line(slice));
                    } else
                        set(
                            "line",
                            "M" +
                                trail.slice(0, index + 1).join("L") +
                                "L" +
                                coord(xy),
                        );
                    const [x, y] = xy;
                    set(
                        "vector",
                        field
                            ? "M" + X(x) + " " + Y(0) + "V" + Y(y)
                            : "M" + X(0) + " " + Y(0) + "L" + coord(xy),
                    );
                    svg.querySelectorAll("circle").forEach((c) => {
                        c.setAttribute("cx", String(X(x)));
                        c.setAttribute("cy", String(Y(y)));
                    });
                    set("cursor", "M" + (30 + 480 * f) + " 263v42");
                    out.textContent =
                        "x = " + fmt(x) + " m · y = " + fmt(y) + " m";
                };
                svg.style.display = "";
                play.disabled = seek.disabled = false;
                render();
            } catch {
                invalid();
            }
        }
        play.addEventListener(
            "click",
            () => {
                if (frame) {
                    pause();
                    return;
                }
                if (time >= system.duration) time = 0;
                play.textContent = "Pause";
                last = performance.now();
                frame = requestAnimationFrame(tick);
            },
            options,
        );
        seek.addEventListener(
            "input",
            () => {
                pause();
                time = seek.valueAsNumber;
                render();
            },
            options,
        );
        numbers.forEach((el, i) => {
            el.addEventListener(
                "input",
                () => {
                    if (el.validity.valid) sliders[i].value = el.value;
                    compute();
                },
                options,
            );
            sliders[i].addEventListener(
                "input",
                () => {
                    el.value = sliders[i].value;
                    compute();
                },
                options,
            );
        });
        box.querySelector("[data-reset]")!.addEventListener(
            "click",
            () => {
                pause();
                time = 0;
                speed.value = "1";
                numbers.forEach((el, i) => {
                    el.value = el.defaultValue;
                    sliders[i].value = el.value;
                });
                compute();
            },
            options,
        );
        document.addEventListener(
            "visibilitychange",
            () => {
                if (document.hidden) pause();
            },
            options,
        );
        stop.signal.addEventListener("abort", pause);
        compute();
    });
    return () => stop.abort();
}
