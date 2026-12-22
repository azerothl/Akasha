import dagre from "@dagrejs/dagre";
import { useMemo } from "react";
import type { ResearchReportMeta } from "./researchReportExport";
import { picture } from "./ResearchSubject";

type Links = NonNullable<ResearchReportMeta["edges"]>;
const key = (s: string) =>
    "n:" +
    s
        .trim()
        .toLowerCase()
        .replace(/^(?:le |la |les |des |un |une |l['’])/, "")
        .replace(/\s+/g, " ");
function wrap(text: string, limit: number) {
    const lines = [""];
    for (const word of text.split(/\s+/)) {
        const last = lines.length - 1;
        if (lines[last] && lines[last].length + word.length + 1 > limit)
            lines.push(word);
        else lines[last] += (lines[last] ? " " : "") + word;
    }
    return lines;
}
// Never turn two adjacent labels into a causal assertion solely because
// the model put them in the same row. Keep the full explanation as the legend.
export function confirmed(e: Links[number]) {
    const clause = [e.from, e.action, e.to].join(" ").toLowerCase();
    return (
        e.verified_direction === true &&
        !!e.evidence?.trim() &&
        !/\b(?:ne|jamais|pas|sans|aucun|aucune|non|possible|pourrait|peut|not|never|may|might)\b|n['’]/iu.test(
            e.detail,
        ) &&
        e.detail.toLowerCase().startsWith(clause) &&
        /^[., ;:!?]|^$/.test(e.detail.slice(clause.length))
    );
}

export function arrange(links: Links) {
    const graph = new dagre.graphlib.Graph({ multigraph: true });
    graph.setGraph({
        rankdir: "TB",
        ranksep: 48,
        nodesep: 30,
        edgesep: 20,
        marginx: 8,
        marginy: 12,
    });
    const nodes = new Map<string, string>();
    for (const e of links) {
        for (const name of [e.from, e.to]) {
            const id = key(name);
            if (nodes.has(id)) continue;
            nodes.set(id, name);
            const lines = wrap(name, 19);
            graph.setNode(id, {
                width: 204,
                height: lines.length * 20 + 26 + (picture(name) ? 30 : 0),
            });
        }
    }
    links.forEach((e, i) => {
        graph.setEdge(
            key(e.from),
            key(e.to),
            {
                width: confirmed(e) ? 186 : 34,
                height: confirmed(e) ? wrap(e.action, 18).length * 18 + 12 : 34,
                labelpos: "c",
            },
            String(i),
        );
    });
    dagre.layout(graph);
    return { graph, nodes };
}

export function ResearchMechanism({
    links,
    en,
}: {
    links: Links;
    en: boolean;
}) {
    const { graph, nodes } = useMemo(() => arrange(links), [links]);
    // Separate chains do not imply exclusive causes. Read each level
    // together when the model did not provide a connected graph.
    const grouped = dagre.graphlib.alg.components(graph).length > 1;
    const { width = 500, height = 500 } = graph.graph();
    if (width > 460)
        return (
            <figure className="rr-topic rr-mechanism">
                <figcaption>
                    {en ? "How it works" : "Comprendre le mécanisme"}
                </figcaption>
                {links.map((edge, index) => (
                    <div className="rr-pair" key={index}>
                        <div className="rr-pair-nodes">
                            <strong>
                                {picture(edge.from)} {edge.from}
                            </strong>
                            <svg
                                aria-hidden="true"
                                viewBox="0 0 90 38"
                                width="100%"
                            >
                                <path
                                    d="M0 19H90"
                                    stroke="#286b79"
                                    strokeWidth="2"
                                />
                                {confirmed(edge) && (
                                    <path d="M90 19L80 13V25Z" fill="#286b79" />
                                )}
                                <circle
                                    cx="45"
                                    cy="19"
                                    r="16"
                                    stroke="#ba5a24"
                                    fill="#ffefdb"
                                />
                                <text
                                    textAnchor="middle"
                                    x="45"
                                    y="24"
                                    fontWeight="bold"
                                    fontSize="15"
                                    fill="#85380e"
                                >
                                    {index + 1}
                                </text>
                            </svg>
                            <strong>
                                {picture(edge.to)} {edge.to}
                            </strong>
                        </div>
                        <p>
                            {edge.detail}{" "}
                            <a href={edge.url} target="_blank" rel="noreferrer">
                                {edge.url.split("/")[2]} ↗
                            </a>
                        </p>
                        {edge.evidence && (
                            <details>
                                <summary>
                                    {en
                                        ? "Original passage"
                                        : "Passage original"}
                                </summary>
                                <p>{edge.evidence}</p>
                            </details>
                        )}
                    </div>
                ))}
            </figure>
        );

    return (
        <figure className="rr-topic rr-mechanism">
            <figcaption>
                {en ? "How it works" : "Comprendre le mécanisme"}
            </figcaption>
            <p>
                {grouped
                    ? en
                        ? "Read each row together. The numbers refer to the explanations."
                        : "Lisez chaque niveau dans son ensemble. Les numéros renvoient aux explications."
                    : en
                      ? "Numbers connect each pair of concepts to its explanation."
                      : "Les numéros relient chaque paire de notions à son explication."}
            </p>
            <div className="rr-mechanism-layout">
                <div className="rr-mechanism-canvas">
                    <svg
                        viewBox={"0 0 " + width + " " + height}
                        style={{
                            width: "100%",
                            minWidth: 0,
                            maxWidth: width * 1.1,
                        }}
                        role="img"
                        aria-label={links.map((e) => e.detail).join(". ")}
                    >
                        {grouped &&
                            Array.from(
                                new Set(
                                    links.map(
                                        (e, i) =>
                                            graph.edge(
                                                key(e.from),
                                                key(e.to),
                                                String(i),
                                            ).y as number,
                                    ),
                                ),
                            ).map((y) => (
                                <path
                                    key={y}
                                    d={"M20 " + y + " H" + (width - 20)}
                                    stroke="#87a9b5"
                                    strokeDasharray="4 4"
                                    strokeWidth="2"
                                />
                            ))}
                        {links.map((e, i) => {
                            const { points, y } = graph.edge(
                                key(e.from),
                                key(e.to),
                                String(i),
                            );
                            const end = points[points.length - 1],
                                prev = points[points.length - 2];
                            const angle =
                                (Math.atan2(end.y - prev.y, end.x - prev.x) *
                                    180) /
                                Math.PI;
                            return (
                                <g key={i}>
                                    <polyline
                                        points={(grouped
                                            ? [
                                                  points[0],
                                                  { x: points[0].x, y },
                                                  { x: end.x, y },
                                                  end,
                                              ]
                                            : points
                                        )
                                            .map((p) => p.x + "," + p.y)
                                            .join(" ")}
                                        fill="none"
                                        stroke="#286B79"
                                        strokeWidth="2.5"
                                        strokeLinejoin="round"
                                    />
                                    {!grouped && confirmed(e) && (
                                        <path
                                            d="M0 0L-11 -5L-11 5Z"
                                            fill="#286B79"
                                            transform={
                                                "translate(" +
                                                end.x +
                                                " " +
                                                end.y +
                                                ") rotate(" +
                                                angle +
                                                ")"
                                            }
                                        />
                                    )}
                                </g>
                            );
                        })}
                        {Array.from(nodes, ([id, name]) => {
                            const {
                                x,
                                y,
                                width: w,
                                height: h,
                            } = graph.node(id);
                            const root = !graph.predecessors(id)?.length;
                            const leaf = !graph.successors(id)?.length;
                            const glyph = picture(name);
                            const lines = wrap(name, 19);
                            return (
                                <g
                                    key={id}
                                    transform={"translate(" + x + " " + y + ")"}
                                >
                                    <rect
                                        x={-w / 2}
                                        y={-h / 2}
                                        width={w}
                                        height={h}
                                        rx={root ? 22 : 9}
                                        fill={
                                            root
                                                ? "#173854"
                                                : leaf
                                                  ? "#d0f0e2"
                                                  : "#fff"
                                        }
                                        stroke={
                                            root
                                                ? "#173854"
                                                : leaf
                                                  ? "#087960"
                                                  : "#80acbd"
                                        }
                                    />
                                    {glyph && (
                                        <text
                                            textAnchor="middle"
                                            y={-h / 2 + 33}
                                            fontSize={24}
                                        >
                                            {glyph}
                                        </text>
                                    )}
                                    {lines.map((l, i) => (
                                        <text
                                            key={i}
                                            x="0"
                                            textAnchor="middle"
                                            y={
                                                -h / 2 +
                                                26 +
                                                i * 20 +
                                                (glyph ? 30 : 0)
                                            }
                                            fontSize={15}
                                            fontWeight={650}
                                            fill={root ? "white" : "#13384b"}
                                            textLength={
                                                l.length > 19 ? 182 : undefined
                                            }
                                            lengthAdjust="spacingAndGlyphs"
                                        >
                                            {l}
                                        </text>
                                    ))}
                                </g>
                            );
                        })}
                        {links.map((e, i) => {
                            const edge = graph.edge(
                                key(e.from),
                                key(e.to),
                                String(i),
                            );
                            if (!confirmed(e))
                                return (
                                    <g
                                        key={i}
                                        transform={
                                            "translate(" +
                                            edge.x +
                                            " " +
                                            edge.y +
                                            ")"
                                        }
                                    >
                                        <circle
                                            r="16"
                                            fill="#ffefdb"
                                            stroke="#ba5a24"
                                            strokeWidth="1.5"
                                        />
                                        <text
                                            textAnchor="middle"
                                            y="5"
                                            fontSize="15"
                                            fontWeight="bold"
                                            fill="#85380e"
                                        >
                                            {i + 1}
                                        </text>
                                    </g>
                                );
                            return (
                                <g
                                    key={i}
                                    transform={
                                        "translate(" +
                                        edge.x +
                                        " " +
                                        edge.y +
                                        ")"
                                    }
                                >
                                    <rect
                                        x="-93"
                                        y={-edge.height / 2}
                                        width="186"
                                        height={edge.height}
                                        rx="10"
                                        fill="#ffefdb"
                                        stroke="#e8c08b"
                                    />
                                    <circle
                                        cx="-76"
                                        cy="0"
                                        r="11"
                                        fill="#993e0b"
                                    />
                                    <text
                                        textAnchor="middle"
                                        x="-76"
                                        y="4"
                                        fontSize="12"
                                        fontWeight="bold"
                                        fill="#fff"
                                    >
                                        {i + 1}
                                    </text>
                                    {wrap(e.action, 18).map((l, j) => (
                                        <text
                                            key={j}
                                            textAnchor="middle"
                                            x="14"
                                            y={-edge.height / 2 + 20 + j * 18}
                                            fontSize={14}
                                            fontWeight="600"
                                            fill="#743611"
                                            textLength={
                                                l.length > 18 ? 144 : undefined
                                            }
                                            lengthAdjust="spacingAndGlyphs"
                                        >
                                            {l}
                                        </text>
                                    ))}
                                </g>
                            );
                        })}
                    </svg>
                </div>
                <ol>
                    {links.map((e, i) => (
                        <li key={i}>
                            <strong>
                                {grouped ? (
                                    e.to
                                ) : (
                                    <>
                                        {e.from} {confirmed(e) ? "→" : "·"}{" "}
                                        {e.to}
                                    </>
                                )}
                            </strong>
                            <p>
                                {e.detail}{" "}
                                <a
                                    href={e.url}
                                    target="_blank"
                                    rel="noreferrer"
                                >
                                    {e.url.split("/")[2]} ↗
                                </a>
                            </p>
                            {e.evidence && (
                                <details>
                                    <summary>
                                        {en
                                            ? "Original passage"
                                            : "Passage original"}
                                    </summary>
                                    <p>{e.evidence}</p>
                                </details>
                            )}
                        </li>
                    ))}
                </ol>
            </div>
        </figure>
    );
}

// Compare only identical written units, without converting values or
// inferring what the user intended to measure. A dot plot avoids implying
// that a Celsius measurement is a ratio to absolute zero.
export function pairedMeasurements(text: string) {
    const groups = new Map<string, number[]>();
    for (const match of text.matchAll(
        /(?<![\d.,\p{L}])([−+-]?\d+(?:[,.]\d+)?)\s*(°C|°F|kg|mg|g|mm|cm|km|m|ms|min|s|kWh|Wh|kW|W|mL|L|%)(?![\p{L}\d²³/])/gu,
    )) {
        const value = Number(match[1].replace(",", ".").replace("−", "-"));
        const unit = match[2];
        if (!Number.isFinite(value) || Math.abs(value) > 1e8) continue;
        const numbers = groups.get(unit) ?? [];
        numbers.push(value);
        groups.set(unit, numbers);
    }
    return [...groups].filter(
        ([, values]) => values.length === 2 && values[0] !== values[1],
    );
}
export function LocalScale({ text, en }: { text: string; en: boolean }) {
    const series = pairedMeasurements(text);
    if (!series.length) return null;
    return (
        <div className="rr-measurements">
            <strong>
                {en
                    ? "Values in the excerpt"
                    : "Valeurs relevées dans l’extrait"}
            </strong>
            {series.map(([unit, values]) => {
                const min = Math.min(...values, 0),
                    max = Math.max(...values, 0);
                const x = (value: number) =>
                    65 + ((value - min) * 370) / (max - min);
                const label = (v: number) =>
                    v.toLocaleString(en ? "en-US" : "fr-FR", {
                        maximumSignificantDigits: 10,
                    }) +
                    " " +
                    unit;
                return (
                    <div className="rr-difference" key={unit}>
                        <label>
                            <input type="checkbox" />{" "}
                            {en ? "Show the difference" : "Visualiser l’écart"}
                        </label>
                        <svg
                            viewBox="0 0 500 116"
                            width="100%"
                            role="img"
                            aria-label={values.map(label).join(" / ")}
                        >
                            <path
                                d="M65 58H435"
                                stroke="#718aa5"
                                strokeWidth="2"
                            />
                            <path
                                d={"M" + x(0) + " 50v16"}
                                stroke="#718aa5"
                                strokeWidth="2"
                            />
                            {!values.includes(0) && (
                                <text
                                    x={x(0)}
                                    y="42"
                                    fontSize="16"
                                    fill="currentColor"
                                    textAnchor="middle"
                                >
                                    0
                                </text>
                            )}
                            <path
                                className="rr-delta"
                                d={`M${x(values[0])} 58 H${x(values[1])}`}
                                stroke="#1aa695"
                                strokeWidth="7"
                            />
                            {values.map((v, i) => (
                                <g
                                    key={i}
                                    transform={"translate(" + x(v) + " 58)"}
                                >
                                    <path
                                        d={i ? "M0 0v22" : "M0 0v-22"}
                                        stroke="currentColor"
                                    />
                                    <circle
                                        r="7"
                                        fill={i ? "#c36121" : "#178576"}
                                        stroke="white"
                                        strokeWidth="1.5"
                                    />
                                    <text
                                        y={i ? 44 : -30}
                                        fill="currentColor"
                                        fontSize="18"
                                        fontWeight="650"
                                        textAnchor="middle"
                                    >
                                        {label(v)}
                                    </text>
                                </g>
                            ))}
                        </svg>
                        <p className="rr-delta">
                            {label(Math.max(...values))} −{" "}
                            {values.some((v) => v < 0) ? "(" : ""}
                            {label(Math.min(...values))}
                            {values.some((v) => v < 0) ? ")" : ""} ={" "}
                            <strong>
                                {unit === "%"
                                    ? Math.abs(
                                          values[1] - values[0],
                                      ).toLocaleString(en ? "en-US" : "fr-FR", {
                                          maximumSignificantDigits: 10,
                                      }) +
                                      (en
                                          ? " percentage points"
                                          : " points de pourcentage")
                                    : label(Math.abs(values[1] - values[0]))}
                            </strong>
                        </p>
                    </div>
                );
            })}
        </div>
    );
}
