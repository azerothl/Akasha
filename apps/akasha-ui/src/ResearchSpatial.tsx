import type { Motion } from "./ResearchMotion";
import { compileFormula } from "./ResearchSimulation";

export type Spatial = Pick<
    Motion,
    "title" | "duration" | "inputs" | "limits" | "url" | "evidence"
> &
    (
        | { mode: "space"; horizontal: string; vertical: string; depth: string }
        | {
              mode: "wave" | "diffusion";
              profile: string;
              coefficient: string;
              unit: string;
          }
    );
type Plan = {
    mode: Spatial["mode"];
    duration: number;
    programs: string[][];
    coefficient: number;
    unit: string;
};

export function spatialPlan(m: Spatial): Plan | undefined {
    if (
        !["space", "wave", "diffusion"].includes(m.mode) ||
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
    const reserved = [
        "sin",
        "cos",
        "exp",
        "sqrt",
        "pi",
        ...(m.mode === "space" ? ["t"] : ["x", "y"]),
    ];
    if (
        new Set(names).size !== names.length ||
        names.some(
            (n) =>
                typeof n !== "string" ||
                !/^\p{L}[\p{L}0-9_]{0,30}$/u.test(n) ||
                reserved.includes(n) || /^(pi|π)$/i.test(n),
        )
    )
        return;
    const programs: string[][] = [];
    const coefficient = m.mode === "space" ? -1 : names.indexOf(m.coefficient);
    if (
        m.mode !== "space" &&
        (coefficient < 0 || typeof m.unit !== "string" || m.unit.length > 40)
    )
        return;
    for (const raw of m.mode === "space"
        ? [m.horizontal, m.vertical, m.depth]
        : [m.profile]) {
        if (typeof raw !== "string" || raw.length > 140) return;
        const expr = raw.replace(/[\p{L}_][\p{L}_0-9]*/gu, (w) =>
            /^(pi|π)$/i.test(w) ? "pi" : reserved.includes(w) ? w : ("abcde"[names.indexOf(w)] ?? "?"),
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
    const n = 32,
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
    return { frames, n, scale };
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
                {m.mode === "space" ? "3D · x, y, z" : "3D · EDP · 33 × 33"}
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
            {m.mode !== "space" && (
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
                                {"xyz"[i]}(t) = {s}
                            </div>
                        ))
                    ) : (
                        <>
                            u(x,y,0) = {m.profile}
                            <br />
                            {m.mode === "wave"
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
            const { n, scale, frames } = sol;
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
                const pos = (q: Float64Array) =>
                    project(q[0] / scale, q[1] / scale, q[2] / scale);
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
            } catch {
                sol = undefined;
                canvas.hidden = true;
                play.disabled = seek.disabled = true;
                out.textContent = en
                    ? "Invalid field or excessive computational cost."
                    : "Profil incompatible ou coût de calcul excessif. Vérifiez les bords et les paramètres.";
            }
        }
        function tick(now: number) {
            seek.value = String(
                Math.min(
                    plan.duration,
                    seek.valueAsNumber +
                        ((now - last) * Number(speed.value)) / 1000,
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
        range("reset").addEventListener(
            "click",
            () => {
                for (const i of [...inputs, seek, spin, tilt])
                    i.value = i.defaultValue;
                speed.value = "1";
                update();
            },
            opt,
        );
        update();
    });
    return () => ctrl.abort();
}
