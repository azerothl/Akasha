import type { ResearchReportMeta } from "./researchReportExport";

type Control = {
    label: string;
    unit: string;
    min: number;
    max: number;
    value: number;
};
export type Simulation = {
    title: string;
    inputs: Control[];
    output: string;
    unit: string;
    formula: string;
    limits: string;
    evidence: string;
    url: string;
};

// Parse arithmetic only. Model output never becomes source code, HTML or an SVG path.
export function compileFormula(
    source: string,
    count: number,
    dynamic?:
        | "initial"
        | "path"
        | "field"
        | "force"
        | "surface"
        | "volume"
        | "source",
) {
    if (source.length > 140 || count < 1 || count > 5) return;
    const tokens = source.match(/\d+(?:\.\d+)?|[a-z]+|\S/g) ?? [];
    const program: string[] = [];
    let pos = 0;
    function expr(min: number): boolean {
        const token = tokens[pos++];
        if (!token) return false;
        if (dynamic && ["sin", "cos", "sqrt", "exp"].includes(token)) {
            if (tokens[pos++] !== "(" || !expr(0) || tokens[pos++] !== ")")
                return false;
            program.push(token);
        } else if (
            dynamic &&
            (token === "pi" ||
                (token.length === 1 &&
                    {
                        initial: "",
                        surface: "xy",
                        volume: "xyz",
                        source: "xyzut",
                        path: "t",
                        field: "st",
                        force: "txyuv",
                    }[dynamic].includes(token)))
        )
            program.push(token);
        else if (token === "(") {
            if (!expr(0) || tokens[pos++] !== ")") return false;
        } else if (token === "-") {
            if (!expr(3)) return false;
            program.push("neg");
        } else if (
            (/^[a-e]$/.test(token) && token.charCodeAt(0) - 97 < count) ||
            /^\d+(?:\.\d+)?$/.test(token)
        )
            program.push(token);
        else return false;
        while (pos < tokens.length) {
            const op = tokens[pos];
            const power =
                op === "^"
                    ? 3
                    : op === "*" || op === "/"
                      ? 2
                      : op === "+" || op === "-"
                        ? 1
                        : -1;
            if (power < min) break;
            pos++;
            if (!expr(power + (op === "^" ? 0 : 1))) return false;
            program.push(op);
        }
        return true;
    }
    if (
        !expr(0) ||
        pos !== tokens.length ||
        (!dynamic &&
            ![..."abcde".slice(0, count)].every((t) => program.includes(t)))
    )
        return;
    return program;
}

export function checkedSimulation(value: unknown): Simulation | undefined {
    const s = value as Simulation;
    const clean = (v: unknown, n = 120) =>
        typeof v === "string" && v.length <= n && !/[<>]/.test(v);
    if (
        !s ||
        !Array.isArray(s.inputs) ||
        !clean(s.formula, 140) ||
        !compileFormula(s.formula, s.inputs.length) ||
        ![s.title, s.output, s.limits].every(
            (v) => clean(v, 700) && v.trim(),
        ) ||
        !clean(s.unit, 40) ||
        typeof s.url !== "string" ||
        !/^https?:\/\//i.test(s.url) ||
        typeof s.evidence !== "string" ||
        !s.evidence.trim()
    )
        return;
    if (
        !s.inputs.every(
            (c) =>
                c &&
                clean(c.label) &&
                c.label.trim() &&
                clean(c.unit, 40) &&
                [c.min, c.max, c.value].every(
                    (n) => Number.isFinite(n) && Math.abs(n) <= 1e12,
                ) &&
                c.min < c.value &&
                c.value < c.max,
        )
    )
        return;
    const unit = (name: string) =>
        name
            .replace(/\^2(?!\d)/g, "²")
            .replace(/\^3(?!\d)/g, "³")
            .replace(/^[-—]$/, "");
    return {
        ...s,
        unit: unit(s.unit),
        inputs: s.inputs.map((c) => ({ ...c, unit: unit(c.unit) })),
    };
}

export type Scenario = {
    condition: string;
    outcome: string;
    url: string;
    evidence: string;
};

function Scenarios({ meta, en }: { meta: ResearchReportMeta; en: boolean }) {
    const cases = meta.scenarios
        ?.filter(
            (c) =>
                c &&
                [c.condition, c.outcome, c.evidence, c.url].every(
                    (v) => typeof v === "string" && v.trim(),
                ) &&
                /^https?:\/\//i.test(c.url) &&
                meta.sources.some((x) => x.url === c.url),
        )
        .slice(0, 4);
    if (!cases || cases.length < 2) return null;
    return (
        <section className="rr-lab rr-whatif">
            <h3>
                {en
                    ? "Compare documented scenarios"
                    : "Comparer les scénarios documentés"}
            </h3>
            <p>
                {en
                    ? "Select conditions to compare their reported outcomes."
                    : "Sélectionnez une ou plusieurs situations pour comparer les effets documentés."}
            </p>
            {cases.map((c, i) => (
                <div key={i}>
                    <label>
                        <input type="checkbox" defaultChecked={i === 0} />{" "}
                        {c.condition}
                    </label>
                    <div>
                        <p>{c.outcome}</p>
                        <details>
                            <summary>
                                {en
                                    ? "Supporting passage"
                                    : "Extrait à l’appui"}
                            </summary>
                            <blockquote>{c.evidence}</blockquote>
                            <a href={c.url} target="_blank" rel="noreferrer">
                                Source ↗
                            </a>
                        </details>
                    </div>
                </div>
            ))}
        </section>
    );
}

export function Experiment({
    meta,
    en,
}: {
    meta?: ResearchReportMeta;
    en: boolean;
}) {
    const s = checkedSimulation(meta?.simulation);
    if (!meta) return null;
    if (!s || !meta.sources.some((x) => x.url === s.url))
        return <Scenarios meta={meta} en={en} />;
    return (
        <section
            className="rr-lab"
            data-program={compileFormula(s.formula, s.inputs.length)!.join(" ")}
            lang={en ? "en" : "fr"}
        >
            <small>
                {en
                    ? "Interactive model · example settings"
                    : "Simulation interactive · paramètres d’exemple"}
            </small>
            <h3>{s.title}</h3>
            <div>
                {s.output} {s.unit && "(" + s.unit + ")"}
            </div>
            <svg role="img" aria-label={s.output} viewBox="0 0 460 218">
                <path
                    stroke="#496680"
                    fill="none"
                    d="M92 20H450M92 97H450M92 174H450M92 20V174"
                />
                <g fill="#e1ebff" fontSize="14">
                    <text x="84" y="25" textAnchor="end" />
                    <text x="84" y="178" textAnchor="end" />
                    <text x="92" y="202" />
                    <text x="450" y="202" textAnchor="end" />
                </g>
                <path
                    data-curve=""
                    stroke="#62e6c6"
                    strokeWidth="3"
                    fill="none"
                />
                <path
                    data-guide=""
                    stroke="#fff"
                    strokeDasharray="4 4"
                    fill="none"
                />
                <circle r="6" fill="#ffc263" stroke="#142c46" />
            </svg>
            <label>
                {en ? "Horizontal axis" : "Axe horizontal"}{" "}
                <select>
                    {s.inputs.map((c, i) => (
                        <option key={i} value={i}>
                            {c.label} {c.unit}
                        </option>
                    ))}
                </select>
            </label>
            <output aria-live="polite" />
            {s.inputs.map((c, i) => (
                <div className="rr-knob" key={i}>
                    <label>
                        {"abcde"[i]} · {c.label}
                        <span>
                            <input
                                type="number"
                                step="any"
                                min={c.min}
                                max={c.max}
                                defaultValue={c.value}
                                required
                                aria-label={
                                    (en ? "Value of " : "Valeur de ") + c.label
                                }
                            />{" "}
                            {c.unit}
                        </span>
                    </label>
                    <input
                        type="range"
                        min={c.min}
                        max={c.max}
                        step="any"
                        defaultValue={c.value}
                        data-unit={c.unit}
                        aria-label={c.label}
                    />
                </div>
            ))}
            <button type="button">{en ? "Reset" : "Réinitialiser"}</button>
            <p>
                {en
                    ? "The chart varies the selected input while holding the others fixed. Slider bounds are illustrative."
                    : "La courbe fait varier la grandeur sélectionnée et garde les autres valeurs fixes. Les plages proposées servent d’exemples."}
            </p>
            <details>
                <summary>
                    {en
                        ? "Equation and evidence"
                        : "Équation et extrait source"}
                </summary>
                <p>
                    {s.output} = <code>{s.formula}</code>
                </p>
                <ul>
                    {s.inputs.map((c, i) => (
                        <li key={i}>
                            {"abcde"[i]} · {c.label} ·{" "}
                            {c.min.toLocaleString(en ? "en-US" : "fr-FR", {
                                maximumSignificantDigits: 10,
                            })}{" "}
                            –{" "}
                            {c.max.toLocaleString(en ? "en-US" : "fr-FR", {
                                maximumSignificantDigits: 10,
                            })}{" "}
                            {c.unit}
                        </li>
                    ))}
                </ul>
                <blockquote>{s.evidence}</blockquote>
                <a href={s.url} target="_blank" rel="noreferrer">
                    {en ? "Open source" : "Consulter la source"} ↗
                </a>
            </details>
        </section>
    );
}

// Self-contained for the standalone HTML reader.
export function activateExperiments(root: HTMLElement) {
    const stop = new AbortController();
    root.querySelectorAll<HTMLElement>(".rr-lab[data-program]").forEach(
        (box) => {
            const program = box.dataset.program!.split(" ");
            const inputs = Array.from(
                box.querySelectorAll<HTMLInputElement>("input[type=range]"),
            );
            const numbers = Array.from(
                box.querySelectorAll<HTMLInputElement>("input[type=number]"),
            );
            const axis = box.querySelector("select")!;
            const out = box.querySelector("output")!;
            const en = box.lang === "en";
            function format(x: number) {
                return x.toLocaleString(en ? "en-US" : "fr-FR", {
                    maximumSignificantDigits: 5,
                    notation:
                        Math.abs(x) >= 1e5 ||
                        (Math.abs(x) > 0 && Math.abs(x) < 0.001)
                            ? "scientific"
                            : "standard",
                });
            }
            function calculate(values: number[]) {
                const stack: number[] = [];
                for (const t of program) {
                    if (/^[a-e]$/.test(t))
                        stack.push(values[t.charCodeAt(0) - 97]);
                    else if (t === "neg") stack.push(-stack.pop()!);
                    else if (t.length === 1 && "+-*/^".includes(t)) {
                        const r = stack.pop()!,
                            l = stack.pop()!;
                        const n =
                            t === "+"
                                ? l + r
                                : t === "-"
                                  ? l - r
                                  : t === "*"
                                    ? l * r
                                    : t === "/"
                                      ? l / r
                                      : Math.pow(l, r);
                        if (!Number.isFinite(n) || Math.abs(n) > 1e100)
                            return NaN;
                        stack.push(n);
                    } else stack.push(Number(t));
                }
                return stack[0];
            }
            function draw(event?: Event) {
                const edited = numbers.findIndex((el) => el === event?.target);
                const svg = box.querySelector("svg")!;
                if (edited !== -1) {
                    const field = numbers[edited];
                    if (!field.validity.valid) {
                        svg.style.display = "none";
                        out.textContent =
                            (en ? "Allowed range" : "Plage autorisée") +
                            " · " +
                            field.min +
                            " – " +
                            field.max;
                        return;
                    }
                    inputs[edited].value = field.value;
                }
                inputs.forEach((el, i) => {
                    if (i !== edited) numbers[i].value = el.value;
                });
                const values = inputs.map((el) => {
                    const n = el.valueAsNumber,
                        label = format(n) + " " + el.dataset.unit;
                    el.setAttribute("aria-valuetext", label);

                    return n;
                });
                const index = axis.selectedIndex,
                    low = Number(inputs[index].min),
                    high = Number(inputs[index].max);
                const result = calculate(values);
                const samples = Array.from({ length: 181 }, (_, i) => {
                    const copy = values.slice();
                    copy[index] = low + ((high - low) * i) / 180;
                    return calculate(copy);
                });

                if (
                    !Number.isFinite(result) ||
                    samples.some((n) => !Number.isFinite(n))
                ) {
                    svg.style.display = "none";
                    out.textContent = en
                        ? "Undefined over this range"
                        : "Calcul indéfini sur cette plage";
                    return;
                }
                svg.style.display = "";
                const min = Math.min(...samples, result),
                    max = Math.max(...samples, result);
                const y = (n: number) =>
                    max === min ? 97 : 174 - 154 * ((n - min) / (max - min));
                const point = 92 + (358 * (values[index] - low)) / (high - low);
                const level = y(result);
                svg.querySelectorAll("text").forEach(
                    (el, i) =>
                        (el.textContent = format([max, min, low, high][i])),
                );
                svg.querySelector("[data-curve]")!.setAttribute(
                    "d",
                    samples
                        .map(
                            (v, i) =>
                                (i ? "L" : "M") +
                                (92 + (358 * i) / 180).toFixed(2) +
                                " " +
                                y(v).toFixed(2),
                        )
                        .join(""),
                );
                svg.querySelector("[data-guide]")!.setAttribute(
                    "d",
                    "M92 " + level + "H" + point + "V174",
                );
                const dot = svg.querySelector("circle")!;
                dot.setAttribute("cx", String(point));
                dot.setAttribute("cy", String(level));
                out.textContent =
                    box.querySelector("div")!.textContent +
                    " = " +
                    format(result);
            }
            box.addEventListener("input", draw, { signal: stop.signal });
            axis.addEventListener("change", draw, { signal: stop.signal });
            box.querySelector("button")!.addEventListener(
                "click",
                () => {
                    axis.selectedIndex = 0;
                    inputs.forEach((el) => (el.value = el.defaultValue));
                    draw();
                },
                { signal: stop.signal },
            );
            draw();
        },
    );
    return () => stop.abort();
}
